#![windows_subsystem = "windows"]

#[macro_export]
macro_rules! tr {
    ($key:expr) => {
        $crate::i18n::tr($key)
    };
}

mod ai;
mod config;
mod dock;
mod gfx;
mod i18n;
mod island;
mod overlays;
mod shell;
mod sys;

use crate::ai::analytics::{AiActivityRange, AiAnalyticsManager};
use crate::ai::oauth::AuthToastEvent;
use crate::ai::quota::AiQuotaManager;
use crate::ai::store::{AiAccountStore, AiProvider, MAX_SLOTS_PER_PROVIDER};
use crate::config::{
    AppConfig, DockPosition, DockStackConfig, SavedWeatherLocation, SpotlightHotkey, StackColor,
    StackIcon, StartPinnedApp, MAX_DOCK_STACKS,
};
use crate::dock::{
    badge_keys_for_app_item, decode_custom_stack_icon, normalize_badge_app_key, DockAction,
    DockView, DockWidgetsData,
};
use crate::gfx::dcomp::{
    apply_dwm_backdrop, backdrop_mode_for, set_window_capture_excluded, wide_null,
    CompositionSurface, GfxContext,
};
use crate::island::{
    visible_shelf_file_paths, DropRoute, DynamicIslandView, IslandAction, IslandPage, LockKeyKind,
    ISLAND_HOST_H, ISLAND_HOST_W,
};
use crate::overlays::alt_tab_3d::{
    capture_window_bgra, AltTab3DView, AltTabWindowEntry, MAX_ALT_TAB_CARDS,
};
use crate::overlays::app_menu::{
    AppMenuAction, AppMenuPopupView, APP_MENU_H, APP_MENU_W, START_PIN_LABEL, START_UNPIN_LABEL,
};
use crate::overlays::audio_popup::{
    AudioAction, AudioPopupOutcome, AudioPopupView, AUDIO_H, AUDIO_W,
};
use crate::overlays::catalog::{
    canonical_item_target, canonical_target_key, stable_start_pin_key, AppCatalog,
    SpotlightCommandKind,
};
use crate::overlays::clipboard::{ClipboardAction, ClipboardView, CLIPBOARD_H, CLIPBOARD_W};
use crate::overlays::clock_popup::{CalendarUiEvent, ClockPopupView, CLOCK_H, CLOCK_W};
use crate::overlays::memo_dialog::{MemoDialogEvent, MemoDialogView, MEMO_DIALOG_H, MEMO_DIALOG_W};
use crate::overlays::expose_popup::{ExposeAction, ExposePopup};
use crate::overlays::preview_popup::{PreviewAction, PreviewWindowInfo, WindowPreviewPopup};
use crate::overlays::run_popup::{RunPopupAction, RunPopupView, RUN_H, RUN_W};
use crate::overlays::screen_tools::{
    capture_cursor_monitor, ScreenToolMode, ScreenToolOverlay, ScreenToolResult,
};
use crate::overlays::settings_popup::{
    is_header_drag_point, ScanUiState, SettingsAction, SettingsWindowView, WidgetsScrollTarget,
    SETTINGS_H, SETTINGS_W,
};
use crate::overlays::spotlight::{SpotlightAction, SpotlightView, SPOTLIGHT_H, SPOTLIGHT_W};
use crate::overlays::stack_popup::{StackAction, StackPopup, MAX_STACK_HEIGHT, STACK_WIDTH};
use crate::overlays::start_menu::{StartMenuAction, StartMenuView, START_H, START_W};
use crate::overlays::stats_popup::{StatsAction, StatsPopupView, StatsTab, STATS_H, STATS_W};
use crate::overlays::tray_popup::{TrayAction, TrayPopupView, TRAY_H, TRAY_W};
use crate::shell::icons::{extract_icon, RawIcon, RECYCLE_BIN_SHELL};
use crate::shell::snap::{is_window_elevated_above_self, snap_window, SnapError, SnapZone};
use crate::shell::scanner::{
    merge_scanned_into_pinned, pinned_identity_keys, replace_pinned_with_scanned, AppScannerService,
    ScannedApp, MAX_SCAN_RESULTS,
};
use crate::shell::taskbar::{
    enumerate_monitors, is_any_true_fullscreen_on_monitor, is_any_true_fullscreen_on_primary,
    monitor_at_dock_edge, monitor_dpi_for_rect, primary_monitor, MonitorMetrics, NativeTaskbarGuard,
};
use crate::shell::tray::{
    force_stop_tray_app, invoke_native_tray_context_menu, open_tray_app, TrayProxyService,
};
use crate::shell::win_key::{
    WinKeyHook, WM_CHALZDOCK_ALT_TAB_CANCEL, WM_CHALZDOCK_ALT_TAB_COMMIT,
    WM_CHALZDOCK_ALT_TAB_STEP, WM_CHALZDOCK_CONTROL_CENTER, WM_CHALZDOCK_RUN_DIALOG,
    WM_CHALZDOCK_WIN_KEY,
};
use crate::shell::windows::{
    activate_or_launch, apps_folder_id, close_app_windows, enumerate_running_windows,
    extract_package_family, focus_window, is_application_frame_host, launch_target,
    load_pinned_apps, merge_dock_items, open_file_location, pin_app_in_memory,
    reorder_pinned_in_memory, resolve_lnk_target_path, run_as_administrator, save_pinned_apps,
    try_save_pinned_apps, unpin_app_in_memory, CachedIcon, DockAppItem,
};
use crate::sys::audio::{AudioController, MicPrivacyMonitor};
use crate::sys::awake::{AwakeController, AwakeMode};
use crate::sys::brightness::{sleep_pc, BrightnessController};
use crate::sys::converter::{is_convertible_file, validate_local_output_dir, FileConverter};
use crate::sys::ocr::{extract_text_from_bgra, ocr_preview_summary};
use crate::sys::run_dialog::{
    browse_for_executable, execute_run_command, load_run_mru, save_run_mru_entry,
};
use crate::sys::updater::{
    check_latest_release, download_and_stage_update, is_safe_release_url,
    spawn_apply_update_helper, StagedUpdate, UpdateInfo, UpdateStatus,
};
use crate::sys::media::{MediaCommand, MediaService};
use crate::sys::notifications::{NotificationService, SystemNotification};
use crate::sys::power::{
    BatteryHealth, ConnectedBatteryDevice, ConnectedPeripheral, PowerEvent, PowerMonitor,
};
use crate::sys::qr_transfer::{QrMode, QrTransferService};
use crate::sys::screentime::{ScreenTimeRange, ScreenTimeService};
use crate::sys::shelf::{ShelfKind, ShelfStore};
use crate::sys::stats::StatsWorker;
use crate::sys::storage::{
    format_bytes, scan_drives, CacheCategory, StorageEvent, StorageService, StorageSnapshot,
};
use crate::sys::weather::{now_unix_secs, WeatherLocation, WeatherService};

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::{ffi::{OsStrExt, OsStringExt}, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use windows::core::{w, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
    ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, E_POINTER, HANDLE, HWND, LPARAM, LRESULT, POINT, POINTL,
    RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmFlush,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, EndPaint,
    GetMonitorInfoW, MonitorFromRect, MonitorFromWindow, ScreenToClient, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, PAINTSTRUCT, RGN_OR,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDataObject,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
    POWERBROADCAST_SETTING,
};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::SystemServices::{
    GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS, MODIFIERKEYS_FLAGS,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    TerminateProcess, CREATE_NO_WINDOW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, GetCapture, GetFocus, GetKeyState, IsWindowEnabled,
    RegisterHotKey,
    ReleaseCapture, SendInput, SetCapture, SetFocus, TrackMouseEvent, UnregisterHotKey, INPUT,
    INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_0, VK_1, VK_2, VK_3, VK_4, VK_A, VK_BACK, VK_B,
    VK_C, VK_CAPITAL, VK_CONTROL, VK_D, VK_DOWN, VK_ESCAPE, VK_I, VK_LCONTROL, VK_LEFT, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_M, VK_MENU, VK_NUMLOCK, VK_O, VK_OEM_COMMA, VK_P, VK_RCONTROL,
    VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_S, VK_SHIFT, VK_SPACE, VK_T, VK_TAB,
    VK_UP, VK_V,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DragQueryFileW, FileOpenDialog, IFileOpenDialog, SHEmptyRecycleBinW, ShellExecuteW,
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, HDROP, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, CallNextHookEx, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetForegroundWindow,
    GetLastActivePopup, GetMessageW, GetAncestor, HHOOK, HC_ACTION, KBDLLHOOKSTRUCT,
    MSLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WindowFromPoint, GA_ROOT, WM_APP,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
    LoadCursorW, MessageBoxW, MsgWaitForMultipleObjects, PeekMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SendMessageTimeoutW, SendMessageW,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync,
    SwitchToThisWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVNODES_CHANGED, DEVICE_NOTIFY_WINDOW_HANDLE, GWL_EXSTYLE, HTCAPTION, HTCLIENT,
    HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_CROSS, MA_ACTIVATE, MA_NOACTIVATE,
    MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MSG, PBT_APMPOWERSTATUSCHANGE,
    PBT_POWERSETTINGCHANGE, PM_REMOVE, QS_ALLINPUT, RI_KEY_BREAK, SMTO_ABORTIFHUNG,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SPI_SETDESKWALLPAPER, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
    SW_SHOWNOACTIVATE, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLIPBOARDUPDATE,
    WM_CLOSE,
    WM_DESTROY, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_EXITSIZEMOVE, WM_HOTKEY,
    WM_INPUT, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NULL, WM_PAINT,
    WM_PASTE, WM_POWERBROADCAST, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    ASFW_ANY,
};

const HOTKEY_SPOTLIGHT_ALT: i32 = 101;
const HOTKEY_REVEAL_DOCK: i32 = 102;
const HOTKEY_SPOTLIGHT_CTRL: i32 = 103;
const HOTKEY_CONTROL_CENTER: i32 = 104;
const HOTKEY_SYSTEM_MONITOR: i32 = 105;
const HOTKEY_CLOCK_POPUP: i32 = 106;
const HOTKEY_TOGGLE_ISLAND: i32 = 107;
const HOTKEY_SETTINGS: i32 = 108;
const HOTKEY_COLOR_PICKER: i32 = 109;
const HOTKEY_REGION_SNIP: i32 = 110;
const HOTKEY_TEXT_EXTRACT: i32 = 111;
const HOTKEY_CLIPBOARD: i32 = 112;
const HOTKEY_SNAP_LEFT: i32 = 113;
const HOTKEY_SNAP_RIGHT: i32 = 114;
const HOTKEY_SNAP_TOP: i32 = 115;
const HOTKEY_SNAP_BOTTOM: i32 = 116;
const HOTKEY_SNAP_TL: i32 = 117;
const HOTKEY_SNAP_TR: i32 = 118;
const HOTKEY_SNAP_BL: i32 = 119;
const HOTKEY_SNAP_BR: i32 = 120;
const HOTKEY_SNAP_CENTER: i32 = 121;
const HOTKEY_SNAP_MAXIMIZE: i32 = 122;
const HOTKEY_SHOW_DESKTOP: i32 = 123;

const WM_CHALZDOCK_ISLAND_PASTE: u32 = WM_APP + 47;
static ISLAND_MODAL_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static ISLAND_DOCK_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static ISLAND_ISLAND_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static ISLAND_MODAL_ORIGIN_FG: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 全局低层键盘钩子：仅当自定义灵动岛输入弹窗打开时接管 Ctrl+V，
/// 忽略 Ctrl+Alt+V（1.9.2 的剪贴板历史热键），避免 WS_EX_NOACTIVATE
/// 窗口焦点竞争导致 API Key / 股票代码粘贴失效。
unsafe extern "system" fn island_paste_key_hook(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && ISLAND_MODAL_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
        let vk = (wparam.0 & 0xFFFF) as u32;
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let key_up = (info.flags.0 & 0x80) != 0;
        let ctrl = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
        let alt = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
        let win_key = (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0;
        if !key_up && vk == VK_V.0 as u32 && ctrl && !alt {
            let raw = ISLAND_DOCK_HWND.load(std::sync::atomic::Ordering::Relaxed);
            if raw != 0 {
                let _ = PostMessageW(
                    HWND(raw as *mut std::ffi::c_void),
                    WM_CHALZDOCK_ISLAND_PASTE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            return LRESULT(1);
        }
        // 焦点抢不过前台窗口时的兜底：只要用户还在打开弹窗时的前台窗口，
        // 就把可打印按键 / 退格 / 回车 / Esc 原样转发给灵动岛，由它的 TranslateMessage 生成 WM_CHAR。
        let island_raw = ISLAND_ISLAND_HWND.load(std::sync::atomic::Ordering::Relaxed);
        let origin_fg = ISLAND_MODAL_ORIGIN_FG.load(std::sync::atomic::Ordering::Relaxed);
        let fg = GetForegroundWindow().0 as isize;
        if island_raw != 0
            && (fg == origin_fg || fg == island_raw)
            && fg != island_raw
            && !ctrl && !alt && !win_key
            && ((0x20..=0x7E).contains(&vk)
                || vk == VK_BACK.0 as u32
                || vk == VK_RETURN.0 as u32
                || vk == VK_ESCAPE.0 as u32
                || vk == VK_TAB.0 as u32)
        {
            let _ = PostMessageW(
                HWND(island_raw as *mut std::ffi::c_void),
                if key_up { WM_KEYUP } else { WM_KEYDOWN },
                wparam,
                lparam,
            );
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn spawn_island_paste_hook() {
    let _ = std::thread::Builder::new()
        .name("island-paste-hook".into())
        .spawn(|| unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return;
            };
            let Ok(hook) =
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(island_paste_key_hook), module, 0)
            else {
                return;
            };
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
        });
}
/// 从已配置的国内 API Key 服务商推导 AI 对话配置（接口与模型内置）。
fn derive_chat_config_from_configured_key() -> Option<crate::ai::chat::ChatConfig> {
    use crate::ai::api_key::ApiKeyStore;
    let configured = ApiKeyStore::configured_providers();
    let prov = configured.first().copied()?;
    let slot = ApiKeyStore::get_active_slot(prov);
    let key = ApiKeyStore::load_api_key(prov, &slot)?;
    if key.trim().is_empty() {
        return None;
    }
    Some(crate::ai::chat::ChatConfig::from_api_provider(prov, &key))
}

const WM_CHALZDOCK_OUTSIDE_CLICK: u32 = WM_APP + 48;

/// 全局低层鼠标钩子：当左键点在本进程窗口之外的任意位置时，通知主线程收起
/// 所有弹窗与展开的灵动岛（点击外部自动隐藏）。
unsafe extern "system" fn outside_click_mouse_hook(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && (wparam.0 as u32) == WM_LBUTTONDOWN {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let mut hit = WindowFromPoint(info.pt);
        if !hit.0.is_null() {
            let root = GetAncestor(hit, GA_ROOT);
            if !root.0.is_null() {
                hit = root;
            }
        }
        let mut pid = 0u32;
        if !hit.0.is_null() {
            GetWindowThreadProcessId(hit, Some(&mut pid));
        }
        if pid != GetCurrentProcessId() {
            let raw = ISLAND_DOCK_HWND.load(std::sync::atomic::Ordering::Relaxed);
            if raw != 0 {
                let _ = PostMessageW(
                    HWND(raw as *mut std::ffi::c_void),
                    WM_CHALZDOCK_OUTSIDE_CLICK,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn spawn_outside_click_hook() {
    let _ = std::thread::Builder::new()
        .name("outside-click-hook".into())
        .spawn(|| unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return;
            };
            let Ok(hook) =
                SetWindowsHookExW(WH_MOUSE_LL, Some(outside_click_mouse_hook), module, 0)
            else {
                return;
            };
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
        });
}

const DOCK_HOST_H: u32 = 136;
const DOCK_HOST_SIDE_W: u32 = 240;
const SETTINGS_TOP_CLEARANCE: i32 = 56;
const MAX_PENDING_NOTIFICATIONS: usize = 8;
const STARTUP_RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const STARTUP_VALUE: PCWSTR = w!("ChalzDock");
static OPEN_SETTINGS_MSG: AtomicU32 = AtomicU32::new(0);
static SCREEN_TOOL_ACTIVE: AtomicBool = AtomicBool::new(false);
static SCREEN_TOOL_DRAGGING: AtomicBool = AtomicBool::new(false);
static SCREEN_TOOL_RELEASING_CAPTURE: AtomicBool = AtomicBool::new(false);
static SCREEN_TOOL_DPI: AtomicU32 = AtomicU32::new(0x3F80_0000);
static ALT_TAB_DPI: AtomicU32 = AtomicU32::new(0x3F80_0000);
const CF_UNICODETEXT: u32 = 13;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_UNLOCK: usize = 0x8;

#[derive(Debug, Clone)]
enum UiEvent {
    DockMouseMove(f32, f32, bool),
    DockMouseLeave,
    DockMouseDown(f32, f32),
    DockMouseUp(f32, f32),
    DockCaptureLost,
    DockRightClick(f32, f32),
    DockWheel(f32, f32, i32),
    IslandMouseMove(f32, f32),
    IslandMouseLeave,
    IslandMouseDown(f32, f32),
    IslandCaptureLost,
    IslandClick(f32, f32),
    IslandWheel(i32),
    IslandChar(char),
    IslandKey(u32),
    IslandKillFocus,
    ClipboardUpdated,
    OutsideClick,
    StartMouseMove(f32, f32),
    StartMouseLeave,
    StartClick(f32, f32),
    StartRightClick(f32, f32),
    StartWheel(i32),
    StartChar(char),
    StartKey(u16),
    StartPaint,
    StartDeactivate,
    SpotMouseMove(f32, f32),
    SpotMouseLeave,
    SpotClick(f32, f32),
    SpotlightRightClick(f32, f32),
    SpotChar(char),
    SpotKey(u16),
    SpotPaint,
    SpotDeactivate,
    ClipMouseMove(f32, f32),
    ClipMouseLeave,
    ClipClick(f32, f32),
    ClipWheel(i32),
    ClipChar(char),
    ClipKey { vk: u16, ctrl: bool, shift: bool },
    ClipPaint,
    ClipActivate,
    ClipDeactivate,
    RunMouseMove(f32, f32),
    RunMouseLeave,
    RunMouseDown(f32, f32),
    RunMouseUp(f32, f32),
    RunChar(char),
    RunKey { vk: u16, ctrl: bool, shift: bool },
    RunPaint,
    RunDeactivate,
    TrayMouseMove(f32, f32),
    TrayMouseLeave,
    TrayClick(f32, f32),
    TrayRightClick(f32, f32),
    TrayWheel(i32),
    TrayKey(u16),
    TrayPaint,
    TrayDeactivate,
    TrayClose,
    AudioMouseMove(f32, f32),
    AudioMouseLeave,
    AudioMouseDown(f32, f32),
    AudioMouseUp(f32, f32),
    AudioCancelDrag,
    AudioWheel(i32),
    AudioChar(char),
    AudioKey(u16),
    AudioPaint,
    AudioDeactivate,
    ClockMouseMove(f32, f32),
    ClockMouseLeave,
    ClockClick(f32, f32),
    ClockWheel(i32),
    ClockChar(char),
    ClockKey(u16),
    ClockPaint,
    ClockActivate,
    ClockDeactivate,
    MemoDlgMouseMove(f32, f32),
    MemoDlgMouseLeave,
    MemoDlgClick(f32, f32),
    MemoDlgChar(char),
    MemoDlgKey(u16),
    MemoDlgPaint,
    MemoDlgActivate,
    MemoDlgDeactivate,
    OpenMemoEditor(i32, u32, u32),
    OpenMemoDetail(u64, bool),
    OpenCalendarPopup,
    StatsMouseMove(f32, f32),
    StatsMouseLeave,
    StatsMouseDown(f32, f32),
    StatsClick(f32, f32),
    StatsWheel(i32),
    StatsKey(u16),
    StatsPaint,
    StatsDeactivate,
    AppMenuMouseMove(f32, f32),
    AppMenuMouseLeave,
    AppMenuClick(f32, f32),
    AppMenuKey(u16),
    AppMenuPaint,
    AppMenuDeactivate,
    PreviewMouseMove(f32, f32),
    PreviewMouseLeave,
    PreviewMouseDown(f32, f32),
    PreviewMouseUp(f32, f32),
    PreviewPaint,
    ExposeMouseMove(f32, f32),
    ExposeMouseLeave,
    ExposeMouseDown(f32, f32),
    ExposeMouseUp(f32, f32),
    ExposeKey { vk: u16, shift: bool },
    ExposePaint,
    ExposeDeactivate,
    ExposeClose,
    StackMouseMove(f32, f32),
    StackMouseLeave,
    StackMouseDown(f32, f32),
    StackMouseUp(f32, f32),
    StackRightClick(f32, f32),
    StackWheel(i32),
    StackKey(u16),
    StackPaint,
    StackDeactivate,
    OpenSettingsWindow,
    OpenSettingsWidgets(WidgetsScrollTarget),
    SettingsMouseMove(f32, f32),
    SettingsMouseLeave { captured: bool },
    SettingsMouseDown(f32, f32),
    SettingsMouseUp,
    SettingsRightClick(f32, f32),
    SettingsWheel(i32),
    SettingsKey(u16),
    SettingsPaint,
    SettingsClose,
    SettingsDpiChanged(f32, RECT),
    SettingsMoveCompleted,
    DisplayChanged,
    WallpaperChanged,
    PowerStatusChanged,
    SessionUnlocked,
    BrightnessChanged(u8),
    DeviceTopologyChanged,
    LockKeyPressed(LockKeyKind),
    HotkeySpotlight,
    HotkeyRevealDock,
    HotkeyControlCenter,
    HotkeySystemMonitor,
    HotkeyClockPopup,
    HotkeyToggleIsland,
    HotkeySettings,
    HotkeyColorPicker,
    HotkeyRegionSnip,
    HotkeyTextExtract,
    HotkeyClipboard,
    HotkeyShowDesktop,
    IslandPaste(String),
    HotkeySnap(SnapZone),
    ScreenToolMouseMove(f32, f32),
    ScreenToolMouseDown(f32, f32),
    ScreenToolMouseUp(f32, f32),
    ScreenToolWheel(i32),
    ScreenToolKeyDown(u16),
    ScreenToolCancel,
    WinKeyPressed,
    WinRunPressed,
    AltTabStep { reverse: bool },
    AltTabCommit,
    AltTabCancel,
    AltTabMouseMove(f32, f32),
    AltTabClick(f32, f32),
    AltTabWheel(i32),
    Quit,
}

#[derive(Clone, Copy)]
struct HitState {
    dock_hwnd: HWND,
    island_hwnd: HWND,
    dock_pos: DockPosition,
    dock_hit_rect: (f32, f32, f32, f32),
    dock_hidden: bool,
    dock_host_w: f32,
    dock_host_h: f32,
    island_hit_rect: (f32, f32, f32, f32),
    island_hidden: bool,
    island_keyboard_input_active: bool,
    dpi_scale: f32,
    island_scale: f32,
    settings_scale: f32,
    start_scale: f32,
    spot_scale: f32,
    clip_scale: f32,
    run_scale: f32,
    audio_scale: f32,
    clock_scale: f32,
    memo_dialog_scale: f32,
    stats_scale: f32,
    preview_scale: f32,
    expose_scale: f32,
    stack_scale: f32,
    app_menu_scale: f32,
}

impl Default for HitState {
    fn default() -> Self {
        Self {
            dock_hwnd: HWND::default(),
            island_hwnd: HWND::default(),
            dock_pos: DockPosition::Bottom,
            dock_hit_rect: (0.0, 0.0, 0.0, 0.0),
            dock_hidden: false,
            dock_host_w: 1366.0,
            dock_host_h: DOCK_HOST_H as f32,
            island_hit_rect: (0.0, 0.0, 0.0, 0.0),
            island_hidden: false,
            island_keyboard_input_active: false,
            dpi_scale: 1.0,
            island_scale: 1.0,
            settings_scale: 1.0,
            start_scale: 1.0,
            spot_scale: 1.0,
            clip_scale: 1.0,
            run_scale: 1.0,
            audio_scale: 1.0,
            clock_scale: 1.0,
            memo_dialog_scale: 1.0,
            stats_scale: 1.0,
            preview_scale: 1.0,
            expose_scale: 1.0,
            stack_scale: 1.0,
            app_menu_scale: 1.0,
        }
    }
}

thread_local! {
    static EVENTS: RefCell<Vec<UiEvent>> = const { RefCell::new(Vec::new()) };
    static HIT_STATE: RefCell<HitState> = RefCell::new(HitState::default());
    static TRACKED_HWNDS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    static DOCK_CAPTURED: Cell<bool> = const { Cell::new(false) };
    static RELEASING_CAPTURE: Cell<bool> = const { Cell::new(false) };
}

fn push_event(ev: UiEvent) {
    EVENTS.with(|q| q.borrow_mut().push(ev));
}

fn ensure_mouse_track(hwnd: HWND) {
    let key = hwnd.0 as isize;
    TRACKED_HWNDS.with(|t| {
        let mut list = t.borrow_mut();
        if !list.contains(&key) {
            list.push(key);
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
        }
    });
}

fn clear_mouse_track(hwnd: HWND) {
    let key = hwnd.0 as isize;
    TRACKED_HWNDS.with(|t| t.borrow_mut().retain(|&x| x != key));
}

fn unpack_xy_with_scale(lp: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lp.0 & 0xFFFF) as i16 as f32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
    let s = scale.max(0.5);
    (x / s, y / s)
}

fn unpack_xy(lp: LPARAM) -> (f32, f32) {
    let scale = HIT_STATE.with(|h| h.borrow().dpi_scale).max(1.0);
    unpack_xy_with_scale(lp, scale)
}

fn unpack_wheel(wp: WPARAM) -> i32 {
    ((wp.0 >> 16) & 0xFFFF) as i16 as i32
}

fn dock_nchittest_hit(lx: f32, ly: f32, st: &HitState) -> bool {
    if st.dock_hidden {
        match st.dock_pos {
            DockPosition::Bottom => {
                ly >= st.dock_host_h - 6.0
                    && lx >= st.dock_hit_rect.0 - 40.0
                    && lx <= st.dock_hit_rect.2 + 40.0
            }
            DockPosition::Top => {
                ly <= 6.0
                    && lx >= st.dock_hit_rect.0 - 40.0
                    && lx <= st.dock_hit_rect.2 + 40.0
            }
            DockPosition::Left => {
                lx <= 6.0
                    && ly >= st.dock_hit_rect.1 - 40.0
                    && ly <= st.dock_hit_rect.3 + 40.0
            }
            DockPosition::Right => {
                lx >= st.dock_host_w - 6.0
                    && ly >= st.dock_hit_rect.1 - 40.0
                    && ly <= st.dock_hit_rect.3 + 40.0
            }
        }
    } else {
        match st.dock_pos {
            DockPosition::Bottom => {
                lx >= st.dock_hit_rect.0 - 8.0
                    && lx <= st.dock_hit_rect.2 + 8.0
                    && ly >= st.dock_hit_rect.1 - 18.0
                    && ly <= st.dock_host_h
            }
            DockPosition::Top => {
                lx >= st.dock_hit_rect.0 - 8.0
                    && lx <= st.dock_hit_rect.2 + 8.0
                    && ly >= 0.0
                    && ly <= st.dock_hit_rect.3 + 18.0
            }
            DockPosition::Left => {
                lx >= 0.0
                    && lx <= st.dock_hit_rect.2 + 18.0
                    && ly >= st.dock_hit_rect.1 - 8.0
                    && ly <= st.dock_hit_rect.3 + 8.0
            }
            DockPosition::Right => {
                lx >= st.dock_hit_rect.0 - 18.0
                    && lx <= st.dock_host_w
                    && ly >= st.dock_hit_rect.1 - 8.0
                    && ly <= st.dock_hit_rect.3 + 8.0
            }
        }
    }
}

fn dock_host_rect(bounds: RECT, pos: DockPosition, dpi_scale: f32) -> (i32, i32, u32, u32) {
    let screen_w = (bounds.right - bounds.left).max(1) as u32;
    let screen_h = (bounds.bottom - bounds.top).max(1) as u32;
    match pos {
        DockPosition::Bottom => {
            let h_px = (DOCK_HOST_H as f32 * dpi_scale).round().max(1.0) as u32;
            (bounds.left, bounds.bottom - h_px as i32, screen_w, h_px)
        }
        DockPosition::Top => {
            let h_px = (DOCK_HOST_H as f32 * dpi_scale).round().max(1.0) as u32;
            (bounds.left, bounds.top, screen_w, h_px)
        }
        DockPosition::Left => {
            let w_px = (DOCK_HOST_SIDE_W as f32 * dpi_scale).round().max(1.0) as u32;
            (bounds.left, bounds.top, w_px, screen_h)
        }
        DockPosition::Right => {
            let w_px = (DOCK_HOST_SIDE_W as f32 * dpi_scale).round().max(1.0) as u32;
            (bounds.right - w_px as i32, bounds.top, w_px, screen_h)
        }
    }
}

fn cursor_at_dock_edge(pt: POINT, bounds: RECT, pos: DockPosition) -> bool {
    match pos {
        DockPosition::Bottom => {
            pt.y >= bounds.bottom - 3 && pt.x >= bounds.left && pt.x <= bounds.right
        }
        DockPosition::Top => pt.y <= bounds.top + 3 && pt.x >= bounds.left && pt.x <= bounds.right,
        DockPosition::Left => {
            pt.x <= bounds.left + 3 && pt.y >= bounds.top && pt.y <= bounds.bottom
        }
        DockPosition::Right => {
            pt.x >= bounds.right - 3 && pt.y >= bounds.top && pt.y <= bounds.bottom
        }
    }
}

fn dpi_to_scale(raw_dpi: f32) -> f32 {
    if raw_dpi.is_finite() && raw_dpi > 0.0 {
        (raw_dpi / 96.0).clamp(1.0, 4.0)
    } else {
        1.0
    }
}

fn apply_island_hover_hide_delay(cfg: &mut AppConfig, ms: u32) -> bool {
    if !cfg.dynamic_island_enabled
        || cfg.island_visibility_mode == config::IslandVisibilityMode::AlwaysVisible
    {
        return false;
    }
    cfg.island_hover_hide_delay_ms = ms.min(1500);
    true
}

fn island_work_area_geometry(
    work: RECT,
    dpi_scale: f32,
    user_scale: f32,
) -> (f32, u32, u32, i32, i32) {
    let work_w = (work.right - work.left).max(1);
    let work_h = (work.bottom - work.top).max(1);
    let avail_w = (work_w - 16).max(320).min(work_w);
    let avail_h = (work_h - 16).max(320).min(work_h);
    let scale = fitted_popup_scale(
        ISLAND_HOST_W,
        ISLAND_HOST_H,
        dpi_scale * user_scale,
        avail_w,
        avail_h,
    );
    let w_px = ((ISLAND_HOST_W as f32 * scale).round() as i32)
        .clamp(1, work_w) as u32;
    let h_px = ((ISLAND_HOST_H as f32 * scale).round() as i32)
        .clamp(1, work_h) as u32;
    let max_x = (work.right - w_px as i32).max(work.left);
    let x = (work.left + (work_w - w_px as i32) / 2).clamp(work.left, max_x);
    let max_y = (work.bottom - h_px as i32).max(work.top);
    let y = work.top.clamp(work.top, max_y);
    (scale, w_px, h_px, x, y)
}

fn should_sample_heavy_stats(
    island_stats_open: bool,
    stats_pop_visible: bool,
    stats_pop_tab: Option<StatsTab>,
) -> bool {
    island_stats_open || (stats_pop_visible && stats_pop_tab == Some(StatsTab::Monitor))
}

fn apply_power_event_to_battery(bh: &mut BatteryHealth, ev: PowerEvent) {
    let prev_ac = bh.ac_online;
    let prev_charging = bh.charging;
    bh.has_battery = true;
    match ev {
        PowerEvent::PluggedIn(pct) => {
            bh.percent = pct.min(100);
            bh.ac_online = true;
            bh.charging = false;
        }
        PowerEvent::Unplugged(pct) | PowerEvent::LowBattery(pct) => {
            bh.percent = pct.min(100);
            bh.ac_online = false;
            bh.charging = false;
        }
    }
    if bh.ac_online != prev_ac || bh.charging != prev_charging {
        bh.rate_mw = None;
        bh.voltage_mv = None;
        bh.current_capacity_mwh = None;
    }
}

#[derive(Debug, Clone)]
enum IslandDragEvent {
    DragEnter {
        has_convertible: bool,
        screen_pt: (i32, i32),
    },
    DragOver {
        screen_pt: (i32, i32),
    },
    DragLeave,
    Drop {
        paths: Vec<PathBuf>,
        has_convertible: bool,
        screen_pt: (i32, i32),
    },
}

struct IslandDropTargetGuard {
    hwnd: HWND,
}

impl Drop for IslandDropTargetGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.hwnd);
            OleUninitialize();
        }
    }
}

#[windows::core::implement(windows::Win32::System::Ole::IDropTarget)]
struct IslandDropTarget {
    tx: mpsc::Sender<IslandDragEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    active: AtomicBool,
}

impl IslandDropTarget {
    fn emit(&self, event: IslandDragEvent) -> bool {
        if self.tx.send(event).is_err() {
            return false;
        }
        (self.wake)();
        true
    }
}

const ISLAND_FILE_DROP_FORMAT: FORMATETC = FORMATETC {
    cfFormat: CF_HDROP.0,
    ptd: std::ptr::null_mut(),
    dwAspect: DVASPECT_CONTENT.0,
    lindex: -1,
    tymed: TYMED_HGLOBAL.0 as u32,
};

fn island_allows_copy(effect: DROPEFFECT) -> bool {
    effect.0 & DROPEFFECT_COPY.0 != 0
}

fn island_drop_effect(can_copy: bool) -> DROPEFFECT {
    if can_copy {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

fn island_drop_paths(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let Ok(mut medium) = data.GetData(&ISLAND_FILE_DROP_FORMAT) else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let hdrop = HDROP(medium.u.hGlobal.0);
            if !hdrop.is_invalid() {
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for index in 0..count {
                    let required = DragQueryFileW(hdrop, index, None);
                    if required == 0 || required == u32::MAX {
                        continue;
                    }
                    let mut path = vec![0u16; required as usize + 1];
                    let written = DragQueryFileW(hdrop, index, Some(&mut path));
                    if written == required {
                        paths.push(PathBuf::from(OsString::from_wide(
                            &path[..written as usize],
                        )));
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
        paths
    }
}

impl IDropTarget_Impl for IslandDropTarget_Impl {
    fn DragEnter(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let effect = unsafe { effect.as_mut() }
            .ok_or_else(|| windows::core::Error::from_hresult(E_POINTER))?;
        let copy = island_allows_copy(*effect)
            && data.is_some_and(|d| unsafe { d.QueryGetData(&ISLAND_FILE_DROP_FORMAT).is_ok() });
        let has_convertible = if copy {
            data.map(island_drop_paths)
                .is_some_and(|paths| paths.iter().any(|p| is_convertible_file(p)))
        } else {
            false
        };
        let active = copy
            && self.emit(IslandDragEvent::DragEnter {
                has_convertible,
                screen_pt: (pt.x, pt.y),
            });
        self.active.store(active, Ordering::Relaxed);
        *effect = island_drop_effect(active);
        Ok(())
    }

    fn DragOver(
        &self,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let effect = unsafe { effect.as_mut() }
            .ok_or_else(|| windows::core::Error::from_hresult(E_POINTER))?;
        let active = island_allows_copy(*effect) && self.active.load(Ordering::Relaxed);
        if active {
            let _ = self.emit(IslandDragEvent::DragOver {
                screen_pt: (pt.x, pt.y),
            });
        }
        *effect = island_drop_effect(active);
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if self.active.swap(false, Ordering::Relaxed) {
            self.emit(IslandDragEvent::DragLeave);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let effect = unsafe { effect.as_mut() }
            .ok_or_else(|| windows::core::Error::from_hresult(E_POINTER))?;
        let was_active = self.active.swap(false, Ordering::Relaxed);
        let paths = if island_allows_copy(*effect) {
            data.map_or_else(Vec::new, island_drop_paths)
        } else {
            Vec::new()
        };
        let has_convertible = paths.iter().any(|p| is_convertible_file(p));
        let dropped = !paths.is_empty()
            && self.emit(IslandDragEvent::Drop {
                paths,
                has_convertible,
                screen_pt: (pt.x, pt.y),
            });
        if !dropped && was_active {
            self.emit(IslandDragEvent::DragLeave);
        }
        *effect = island_drop_effect(dropped);
        Ok(())
    }
}

fn install_island_drop_target(
    hwnd: HWND,
    tx: mpsc::Sender<IslandDragEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> windows::core::Result<IslandDropTargetGuard> {
    unsafe {
        OleInitialize(None)?;
        let target: IDropTarget = IslandDropTarget {
            tx,
            wake,
            active: AtomicBool::new(false),
        }
        .into();
        let result = RegisterDragDrop(hwnd, &target);
        drop(target);
        if let Err(error) = result {
            OleUninitialize();
            return Err(error);
        }
    }
    Ok(IslandDropTargetGuard { hwnd })
}

fn screen_pt_to_island_dip(hwnd: HWND, screen_pt: (i32, i32), scale: f32) -> Option<(f32, f32)> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let mut pt = POINT {
        x: screen_pt.0,
        y: screen_pt.1,
    };
    if unsafe { ScreenToClient(hwnd, &mut pt).as_bool() } {
        Some((pt.x as f32 / scale, pt.y as f32 / scale))
    } else {
        None
    }
}

fn cursor_at_island_top_edge(
    pt: POINT,
    bounds: RECT,
    dock_pos: DockPosition,
    island_x: i32,
    island_w_px: u32,
    dpi_scale: f32,
) -> bool {
    if dock_pos.is_top() {
        return false;
    }
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let top_edge_px = ((4.0 * scale).round() as i32).max(4);
    let edge_inset_px =
        ((40.0 * scale).round() as i32).clamp(20, (island_w_px as i32 / 4).max(20));
    pt.y >= bounds.top
        && pt.y <= bounds.top + top_edge_px
        && pt.x >= island_x + edge_inset_px
        && pt.x <= island_x + island_w_px as i32 - edge_inset_px
}

fn reposition_dock_for_edge(
    dock_hwnd: HWND,
    dock_view: &mut DockView,
    bounds: RECT,
    pos: DockPosition,
    dpi_scale: f32,
) -> (i32, i32, u32, u32) {
    let (x, y, w_px, h_px) = dock_host_rect(bounds, pos, dpi_scale);
    unsafe {
        let _ = SetWindowPos(
            dock_hwnd,
            HWND_TOPMOST,
            x,
            y,
            w_px as i32,
            h_px as i32,
            SWP_NOACTIVATE,
        );
    }
    dock_view.resize_host(w_px, h_px, dpi_scale);
    dock_view.reset_for_edge_change();
    HIT_STATE.with(|h| {
        let mut st = h.borrow_mut();
        st.dock_pos = pos;
        st.dock_host_w = w_px as f32 / dpi_scale;
        st.dock_host_h = h_px as f32 / dpi_scale;
        st.dock_hit_rect = (0.0, 0.0, 0.0, 0.0);
    });
    (x, y, w_px, h_px)
}

/// Computes the maximum physical-pixel `(width, height)` available for a dock-anchored popup
/// inside `work` without overlapping the dock clearance strip on `pos`.
#[allow(clippy::too_many_arguments)]
fn popup_available_space_px(
    work: RECT,
    bounds: RECT,
    pos: DockPosition,
    dock_thickness_dip: f32,
    dock_gap_dip: f32,
    margin_dip: f32,
    dpi_scale: f32,
) -> (i32, i32) {
    let clearance = ((dock_thickness_dip + dock_gap_dip + margin_dip) * dpi_scale).round() as i32;
    let pad = 8;
    match pos {
        DockPosition::Bottom => {
            let avail_w = (work.right - work.left - pad * 2).max(1);
            let top_limit = work.top + pad;
            let bottom_limit = (bounds.bottom - clearance).min(work.bottom - pad);
            let avail_h = (bottom_limit - top_limit).max(1);
            (avail_w, avail_h)
        }
        DockPosition::Top => {
            let avail_w = (work.right - work.left - pad * 2).max(1);
            let top_limit = (bounds.top + clearance).max(work.top + pad);
            let bottom_limit = work.bottom - pad;
            let avail_h = (bottom_limit - top_limit).max(1);
            (avail_w, avail_h)
        }
        DockPosition::Left => {
            let left_limit = (bounds.left + clearance).max(work.left + pad);
            let right_limit = work.right - pad;
            let avail_w = (right_limit - left_limit).max(1);
            let avail_h = (work.bottom - work.top - pad * 2).max(1);
            (avail_w, avail_h)
        }
        DockPosition::Right => {
            let left_limit = work.left + pad;
            let right_limit = (bounds.right - clearance).min(work.right - pad);
            let avail_w = (right_limit - left_limit).max(1);
            let avail_h = (work.bottom - work.top - pad * 2).max(1);
            (avail_w, avail_h)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn anchor_popup_to_dock(
    work: RECT,
    bounds: RECT,
    pos: DockPosition,
    dock_thickness_dip: f32,
    dock_gap_dip: f32,
    margin_dip: f32,
    anchor_screen_px: (i32, i32),
    popup_w_px: i32,
    popup_h_px: i32,
    dpi_scale: f32,
) -> (i32, i32) {
    let clearance = ((dock_thickness_dip + dock_gap_dip + margin_dip) * dpi_scale).round() as i32;
    let pad = 8;
    match pos {
        DockPosition::Bottom => (
            safe_clamp(
                anchor_screen_px.0 - popup_w_px / 2,
                work.left + pad,
                work.right - popup_w_px - pad,
            ),
            safe_clamp(
                bounds.bottom - clearance - popup_h_px,
                work.top + pad,
                work.bottom - popup_h_px - pad,
            ),
        ),
        DockPosition::Top => (
            safe_clamp(
                anchor_screen_px.0 - popup_w_px / 2,
                work.left + pad,
                work.right - popup_w_px - pad,
            ),
            safe_clamp(
                bounds.top + clearance,
                work.top + pad,
                work.bottom - popup_h_px - pad,
            ),
        ),
        DockPosition::Left => (
            safe_clamp(
                bounds.left + clearance,
                work.left + pad,
                work.right - popup_w_px - pad,
            ),
            safe_clamp(
                anchor_screen_px.1 - popup_h_px / 2,
                work.top + pad,
                work.bottom - popup_h_px - pad,
            ),
        ),
        DockPosition::Right => (
            safe_clamp(
                bounds.right - clearance - popup_w_px,
                work.left + pad,
                work.right - popup_w_px - pad,
            ),
            safe_clamp(
                anchor_screen_px.1 - popup_h_px / 2,
                work.top + pad,
                work.bottom - popup_h_px - pad,
            ),
        ),
    }
}

fn dock_action_anchor_screen(
    dock_origin: (i32, i32),
    dock_view: &DockView,
    target: DockAction,
    fallback_local: (f32, f32),
    dpi_scale: f32,
) -> (i32, i32) {
    let (lx, ly) = dock_view.hit_center(target).unwrap_or(fallback_local);
    (
        dock_origin.0 + (lx * dpi_scale).round() as i32,
        dock_origin.1 + (ly * dpi_scale).round() as i32,
    )
}

unsafe extern "system" fn dock_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let open_settings_msg = OPEN_SETTINGS_MSG.load(Ordering::Relaxed);
    if open_settings_msg != 0 && msg == open_settings_msg {
        push_event(UiEvent::OpenSettingsWindow);
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_WIN_KEY {
        push_event(UiEvent::WinKeyPressed);
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_RUN_DIALOG {
        push_event(UiEvent::WinRunPressed);
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_CONTROL_CENTER {
        push_event(UiEvent::HotkeyControlCenter);
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_ALT_TAB_STEP {
        push_event(UiEvent::AltTabStep { reverse: wp.0 != 0 });
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_ALT_TAB_COMMIT {
        push_event(UiEvent::AltTabCommit);
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_ALT_TAB_CANCEL {
        push_event(UiEvent::AltTabCancel);
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_ISLAND_PASTE {
        if let Some(clip) = read_clipboard_text() {
            push_event(UiEvent::IslandPaste(clip));
        }
        return LRESULT(0);
    }
    if msg == WM_CHALZDOCK_OUTSIDE_CLICK {
        push_event(UiEvent::OutsideClick);
        return LRESULT(0);
    }

    match msg {
        WM_NCHITTEST => {
            let sx = (lp.0 & 0xFFFF) as i16 as i32;
            let sy = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: sx, y: sy };
            let _ = ScreenToClient(hwnd, &mut pt);
            let hit = HIT_STATE.with(|h| {
                let st = h.borrow();
                let lx = pt.x as f32 / st.dpi_scale;
                let ly = pt.y as f32 / st.dpi_scale;
                dock_nchittest_hit(lx, ly, &st)
            });
            return LRESULT(if hit { HTCLIENT as isize } else { HTTRANSPARENT as isize });
        }
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let (x, y) = unpack_xy(lp);
            let left_down = (wp.0 & 0x0001usize) != 0; // MK_LBUTTON
            push_event(UiEvent::DockMouseMove(x, y, left_down));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::DockMouseLeave);
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            let (x, y) = unpack_xy(lp);
            let _ = SetCapture(hwnd);
            let captured = GetCapture() == hwnd;
            DOCK_CAPTURED.with(|c| c.set(captured));
            push_event(UiEvent::DockMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let (x, y) = unpack_xy(lp);
            let was_captured = DOCK_CAPTURED.with(|c| c.replace(false));
            if was_captured {
                RELEASING_CAPTURE.with(|r| r.set(true));
                let _ = ReleaseCapture();
                RELEASING_CAPTURE.with(|r| r.set(false));
            }
            push_event(UiEvent::DockMouseUp(x, y));
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            let intentional = RELEASING_CAPTURE.with(|r| r.get());
            if !intentional {
                DOCK_CAPTURED.with(|c| c.set(false));
                push_event(UiEvent::DockCaptureLost);
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let (x, y) = unpack_xy(lp);
            push_event(UiEvent::DockRightClick(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let sx = (lp.0 & 0xFFFF) as i16 as i32;
            let sy = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: sx, y: sy };
            let _ = ScreenToClient(hwnd, &mut pt);
            let scale = HIT_STATE.with(|h| h.borrow().dpi_scale).max(1.0);
            push_event(UiEvent::DockWheel(
                pt.x as f32 / scale,
                pt.y as f32 / scale,
                unpack_wheel(wp),
            ));
            return LRESULT(0);
        }
        WM_HOTKEY => {
            let id = wp.0 as i32;
            match id {
                HOTKEY_SPOTLIGHT_ALT | HOTKEY_SPOTLIGHT_CTRL => {
                    push_event(UiEvent::HotkeySpotlight);
                }
                HOTKEY_REVEAL_DOCK => {
                    push_event(UiEvent::HotkeyRevealDock);
                }
                HOTKEY_CONTROL_CENTER => {
                    push_event(UiEvent::HotkeyControlCenter);
                }
                HOTKEY_SYSTEM_MONITOR => {
                    push_event(UiEvent::HotkeySystemMonitor);
                }
                HOTKEY_CLOCK_POPUP => {
                    push_event(UiEvent::HotkeyClockPopup);
                }
                HOTKEY_TOGGLE_ISLAND => {
                    push_event(UiEvent::HotkeyToggleIsland);
                }
                HOTKEY_SETTINGS => {
                    push_event(UiEvent::HotkeySettings);
                }
                HOTKEY_COLOR_PICKER => {
                    push_event(UiEvent::HotkeyColorPicker);
                }
                HOTKEY_REGION_SNIP => {
                    push_event(UiEvent::HotkeyRegionSnip);
                }
                HOTKEY_TEXT_EXTRACT => {
                    push_event(UiEvent::HotkeyTextExtract);
                }
                HOTKEY_CLIPBOARD => {
                    push_event(UiEvent::HotkeyClipboard);
                }
                HOTKEY_SHOW_DESKTOP => {
                    push_event(UiEvent::HotkeyShowDesktop);
                }
                HOTKEY_SNAP_LEFT => push_event(UiEvent::HotkeySnap(SnapZone::LeftHalf)),
                HOTKEY_SNAP_RIGHT => push_event(UiEvent::HotkeySnap(SnapZone::RightHalf)),
                HOTKEY_SNAP_TOP => push_event(UiEvent::HotkeySnap(SnapZone::TopHalf)),
                HOTKEY_SNAP_BOTTOM => push_event(UiEvent::HotkeySnap(SnapZone::BottomHalf)),
                HOTKEY_SNAP_TL => push_event(UiEvent::HotkeySnap(SnapZone::TopLeft)),
                HOTKEY_SNAP_TR => push_event(UiEvent::HotkeySnap(SnapZone::TopRight)),
                HOTKEY_SNAP_BL => push_event(UiEvent::HotkeySnap(SnapZone::BottomLeft)),
                HOTKEY_SNAP_BR => push_event(UiEvent::HotkeySnap(SnapZone::BottomRight)),
                HOTKEY_SNAP_CENTER => push_event(UiEvent::HotkeySnap(SnapZone::Center)),
                HOTKEY_SNAP_MAXIMIZE => {
                    push_event(UiEvent::HotkeySnap(SnapZone::MaximizeToggle));
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            push_event(UiEvent::DisplayChanged);
            return LRESULT(0);
        }
        WM_SETTINGCHANGE => {
            if wp.0 == 0 || wp.0 == SPI_SETDESKWALLPAPER.0 as usize {
                push_event(UiEvent::WallpaperChanged);
            }
            return LRESULT(0);
        }
        WM_POWERBROADCAST => {
            if wp.0 == PBT_APMPOWERSTATUSCHANGE as usize {
                push_event(UiEvent::PowerStatusChanged);
            } else if wp.0 == PBT_POWERSETTINGCHANGE as usize {
                if let Some(pct) = parse_brightness_power_setting(lp.0 as *const u8) {
                    push_event(UiEvent::BrightnessChanged(pct));
                }
            }
            return LRESULT(1);
        }
        WM_WTSSESSION_CHANGE => {
            if wp.0 == WTS_SESSION_UNLOCK {
                push_event(UiEvent::SessionUnlocked);
            }
            return LRESULT(0);
        }
        WM_DEVICECHANGE => {
            if wp.0 == DBT_DEVNODES_CHANGED as usize
                || wp.0 == DBT_DEVICEARRIVAL as usize
                || wp.0 == DBT_DEVICEREMOVECOMPLETE as usize
            {
                push_event(UiEvent::DeviceTopologyChanged);
            }
            return LRESULT(1);
        }
        WM_INPUT => {
            let mut raw = RAWINPUT::default();
            let mut size = std::mem::size_of::<RAWINPUT>() as u32;
            let copied = GetRawInputData(
                HRAWINPUT(lp.0 as *mut std::ffi::c_void),
                RID_INPUT,
                Some((&mut raw as *mut RAWINPUT).cast()),
                &mut size,
                std::mem::size_of::<RAWINPUTHEADER>() as u32,
            );
            if copied != u32::MAX && raw.header.dwType == RIM_TYPEKEYBOARD.0 {
                let kb = raw.data.keyboard;
                if (u32::from(kb.Flags) & RI_KEY_BREAK) == 0 {
                    if kb.VKey == VK_CAPITAL.0 {
                        push_event(UiEvent::LockKeyPressed(LockKeyKind::CapsLock));
                    } else if kb.VKey == VK_NUMLOCK.0 {
                        push_event(UiEvent::LockKeyPressed(LockKeyKind::NumLock));
                    }
                }
            }
        }
        WM_CLOSE | WM_DESTROY => {
            push_event(UiEvent::Quit);
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn island_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            let sx = (lp.0 & 0xFFFF) as i16 as i32;
            let sy = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: sx, y: sy };
            let _ = ScreenToClient(hwnd, &mut pt);
            let hit = HIT_STATE.with(|h| {
                let st = h.borrow();
                let lx = pt.x as f32 / st.island_scale;
                let ly = pt.y as f32 / st.island_scale;
                if st.island_hidden {
                    let cx = ISLAND_HOST_W as f32 * 0.5;
                    ly <= 5.0 && lx >= (cx - 170.0) && lx <= (cx + 170.0)
                } else {
                    lx >= st.island_hit_rect.0
                        && lx <= st.island_hit_rect.2
                        && ly >= st.island_hit_rect.1
                        && ly <= st.island_hit_rect.3
                }
            });
            return LRESULT(if hit { HTCLIENT as isize } else { HTTRANSPARENT as isize });
        }
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let (x, y) = unpack_xy_with_scale(lp, HIT_STATE.with(|h| h.borrow().island_scale));
            push_event(UiEvent::IslandMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::IslandMouseLeave);
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => {
            let kb_active = HIT_STATE.with(|h| h.borrow().island_keyboard_input_active);
            return LRESULT(if kb_active {
                MA_ACTIVATE as isize
            } else {
                MA_NOACTIVATE as isize
            });
        }
        WM_LBUTTONDOWN => {
            let (x, y) = unpack_xy_with_scale(lp, HIT_STATE.with(|h| h.borrow().island_scale));
            push_event(UiEvent::IslandMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let (x, y) = unpack_xy_with_scale(lp, HIT_STATE.with(|h| h.borrow().island_scale));
            push_event(UiEvent::IslandClick(x, y));
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            push_event(UiEvent::IslandCaptureLost);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::IslandWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_CHAR => {
            let unit = (wp.0 & 0xFFFF) as u16;
            let decoded = ISLAND_HIGH_SURROGATE.with(|cell| {
                let mut pending = cell.get();
                let ch = decode_utf16_char(&mut pending, unit);
                cell.set(pending);
                ch
            });
            if let Some(ch) = decoded {
                push_event(UiEvent::IslandChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            if ctrl && (wp.0 as u32) == VK_V.0 as u32 {
                if let Some(clip) = read_clipboard_text() {
                    push_event(UiEvent::IslandPaste(clip));
                }
            }
            push_event(UiEvent::IslandKey(wp.0 as u32));
            return LRESULT(0);
        }
        WM_PASTE => {
            if let Some(clip) = read_clipboard_text() {
                push_event(UiEvent::IslandPaste(clip));
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            ISLAND_HIGH_SURROGATE.with(|cell| cell.set(0));
            push_event(UiEvent::IslandKillFocus);
            return LRESULT(0);
        }
        WM_CLIPBOARDUPDATE => {
            push_event(UiEvent::ClipboardUpdated);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    let event = match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let (x, y) = unpack_xy_with_scale(lp, HIT_STATE.with(|h| h.borrow().settings_scale));
            UiEvent::SettingsMouseMove(x, y)
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            UiEvent::SettingsMouseLeave {
                captured: GetCapture() == hwnd,
            }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = unpack_xy_with_scale(lp, HIT_STATE.with(|h| h.borrow().settings_scale));
            if !is_header_drag_point(x, y) {
                SetCapture(hwnd);
            }
            UiEvent::SettingsMouseDown(x, y)
        }
        WM_LBUTTONUP => {
            release_settings_capture(hwnd);
            UiEvent::SettingsMouseUp
        }
        WM_RBUTTONUP => {
            let (x, y) = unpack_xy_with_scale(lp, HIT_STATE.with(|h| h.borrow().settings_scale));
            UiEvent::SettingsRightClick(x, y)
        }
        WM_MOUSEWHEEL => UiEvent::SettingsWheel(unpack_wheel(wp)),
        WM_CAPTURECHANGED => {
            if RELEASING_CAPTURE.with(|r| r.get()) {
                return LRESULT(0);
            }
            UiEvent::SettingsMouseUp
        }
        WM_DPICHANGED => {
            if !hwnd.0.is_null() && !IsWindowVisible(hwnd).as_bool() {
                return LRESULT(0);
            }
            let new_dpi = (wp.0 & 0xFFFF) as u32;
            let new_dpi_scale = (new_dpi as f32 / 96.0).max(0.5);
            let suggested = *(lp.0 as *const RECT);
            let work = settings_work_area(hwnd, Some(&suggested));
            let (scale, rect) = fit_settings_rect(new_dpi_scale, suggested, work);
            HIT_STATE.with(|h| h.borrow_mut().settings_scale = scale);
            position_settings(hwnd, rect);
            UiEvent::SettingsDpiChanged(new_dpi_scale, rect)
        }
        WM_MOVE => UiEvent::SettingsPaint,
        WM_EXITSIZEMOVE => UiEvent::SettingsMoveCompleted,
        WM_KEYDOWN => UiEvent::SettingsKey(wp.0 as u16),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            UiEvent::SettingsPaint
        }
        WM_CLOSE => UiEvent::SettingsClose,
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    };
    push_event(event);
    LRESULT(0)
}

unsafe extern "system" fn start_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().start_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StartMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::StartMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().start_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StartClick(x, y));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().start_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StartRightClick(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::StartWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32) {
                push_event(UiEvent::StartChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::StartKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::StartPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                push_event(UiEvent::StartDeactivate);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn spot_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().spot_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::SpotMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::SpotMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().spot_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::SpotClick(x, y));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().spot_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::SpotlightRightClick(x, y));
            return LRESULT(0);
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32) {
                push_event(UiEvent::SpotChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::SpotKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::SpotPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                push_event(UiEvent::SpotDeactivate);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn clip_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().clip_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::ClipMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::ClipMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().clip_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::ClipClick(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::ClipWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32) {
                push_event(UiEvent::ClipChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            push_event(UiEvent::ClipKey {
                vk: wp.0 as u16,
                ctrl,
                shift,
            });
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::ClipPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == WA_INACTIVE as usize {
                push_event(UiEvent::ClipDeactivate);
                return LRESULT(0);
            }
            push_event(UiEvent::ClipActivate);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

static RUN_HIGH_SURROGATE: AtomicU16 = AtomicU16::new(0);

unsafe extern "system" fn run_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().run_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::RunMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::RunMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let scale = HIT_STATE.with(|h| h.borrow().run_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::RunMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().run_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::RunMouseUp(x, y));
            return LRESULT(0);
        }
        WM_CHAR => {
            let unit = wp.0 as u16;
            if (0xD800..=0xDBFF).contains(&unit) {
                RUN_HIGH_SURROGATE.store(unit, Ordering::Relaxed);
                return LRESULT(0);
            }
            if (0xDC00..=0xDFFF).contains(&unit) {
                let hi = RUN_HIGH_SURROGATE.swap(0, Ordering::Relaxed);
                if (0xD800..=0xDBFF).contains(&hi) {
                    if let Some(Ok(ch)) = char::decode_utf16([hi, unit]).next() {
                        push_event(UiEvent::RunChar(ch));
                    }
                }
                return LRESULT(0);
            }
            RUN_HIGH_SURROGATE.store(0, Ordering::Relaxed);
            if let Some(ch) = char::from_u32(unit as u32) {
                push_event(UiEvent::RunChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            push_event(UiEvent::RunKey {
                vk: wp.0 as u16,
                ctrl,
                shift,
            });
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::RunPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                push_event(UiEvent::RunDeactivate);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn tray_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let (x, y) = unpack_xy(lp);
            push_event(UiEvent::TrayMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::TrayMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let (x, y) = unpack_xy(lp);
            push_event(UiEvent::TrayClick(x, y));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let (x, y) = unpack_xy(lp);
            push_event(UiEvent::TrayRightClick(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::TrayWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::TrayKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::TrayPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == WA_INACTIVE as usize {
                push_event(UiEvent::TrayDeactivate);
            } else {
                let _ = SetFocus(hwnd);
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            push_event(UiEvent::TrayClose);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn audio_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().audio_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::AudioMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::AudioMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            unsafe {
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
                SetCapture(hwnd);
            }
            let scale = HIT_STATE.with(|h| h.borrow().audio_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::AudioMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().audio_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::AudioMouseUp(x, y));
            unsafe {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            push_event(UiEvent::AudioCancelDrag);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::AudioWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_CHAR => {
            let unit = (wp.0 & 0xFFFF) as u16;
            let decoded = AUDIO_HIGH_SURROGATE.with(|cell| {
                let mut pending = cell.get();
                let ch = decode_utf16_char(&mut pending, unit);
                cell.set(pending);
                ch
            });
            if let Some(ch) = decoded {
                push_event(UiEvent::AudioChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::AudioKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::AudioPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                push_event(UiEvent::AudioDeactivate);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

thread_local! {
    static CLOCK_HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
    static MEMO_DLG_HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
    static AUDIO_HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
    static ISLAND_HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
}

fn decode_utf16_char(pending: &mut u16, code_unit: u16) -> Option<char> {
    if (0xD800..=0xDBFF).contains(&code_unit) {
        *pending = code_unit;
        return None;
    }
    if (0xDC00..=0xDFFF).contains(&code_unit) {
        let high = std::mem::take(pending);
        if (0xD800..=0xDBFF).contains(&high) {
            let cp = 0x10000 + (((high as u32 - 0xD800) << 10) | (code_unit as u32 - 0xDC00));
            return char::from_u32(cp);
        }
        return None;
    }
    *pending = 0;
    char::from_u32(code_unit as u32)
}

fn safe_clamp(val: i32, lo: i32, hi: i32) -> i32 {
    if hi < lo {
        lo
    } else {
        val.clamp(lo, hi)
    }
}

fn fitted_popup_scale(
    logical_w: u32,
    logical_h: u32,
    dpi_scale: f32,
    avail_w: i32,
    avail_h: i32,
) -> f32 {
    dpi_scale
        .min(avail_w.max(1) as f32 / logical_w.max(1) as f32)
        .min(avail_h.max(1) as f32 / logical_h.max(1) as f32)
        .max(0.5)
}

unsafe extern "system" fn clock_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            unsafe {
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().clock_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::ClockMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::ClockMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().clock_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::ClockClick(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) as u16) as i16 as i32;
            push_event(UiEvent::ClockWheel(delta));
            return LRESULT(0);
        }
        WM_CHAR => {
            let unit = (wp.0 & 0xFFFF) as u16;
            let decoded = CLOCK_HIGH_SURROGATE.with(|cell| {
                let mut pending = cell.get();
                let ch = decode_utf16_char(&mut pending, unit);
                cell.set(pending);
                ch
            });
            if let Some(ch) = decoded {
                push_event(UiEvent::ClockChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::ClockKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::ClockPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                CLOCK_HIGH_SURROGATE.with(|cell| cell.set(0));
                push_event(UiEvent::ClockDeactivate);
                return LRESULT(0);
            }
            push_event(UiEvent::ClockActivate);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn memo_dlg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            unsafe {
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().memo_dialog_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::MemoDlgMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::MemoDlgMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().memo_dialog_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::MemoDlgClick(x, y));
            return LRESULT(0);
        }
        WM_CHAR => {
            let unit = (wp.0 & 0xFFFF) as u16;
            let decoded = MEMO_DLG_HIGH_SURROGATE.with(|cell| {
                let mut pending = cell.get();
                let ch = decode_utf16_char(&mut pending, unit);
                cell.set(pending);
                ch
            });
            if let Some(ch) = decoded {
                push_event(UiEvent::MemoDlgChar(ch));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::MemoDlgKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::MemoDlgPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                MEMO_DLG_HIGH_SURROGATE.with(|cell| cell.set(0));
                push_event(UiEvent::MemoDlgDeactivate);
                return LRESULT(0);
            }
            push_event(UiEvent::MemoDlgActivate);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn memo_dialog_anchor(
    clock_pop: &LazyPopup<ClockPopupView>,
    clock_hwnd: HWND,
    work: RECT,
    island_x: i32,
    island_y: i32,
    island_w_px: u32,
    island_h_px: u32,
    dlg_w: i32,
    dlg_h: i32,
    dpi_scale: f32,
) -> (i32, i32) {
    let gap = (12.0 * dpi_scale).round() as i32;
    let cal_rect = if clock_pop.is_visible(|cv| cv.visible) {
        let mut r = RECT::default();
        unsafe { GetWindowRect(clock_hwnd, &mut r) }.ok().map(|_| r)
    } else {
        None
    };
    let (raw_x, raw_y) = if let Some(r) = cal_rect {
        let right_x = r.right + gap;
        let left_x = r.left - gap - dlg_w;
        if right_x + dlg_w <= work.right - 8 {
            (right_x, r.top)
        } else if left_x >= work.left + 8 {
            (left_x, r.top)
        } else {
            let cx = work.left + (work.right - work.left - dlg_w) / 2;
            let cy = work.top + (work.bottom - work.top - dlg_h) / 2;
            (cx, cy)
        }
    } else {
        let island_cx = island_x + (island_w_px as i32) / 2;
        (island_cx - dlg_w / 2, island_y + island_h_px as i32 + gap)
    };
    (
        safe_clamp(raw_x, work.left + 8, work.right - dlg_w - 8),
        safe_clamp(raw_y, work.top + 8, work.bottom - dlg_h - 8),
    )
}

fn refresh_memo_views_after_dialog(
    island_view: &mut DynamicIslandView,
    clock_pop: &mut LazyPopup<ClockPopupView>,
    cfg: &AppConfig,
    force_island_render: &mut bool,
) {
    island_view.refresh_memos_from_disk();
    *force_island_render = true;
    if let Some(cv) = clock_pop.as_mut().filter(|cv| cv.visible) {
        cv.render(cfg);
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_memo_dialog_event(
    ev: MemoDialogEvent,
    memo_dlg_pop: &mut LazyPopup<MemoDialogView>,
    memo_dlg_hwnd: HWND,
    clock_pop: &mut LazyPopup<ClockPopupView>,
    clock_hwnd: HWND,
    island_view: &mut DynamicIslandView,
    cfg: &AppConfig,
    force_island_render: &mut bool,
    overlay_opened_at: &mut Instant,
) {
    match ev {
        MemoDialogEvent::None => {}
        MemoDialogEvent::Redraw => {
            if let Some(dv) = memo_dlg_pop.as_mut().filter(|dv| dv.visible) {
                dv.render(cfg);
            }
        }
        MemoDialogEvent::Close => {
            memo_dlg_pop.close(memo_dlg_hwnd, |v| v.visible = false);
            unsafe {
                let _ = SetForegroundWindow(clock_hwnd);
            }
            *overlay_opened_at = Instant::now();
        }
        MemoDialogEvent::Saved | MemoDialogEvent::Deleted => {
            memo_dlg_pop.close(memo_dlg_hwnd, |v| v.visible = false);
            refresh_memo_views_after_dialog(island_view, clock_pop, cfg, force_island_render);
            unsafe {
                let _ = SetForegroundWindow(clock_hwnd);
            }
            *overlay_opened_at = Instant::now();
        }
        MemoDialogEvent::Changed => {
            refresh_memo_views_after_dialog(island_view, clock_pop, cfg, force_island_render);
            if let Some(dv) = memo_dlg_pop.as_mut().filter(|dv| dv.visible) {
                dv.render(cfg);
            }
        }
    }
}

unsafe extern "system" fn stats_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().stats_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StatsMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::StatsMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let scale = HIT_STATE.with(|h| h.borrow().stats_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StatsMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().stats_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StatsClick(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::StatsWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::StatsKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::StatsPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                push_event(UiEvent::StatsDeactivate);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn app_menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().app_menu_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::AppMenuMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::AppMenuMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().app_menu_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::AppMenuClick(x, y));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::AppMenuKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::AppMenuPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                push_event(UiEvent::AppMenuDeactivate);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn preview_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().preview_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::PreviewMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::PreviewMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let scale = HIT_STATE.with(|h| h.borrow().preview_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::PreviewMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().preview_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::PreviewMouseUp(x, y));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::PreviewPaint);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn expose_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().expose_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::ExposeMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::ExposeMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let scale = HIT_STATE.with(|h| h.borrow().expose_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::ExposeMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().expose_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::ExposeMouseUp(x, y));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
            push_event(UiEvent::ExposeKey {
                vk: wp.0 as u16,
                shift,
            });
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::ExposePaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == WA_INACTIVE as usize {
                push_event(UiEvent::ExposeDeactivate);
            } else {
                let _ = SetFocus(hwnd);
            }
        }
        WM_CLOSE => {
            push_event(UiEvent::ExposeClose);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn stack_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            ensure_mouse_track(hwnd);
            let scale = HIT_STATE.with(|h| h.borrow().stack_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StackMouseMove(x, y));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_mouse_track(hwnd);
            push_event(UiEvent::StackMouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let scale = HIT_STATE.with(|h| h.borrow().stack_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StackMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().stack_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StackMouseUp(x, y));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let scale = HIT_STATE.with(|h| h.borrow().stack_scale);
            let (x, y) = unpack_xy_with_scale(lp, scale);
            push_event(UiEvent::StackRightClick(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::StackWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::StackKey(wp.0 as u16));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            push_event(UiEvent::StackPaint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 {
                push_event(UiEvent::StackDeactivate);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn screen_tool_dpi() -> f32 {
    f32::from_bits(SCREEN_TOOL_DPI.load(Ordering::Relaxed)).max(0.5)
}

unsafe extern "system" fn screen_tool_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            if let Ok(cur) = LoadCursorW(None, IDC_CROSS) {
                SetCursor(cur);
            }
            return LRESULT(1);
        }
        WM_MOUSEMOVE => {
            let (x, y) = unpack_xy_with_scale(lp, screen_tool_dpi());
            push_event(UiEvent::ScreenToolMouseMove(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            SCREEN_TOOL_DRAGGING.store(true, Ordering::Release);
            let _ = SetCapture(hwnd);
            let (x, y) = unpack_xy_with_scale(lp, screen_tool_dpi());
            push_event(UiEvent::ScreenToolMouseDown(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            SCREEN_TOOL_DRAGGING.store(false, Ordering::Release);
            if GetCapture() == hwnd {
                SCREEN_TOOL_RELEASING_CAPTURE.store(true, Ordering::Release);
                let _ = ReleaseCapture();
                SCREEN_TOOL_RELEASING_CAPTURE.store(false, Ordering::Release);
            }
            let (x, y) = unpack_xy_with_scale(lp, screen_tool_dpi());
            push_event(UiEvent::ScreenToolMouseUp(x, y));
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            let intentional = SCREEN_TOOL_RELEASING_CAPTURE.swap(false, Ordering::AcqRel);
            let was_dragging = SCREEN_TOOL_DRAGGING.swap(false, Ordering::AcqRel);
            if !intentional
                && SCREEN_TOOL_ACTIVE.load(Ordering::Acquire)
                && lp.0 != (hwnd.0 as isize)
                && was_dragging
            {
                push_event(UiEvent::ScreenToolCancel);
            }
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            push_event(UiEvent::ScreenToolCancel);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::ScreenToolWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            push_event(UiEvent::ScreenToolKeyDown(wp.0 as u16));
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            if SCREEN_TOOL_ACTIVE.load(Ordering::Acquire) {
                push_event(UiEvent::ScreenToolCancel);
            }
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn alt_tab_dpi() -> f32 {
    f32::from_bits(ALT_TAB_DPI.load(Ordering::Relaxed)).max(0.5)
}

unsafe extern "system" fn alt_tab_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = unpack_xy_with_scale(lp, alt_tab_dpi());
            push_event(UiEvent::AltTabMouseMove(x, y));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let (x, y) = unpack_xy_with_scale(lp, alt_tab_dpi());
            push_event(UiEvent::AltTabClick(x, y));
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            push_event(UiEvent::AltTabCancel);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            push_event(UiEvent::AltTabWheel(unpack_wheel(wp)));
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn register_class(
    class_name: PCWSTR,
    proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) {
    register_class_with_cursor(class_name, proc, None);
}

fn register_class_with_cursor(
    class_name: PCWSTR,
    proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    cursor_name: Option<PCWSTR>,
) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let h_cursor = cursor_name
            .and_then(|name| LoadCursorW(None, name).ok())
            .unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(proc),
            hInstance: hinst.into(),
            hCursor: h_cursor,
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
    }
}

fn primary_dpi_scale() -> f32 {
    unsafe {
        let hmon = windows::Win32::Graphics::Gdi::MonitorFromPoint(
            POINT { x: 0, y: 0 },
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY,
        );
        let mut dx = 96u32;
        let mut dy = 96u32;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            return (dx as f32 / 96.0).clamp(1.0, 3.0);
        }
    }
    1.0
}

fn open_shelf_file(path: &str) {
    if path.is_empty() || !std::path::Path::new(path).exists() {
        return;
    }
    let wide = wide_null(path);
    unsafe {
        ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn reveal_file_in_explorer(path: &Path) {
    if path.exists() {
        let arg = format!("/select,\"{}\"", path.display());
        let wide_arg = wide_null(&arg);
        unsafe {
            ShellExecuteW(
                HWND::default(),
                w!("open"),
                w!("explorer.exe"),
                PCWSTR(wide_arg.as_ptr()),
                None,
                SW_SHOWNORMAL,
            );
        }
    } else if let Some(parent) = path.parent().filter(|p| p.exists()) {
        open_shelf_file(&parent.to_string_lossy());
    }
}

fn launch_system32_tool(exe_name: &str) -> bool {
    let mut stack_dir = [0u16; 260];
    let len = unsafe {
        windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut stack_dir))
    } as usize;
    if len == 0 {
        return false;
    }
    let mut wide = if len < stack_dir.len() {
        stack_dir[..len].to_vec()
    } else {
        let mut dyn_dir = vec![0u16; len + 1];
        let dyn_len = unsafe {
            windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut dyn_dir))
        } as usize;
        if dyn_len == 0 || dyn_len >= dyn_dir.len() {
            return false;
        }
        dyn_dir[..dyn_len].to_vec()
    };
    if wide.last().copied() != Some(b'\\' as u16) {
        wide.push(b'\\' as u16);
    }
    wide.extend(exe_name.encode_utf16());
    wide.push(0);
    let hinst = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    (hinst.0 as isize) > 32
}

fn copy_text_to_clipboard(text: &str) {
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let wide = wide_null(text);
        let bytes = wide.len() * std::mem::size_of::<u16>();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(CF_UNICODETEXT, windows::Win32::Foundation::HANDLE(hmem.0));
            }
        }
        let _ = CloseClipboard();
    }
}

fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hmem = windows::Win32::Foundation::HGLOBAL(handle.0);
            let max_u16 = (GlobalSize(hmem) / std::mem::size_of::<u16>()).min(1024);
            if max_u16 == 0 {
                return None;
            }
            let ptr = GlobalLock(hmem) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let bounded = std::slice::from_raw_parts(ptr, max_u16);
            let mut len = bounded.iter().position(|&u| u == 0).unwrap_or(max_u16);
            if len > 0 && len == max_u16 && (0xD800..=0xDBFF).contains(&bounded[len - 1]) {
                len -= 1;
            }
            let text = String::from_utf16_lossy(&bounded[..len]);
            let _ = GlobalUnlock(hmem);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

fn send_win_b() {
    unsafe {
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_LWIN,
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_B,
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_B,
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_LWIN,
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
        ];
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn lock_pc() {
    let _ = Command::new("rundll32.exe")
        .args(["user32.dll,LockWorkStation"])
        .spawn();
}

fn restart_pc() {
    let _ = Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
}

fn shutdown_pc() {
    let _ = Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
}

fn run_power_command_checked<F>(
    runner: F,
    fail_title: &'static str,
    fail_body: &'static str,
    fail_tx: &std::sync::mpsc::Sender<(&'static str, &'static str)>,
) where
    F: FnOnce() -> std::io::Result<std::process::ExitStatus>,
{
    let ok = matches!(runner(), Ok(status) if status.success());
    if !ok {
        let _ = fail_tx.send((fail_title, fail_body));
    }
}

fn spawn_power_shutdown_command(
    thread_name: &str,
    args: &'static [&'static str],
    fail_title: &'static str,
    fail_body: &'static str,
    fail_tx: &std::sync::mpsc::Sender<(&'static str, &'static str)>,
) {
    let tx = fail_tx.clone();
    if std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            run_power_command_checked(
                || {
                    Command::new("shutdown.exe")
                        .args(args)
                        .creation_flags(CREATE_NO_WINDOW.0)
                        .status()
                },
                fail_title,
                fail_body,
                &tx,
            );
        })
        .is_err()
    {
        let _ = fail_tx.send((fail_title, fail_body));
    }
}

fn update_and_restart_pc(fail_tx: &std::sync::mpsc::Sender<(&'static str, &'static str)>) {
    spawn_power_shutdown_command(
        "update-restart-pc",
        &["/r", "/t", "0", "/d", "p:2:17"],
        "Restart failed",
        "Open Windows Update to finish restarting",
        fail_tx,
    );
}

fn update_and_shutdown_pc(fail_tx: &std::sync::mpsc::Sender<(&'static str, &'static str)>) {
    spawn_power_shutdown_command(
        "update-shutdown-pc",
        &["/s", "/t", "0", "/d", "p:2:17"],
        "Shut down failed",
        "Open Windows Update to finish restarting",
        fail_tx,
    );
}

fn is_ms_settings_uri(target: &str) -> bool {
    target.starts_with("ms-settings:")
}

fn launch_ms_settings_uri(uri: &str) -> bool {
    if !is_ms_settings_uri(uri) {
        return false;
    }
    let wide = wide_null(uri);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    }
    .0 as isize
        > 32
}

fn launch_catalog_target(target: &str) {
    if is_ms_settings_uri(target) {
        let _ = launch_ms_settings_uri(target);
    } else {
        launch_target(target);
    }
}

fn show_overlay(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, cfg: &AppConfig) {
    let exclude = cfg.is_liquid_glass() && cfg.glass_live_refraction;
    let _ = set_window_capture_excluded(hwnd, exclude);
    unsafe {
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
        apply_dwm_backdrop(hwnd, backdrop_mode_for(cfg));
        let _ = AllowSetForegroundWindow(std::process::id());
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Shows an activatable DirectComposition overlay WITHOUT applying any HWND-wide DWM
/// Acrylic/Mica backdrop, keeping cleared `(0, 0, 0, 0)` margins 100% transparent.
fn show_transparent_overlay(
    hwnd: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    cfg: &AppConfig,
    activate: bool,
) {
    let exclude = cfg.is_liquid_glass() && cfg.glass_live_refraction;
    let _ = set_window_capture_excluded(hwnd, exclude);
    unsafe {
        if activate {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = AllowSetForegroundWindow(std::process::id());
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
        } else {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

fn show_overlay_noactivate(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, cfg: &AppConfig) {
    let exclude = cfg.is_liquid_glass() && cfg.glass_live_refraction;
    let _ = set_window_capture_excluded(hwnd, exclude);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        apply_dwm_backdrop(hwnd, backdrop_mode_for(cfg));
    }
}

fn set_island_keyboard_focus(
    island_hwnd: HWND,
    focused: bool,
    weather_prev_fg: &mut Option<HWND>,
) {
    unsafe {
        let ex = GetWindowLongPtrW(island_hwnd, GWL_EXSTYLE);
        let noact = WS_EX_NOACTIVATE.0 as isize;
        if focused {
            let prev = GetForegroundWindow();
            if !prev.0.is_null() && prev != island_hwnd && IsWindow(prev).as_bool() {
                *weather_prev_fg = Some(prev);
            }
            if (ex & noact) != 0 {
                SetWindowLongPtrW(island_hwnd, GWL_EXSTYLE, ex & !noact);
            }
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = SwitchToThisWindow(island_hwnd, true);
            let _ = BringWindowToTop(island_hwnd);
            let _ = SetForegroundWindow(island_hwnd);
            if GetForegroundWindow() == island_hwnd {
                let _ = SetFocus(island_hwnd);
            }
        } else {
            if (ex & noact) == 0 {
                SetWindowLongPtrW(island_hwnd, GWL_EXSTYLE, ex | noact);
            }
            let prev = weather_prev_fg.take();
            if GetForegroundWindow() == island_hwnd || GetFocus() == island_hwnd {
                let restored = prev.is_some_and(|prev_hwnd| {
                    !prev_hwnd.0.is_null()
                        && prev_hwnd != island_hwnd
                        && IsWindow(prev_hwnd).as_bool()
                        && IsWindowVisible(prev_hwnd).as_bool()
                        && SetForegroundWindow(prev_hwnd).as_bool()
                });
                if !restored || GetFocus() == island_hwnd {
                    let _ = SetFocus(HWND::default());
                }
            }
        }
    }
}

fn split_authority_and_tail(rest: &str) -> (&str, &str) {
    match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    }
}

fn is_safe_url_tail(tail: &str) -> bool {
    let bytes = tail.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
            continue;
        }
        let allowed = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
                    | b'?'
                    | b'#'
            );
        if !allowed {
            return false;
        }
        i += 1;
    }
    true
}

fn is_valid_http_authority(authority: &str, require_dot_tld: bool) -> bool {
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || authority.contains('"')
        || authority.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }

    let (host, port_opt) = if let Some(rest) = authority.strip_prefix('[') {
        if require_dot_tld {
            return false;
        }
        let Some((ipv6, after)) = rest.split_once(']') else {
            return false;
        };
        if ipv6.is_empty()
            || !ipv6
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return false;
        }
        if after.is_empty() {
            return true;
        }
        let Some(port) = after.strip_prefix(':') else {
            return false;
        };
        return !port.is_empty()
            && port.len() <= 5
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u16>().is_ok();
    } else if let Some((h, port)) = authority.split_once(':') {
        (h, Some(port))
    } else {
        (authority, None)
    };

    if let Some(port) = port_opt {
        if port.is_empty()
            || port.len() > 5
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().is_err()
        {
            return false;
        }
    }

    if !require_dot_tld && host.eq_ignore_ascii_case("localhost") {
        return true;
    }

    if !require_dot_tld {
        let mut octets = host.split('.');
        let is_ipv4 = octets.clone().count() == 4
            && octets.all(|part| {
                !part.is_empty()
                    && part.bytes().all(|b| b.is_ascii_digit())
                    && part.parse::<u8>().is_ok()
            });
        if is_ipv4 {
            return true;
        }
    }

    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || (require_dot_tld && !host.contains('.'))
    {
        return false;
    }

    let mut last_label = "";
    for label in host.split('.') {
        if label.is_empty()
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
        last_label = label;
    }

    if require_dot_tld {
        last_label.len() >= 2 && last_label.bytes().all(|b| b.is_ascii_alphabetic())
    } else {
        true
    }
}

fn is_safe_http_url(url: &str) -> bool {
    if url.is_empty()
        || url.contains('"')
        || url.contains('\\')
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let rest = if url
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        &url[8..]
    } else if url
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        &url[7..]
    } else {
        return false;
    };
    let (authority, tail) = split_authority_and_tail(rest);
    is_valid_http_authority(authority, false) && is_safe_url_tail(tail)
}

fn open_http_url_in_default_browser(url: &str) {
    if !is_safe_http_url(url) {
        return;
    }
    let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn build_default_browser_search_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }

    let has_whitespace = trimmed.chars().any(char::is_whitespace);
    if !has_whitespace {
        if is_safe_http_url(trimmed) {
            return Some(trimmed.to_string());
        }
        let lower = trimmed.to_ascii_lowercase();
        if !lower.contains("://") && looks_like_bare_url_or_hostname(trimmed) {
            let candidate = format!("https://{trimmed}");
            if is_safe_http_url(&candidate) {
                return Some(candidate);
            }
        }
    }

    Some(format!(
        "https://www.baidu.com/s?wd={}",
        crate::sys::weather::percent_encode_query(trimmed)
    ))
}

fn looks_like_bare_url_or_hostname(candidate: &str) -> bool {
    let (authority, tail) = split_authority_and_tail(candidate);
    is_valid_http_authority(authority, true) && is_safe_url_tail(tail)
}

fn saved_to_weather_loc(saved: Option<&SavedWeatherLocation>) -> Option<WeatherLocation> {
    saved.map(|s| WeatherLocation {
        city: s.city.clone(),
        region: s.region.clone(),
        country: s.country.clone(),
        lat: s.lat,
        lon: s.lon,
    })
}

fn weather_to_saved_loc(loc: &WeatherLocation) -> SavedWeatherLocation {
    SavedWeatherLocation {
        city: loc.city.clone(),
        region: loc.region.clone(),
        country: loc.country.clone(),
        lat: loc.lat,
        lon: loc.lon,
    }
}

fn sync_island_slider_capture(island_hwnd: HWND, dragging: bool) {
    if !dragging && unsafe { GetCapture() == island_hwnd } {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

fn open_path_shell(path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn pick_folder_dialog(owner: HWND) -> Option<PathBuf> {
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .ok()?;
    let _com = ComGuard;

    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let _ = dialog.SetTitle(w!("Pin Folder to Dock"));
        dialog.Show(owner).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
        let path_str = path_str?;
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }
}

fn pick_convert_files_dialog(owner: HWND) -> Vec<PathBuf> {
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .is_err()
    {
        return Vec::new();
    }
    let _com = ComGuard;

    unsafe {
        let Ok(dialog) =
            CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(
            opts | FOS_ALLOWMULTISELECT
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_FILEMUSTEXIST,
        );
        let filters = [COMDLG_FILTERSPEC {
            pszName: w!("Images & PDF (*.jpg;*.jpeg;*.png;*.bmp;*.webp;*.gif;*.tif;*.tiff;*.heic;*.heif;*.pdf)"),
            pszSpec: w!("*.jpg;*.jpeg;*.png;*.bmp;*.webp;*.gif;*.tif;*.tiff;*.heic;*.heif;*.pdf"),
        }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetTitle(w!("Add Images or PDFs to Convert"));
        if dialog.Show(owner).is_err() {
            return Vec::new();
        }
        let Ok(results) = dialog.GetResults() else {
            return Vec::new();
        };
        let count = results.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(item) = results.GetItemAt(i) {
                if let Ok(raw) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    let path_str = raw.to_string().ok();
                    CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
                    if let Some(s) = path_str {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            out.push(PathBuf::from(trimmed));
                        }
                    }
                }
            }
        }
        out
    }
}

fn spawn_convert_files_picker(
    owner: HWND,
    slot: &mut Option<mpsc::Receiver<Vec<PathBuf>>>,
) {
    if slot.is_some() {
        return;
    }
    let owner_raw = owner.0 as isize;
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
    if std::thread::Builder::new()
        .name("convert-files-picker".into())
        .spawn(move || {
            let owner_hwnd = HWND(owner_raw as *mut std::ffi::c_void);
            let _ = tx.send(pick_convert_files_dialog(owner_hwnd));
        })
        .is_ok()
    {
        *slot = Some(rx);
    }
}

fn poll_convert_files_picker_rx(
    slot: &mut Option<mpsc::Receiver<Vec<PathBuf>>>,
) -> Option<Vec<PathBuf>> {
    match slot.as_ref()?.try_recv() {
        Ok(picked) => {
            *slot = None;
            Some(picked)
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            *slot = None;
            Some(Vec::new())
        }
        Err(mpsc::TryRecvError::Empty) => None,
    }
}

fn pick_convert_output_dir_dialog(owner: HWND) -> Option<PathBuf> {
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .ok()?;
    let _com = ComGuard;

    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let _ = dialog.SetTitle(w!("Choose Converter Save Folder"));
        dialog.Show(owner).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
        let path_str = path_str?;
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }
}

fn spawn_convert_output_dir_picker(
    owner: HWND,
    slot: &mut Option<mpsc::Receiver<Option<PathBuf>>>,
) {
    if slot.is_some() {
        return;
    }
    let owner_raw = owner.0 as isize;
    let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
    if std::thread::Builder::new()
        .name("convert-dir-picker".into())
        .spawn(move || {
            let owner_hwnd = HWND(owner_raw as *mut std::ffi::c_void);
            let _ = tx.send(pick_convert_output_dir_dialog(owner_hwnd));
        })
        .is_ok()
    {
        *slot = Some(rx);
    }
}

fn poll_convert_output_dir_picker_rx(
    slot: &mut Option<mpsc::Receiver<Option<PathBuf>>>,
) -> Option<Option<PathBuf>> {
    match slot.as_ref()?.try_recv() {
        Ok(picked) => {
            *slot = None;
            Some(picked)
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            *slot = None;
            Some(None)
        }
        Err(mpsc::TryRecvError::Empty) => None,
    }
}

fn pick_qr_files_dialog(owner: HWND) -> Vec<PathBuf> {
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
        return Vec::new();
    }
    let _com = ComGuard;

    unsafe {
        let Ok(dialog) =
            CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(
            opts | FOS_ALLOWMULTISELECT
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_FILEMUSTEXIST,
        );
        let _ = dialog.SetTitle(w!("Select Files for QR Drop"));
        if dialog.Show(owner).is_err() {
            return Vec::new();
        }
        let Ok(results) = dialog.GetResults() else {
            return Vec::new();
        };
        let count = results.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(item) = results.GetItemAt(i) {
                if let Ok(raw) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    let path_str = raw.to_string().ok();
                    CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
                    if let Some(s) = path_str {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            out.push(PathBuf::from(trimmed));
                        }
                    }
                }
            }
        }
        out
    }
}

fn spawn_qr_files_picker(
    owner: HWND,
    slot: &mut Option<mpsc::Receiver<Vec<PathBuf>>>,
) {
    if slot.is_some() {
        return;
    }
    let owner_raw = owner.0 as isize;
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
    if std::thread::Builder::new()
        .name("qr-files-picker".into())
        .spawn(move || {
            let owner_hwnd = HWND(owner_raw as *mut std::ffi::c_void);
            let _ = tx.send(pick_qr_files_dialog(owner_hwnd));
        })
        .is_ok()
    {
        *slot = Some(rx);
    }
}

fn pick_qr_output_dir_dialog(owner: HWND) -> Option<PathBuf> {
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .ok()?;
    let _com = ComGuard;

    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let _ = dialog.SetTitle(w!("Choose QR Drop Save Folder"));
        dialog.Show(owner).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
        let path_str = path_str?;
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }
}

fn spawn_qr_output_dir_picker(
    owner: HWND,
    slot: &mut Option<mpsc::Receiver<Option<Result<PathBuf, String>>>>,
) {
    if slot.is_some() {
        return;
    }
    let owner_raw = owner.0 as isize;
    let (tx, rx) = mpsc::channel::<Option<Result<PathBuf, String>>>();
    if std::thread::Builder::new()
        .name("qr-dir-picker".into())
        .spawn(move || {
            let owner_hwnd = HWND(owner_raw as *mut std::ffi::c_void);
            let validated =
                pick_qr_output_dir_dialog(owner_hwnd).map(|dir| validate_local_output_dir(&dir));
            let _ = tx.send(validated);
        })
        .is_ok()
    {
        *slot = Some(rx);
    }
}

fn poll_qr_output_dir_picker_rx(
    slot: &mut Option<mpsc::Receiver<Option<Result<PathBuf, String>>>>,
) -> Option<Option<Result<PathBuf, String>>> {
    match slot.as_ref()?.try_recv() {
        Ok(picked) => {
            *slot = None;
            Some(picked)
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            *slot = None;
            Some(None)
        }
        Err(mpsc::TryRecvError::Empty) => None,
    }
}

fn spawn_qr_open_dir(dir: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("qr-open-dir".into())
        .spawn(move || {
            if dir.is_dir() {
                let _ = Command::new("explorer.exe").arg(&dir).spawn();
            }
        });
}

fn spawn_qr_reveal_file(path: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("qr-reveal-file".into())
        .spawn(move || {
            if path.exists() {
                let mut cmd = Command::new("explorer.exe");
                cmd.raw_arg(format!("/select,\"{}\"", path.display()));
                let _ = cmd.spawn();
            } else if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
                let _ = Command::new("explorer.exe").arg(parent).spawn();
            }
        });
}

fn pick_icon_file_dialog(owner: HWND) -> Option<PathBuf> {
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .ok()?;
    let _com = ComGuard;

    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST);
        let filters = [COMDLG_FILTERSPEC {
            pszName: w!("Icon & Image Files (*.ico;*.png;*.jpg;*.jpeg;*.bmp)"),
            pszSpec: w!("*.ico;*.png;*.jpg;*.jpeg;*.bmp"),
        }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetTitle(w!("Choose Custom Stack Icon"));
        dialog.Show(owner).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
        let path_str = path_str?;
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }
}

fn set_stack_icon_by_id(
    cfg: &mut AppConfig,
    stack_id: &str,
    icon: StackIcon,
) -> Option<(StackIcon, StackColor)> {
    let stack = cfg.dock_stacks.iter_mut().find(|s| s.id == stack_id)?;
    stack.custom_icon_path = None;
    stack.icon = icon;
    Some((stack.icon, stack.color))
}

fn set_stack_color_by_id(
    cfg: &mut AppConfig,
    stack_id: &str,
    color: StackColor,
) -> Option<(StackIcon, StackColor)> {
    let stack = cfg.dock_stacks.iter_mut().find(|s| s.id == stack_id)?;
    stack.color = color;
    Some((stack.icon, stack.color))
}

fn make_unique_stack_config(
    existing: &[DockStackConfig],
    folder: &Path,
) -> Option<DockStackConfig> {
    let path_str = folder.to_string_lossy().trim().to_string();
    if path_str.is_empty() {
        return None;
    }
    let norm = path_str.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    if existing.iter().any(|s| {
        s.path
            .trim()
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(&norm)
    }) {
        return None;
    }
    let name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path_str.trim_end_matches(['\\', '/']).to_string());
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let base_id = format!(
        "stack:{}",
        if slug.is_empty() { "folder" } else { &slug }
    );
    let mut id = base_id.clone();
    let mut suffix = 2usize;
    while existing.iter().any(|s| s.id == id) {
        id = format!("{base_id}_{suffix}");
        suffix += 1;
    }
    Some(DockStackConfig {
        id,
        name,
        path: path_str,
        icon: StackIcon::Auto,
        color: StackColor::Auto,
        custom_icon_path: None,
    })
}

fn cursor_inside_hwnd(hwnd: HWND) -> bool {
    unsafe {
        let mut pt = POINT::default();
        let mut rc = RECT::default();
        GetCursorPos(&mut pt).is_ok()
            && GetWindowRect(hwnd, &mut rc).is_ok()
            && pt.x >= rc.left
            && pt.x <= rc.right
            && pt.y >= rc.top
            && pt.y <= rc.bottom
    }
}

fn sync_all_popup_backdrops(cfg: &AppConfig, popup_hwnds: &[HWND]) {
    let mode = backdrop_mode_for(cfg);
    for &hwnd in popup_hwnds {
        apply_dwm_backdrop(hwnd, mode);
    }
}

/// Applies or clears `WDA_EXCLUDEFROMCAPTURE` on the Dock, Dynamic Island, and all popups.
/// Returns `true` when capture exclusion is safe for live DXGI Desktop Duplication (or disabled).
fn sync_all_capture_affinities(
    cfg: &AppConfig,
    dock_hwnd: HWND,
    island_hwnd: HWND,
    expose_hwnd: HWND,
    popup_hwnds: &[HWND],
    extra_hwnd: Option<HWND>,
) -> bool {
    let exclude = cfg.is_liquid_glass() && cfg.glass_live_refraction;
    let mut all_ok = set_window_capture_excluded(dock_hwnd, exclude);
    all_ok &= set_window_capture_excluded(island_hwnd, exclude);
    all_ok &= set_window_capture_excluded(expose_hwnd, exclude);
    for &hwnd in popup_hwnds {
        all_ok &= set_window_capture_excluded(hwnd, exclude);
    }
    if let Some(hwnd) = extra_hwnd {
        all_ok &= set_window_capture_excluded(hwnd, exclude);
    }
    if exclude && !all_ok {
        // Older Windows builds that reject WDA_EXCLUDEFROMCAPTURE must not loop-capture themselves
        let _ = set_window_capture_excluded(dock_hwnd, false);
        let _ = set_window_capture_excluded(island_hwnd, false);
        let _ = set_window_capture_excluded(expose_hwnd, false);
        for &hwnd in popup_hwnds {
            let _ = set_window_capture_excluded(hwnd, false);
        }
        if let Some(hwnd) = extra_hwnd {
            let _ = set_window_capture_excluded(hwnd, false);
        }
        return false;
    }
    true
}

fn should_close_clock_on_deactivate(elapsed_since_open: Duration, clock_is_foreground: bool) -> bool {
    elapsed_since_open >= Duration::from_millis(260) && !clock_is_foreground
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipDeactivateAction {
    KeepOpen,
    DeferPending,
    CloseNow,
}

fn classify_clip_deactivate(
    elapsed_since_open: Duration,
    clip_is_foreground: bool,
) -> ClipDeactivateAction {
    if elapsed_since_open < Duration::from_millis(260) {
        ClipDeactivateAction::DeferPending
    } else if clip_is_foreground {
        ClipDeactivateAction::KeepOpen
    } else {
        ClipDeactivateAction::CloseNow
    }
}

fn should_close_pending_clip_deactivate(
    elapsed_since_open: Duration,
    clip_is_foreground: bool,
) -> bool {
    elapsed_since_open >= Duration::from_millis(260) && !clip_is_foreground
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppMenuDeactivateAction {
    DeferPending,
    KeepOpen,
    CloseNow,
}

fn classify_app_menu_deactivate(
    elapsed_since_open: Duration,
    app_menu_is_foreground: bool,
) -> AppMenuDeactivateAction {
    if elapsed_since_open < Duration::from_millis(260) {
        AppMenuDeactivateAction::DeferPending
    } else if app_menu_is_foreground {
        AppMenuDeactivateAction::KeepOpen
    } else {
        AppMenuDeactivateAction::CloseNow
    }
}

fn should_close_pending_app_menu_deactivate(
    elapsed_since_open: Duration,
    app_menu_is_foreground: bool,
) -> bool {
    elapsed_since_open >= Duration::from_millis(260) && !app_menu_is_foreground
}

fn hidden_overlay_parking_pos(
    virtual_left: i32,
    virtual_top: i32,
    win_w: i32,
    win_h: i32,
) -> (i32, i32) {
    let pad_x = win_w.max(4096).saturating_add(1024);
    let pad_y = win_h.max(4096).saturating_add(1024);
    (
        virtual_left.saturating_sub(pad_x),
        virtual_top.saturating_sub(pad_y),
    )
}

fn current_hidden_overlay_pos(win_w: i32, win_h: i32) -> (i32, i32) {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        hidden_overlay_parking_pos(vx, vy, win_w, win_h)
    }
}

fn hide_overlay(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        let mut r = RECT::default();
        let (w, h) = if GetWindowRect(hwnd, &mut r).is_ok() {
            ((r.right - r.left).max(0), (r.bottom - r.top).max(0))
        } else {
            (0, 0)
        };
        let (park_x, park_y) = current_hidden_overlay_pos(w, h);
        // Windows 11 24H2 DWM / WinUI 3 (`DesktopChildSiteBridge`) quirk:
        // a hidden `WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP` popup that has had
        // `SetWindowDisplayAffinity` applied still swallows WinUI 3 pointer input over
        // its last on-screen rect (e.g. File Explorer's header bar). Parking hidden
        // overlays outside the entire virtual desktop guarantees zero ghost hit-blocking.
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            park_x,
            park_y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn set_island_window_visible(island_hwnd: HWND, visible: bool, island_x: i32, island_y: i32) {
    if visible {
        unsafe {
            let _ = SetWindowPos(
                island_hwnd,
                HWND_TOPMOST,
                island_x,
                island_y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(island_hwnd, SW_SHOWNOACTIVATE);
        }
    } else {
        hide_overlay(island_hwnd);
    }
}

/// Lazily allocates a popup's DirectComposition swapchain on first open and releases it
/// after `IDLE_REAP_SECS` of being closed so idle steady-state RAM stays minimal.
struct LazyPopup<T> {
    view: Option<T>,
    closed_at: Option<Instant>,
}

impl<T> Default for LazyPopup<T> {
    fn default() -> Self {
        Self {
            view: None,
            closed_at: None,
        }
    }
}

impl<T> LazyPopup<T> {
    fn is_visible(&self, check: impl FnOnce(&T) -> bool) -> bool {
        self.view.as_ref().map(check).unwrap_or(false)
    }

    fn as_mut(&mut self) -> Option<&mut T> {
        self.view.as_mut()
    }

    fn get_or_init(&mut self, init: impl FnOnce() -> windows::core::Result<T>) -> Option<&mut T> {
        self.closed_at = None;
        if self.view.is_none() {
            if let Ok(v) = init() {
                self.view = Some(v);
            }
        }
        self.view.as_mut()
    }

    fn close(&mut self, hwnd: HWND, hide_flag: impl FnOnce(&mut T)) {
        if let Some(v) = self.view.as_mut() {
            hide_flag(v);
            self.closed_at = Some(Instant::now());
        }
        hide_overlay(hwnd);
    }

    fn mark_closed(&mut self) {
        if self.view.is_some() {
            self.closed_at = Some(Instant::now());
        }
    }

    fn reap_if_idle(&mut self, max_idle: Duration) -> bool {
        if let Some(at) = self.closed_at {
            if at.elapsed() >= max_idle && self.view.is_some() {
                self.view = None;
                self.closed_at = None;
                return true;
            }
        }
        false
    }
}

fn close_audio_popup(audio_pop: &mut LazyPopup<AudioPopupView>, audio_hwnd: HWND) {
    audio_pop.close(audio_hwnd, |v| {
        v.reset_page();
        v.cancel_drag();
        v.visible = false;
        v.surface.release_refract_snap();
    });
    if unsafe { GetCapture() } == audio_hwnd {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

fn close_stats_popup(stats_pop: &mut LazyPopup<StatsPopupView>, stats_hwnd: HWND) {
    stats_pop.close(stats_hwnd, |v| {
        v.visible = false;
        v.clear_input();
        v.surface.release_refract_snap();
    });
}

fn close_tray_popup(tray_pop: &mut LazyPopup<TrayPopupView>, tray_hwnd: HWND) {
    tray_pop.close(tray_hwnd, |v| {
        v.reset_context_menu();
        v.set_mouse(None);
        v.visible = false;
        v.surface.release_refract_snap();
    });
}

fn try_begin_storage_clean(
    current_tab: StatsTab,
    storage_snap: &mut StorageSnapshot,
) -> Option<Vec<CacheCategory>> {
    if current_tab != StatsTab::Storage || storage_snap.scanning || storage_snap.cleaning {
        return None;
    }
    let selected = storage_snap.selected_categories();
    let selected_bytes = storage_snap
        .categories
        .iter()
        .filter(|info| info.selected)
        .fold(0_u64, |acc, info| acc.saturating_add(info.bytes));
    if selected.is_empty() || selected_bytes == 0 {
        return None;
    }
    storage_snap.cleaning = true;
    Some(selected)
}

struct PreviewPopupHost {
    surface: CompositionSurface,
    view: WindowPreviewPopup,
    visible: bool,
    width: f32,
    height: f32,
    dpi_scale: f32,
}

impl PreviewPopupHost {
    fn new(gfx: &GfxContext, hwnd: HWND, dpi_scale: f32) -> windows::core::Result<Self> {
        let w_px = (240.0 * dpi_scale).round().max(2.0) as u32;
        let h_px = (172.0 * dpi_scale).round().max(2.0) as u32;
        let surface = CompositionSurface::new(gfx, hwnd, w_px, h_px, dpi_scale)?;
        Ok(Self {
            surface,
            view: WindowPreviewPopup::new(),
            visible: false,
            width: 240.0,
            height: 172.0,
            dpi_scale,
        })
    }

    fn ensure_size(&mut self, w_dip: i32, h_dip: i32, dpi_scale: f32) -> (i32, i32) {
        let w_dip = w_dip.max(2);
        let h_dip = h_dip.max(2);
        let w_px = (w_dip as f32 * dpi_scale).floor().max(2.0) as u32;
        let h_px = (h_dip as f32 * dpi_scale).floor().max(2.0) as u32;
        let _ = self.surface.resize(w_px, h_px, dpi_scale);
        self.width = w_dip as f32;
        self.height = h_dip as f32;
        self.dpi_scale = dpi_scale;
        (w_px as i32, h_px as i32)
    }

    fn render_now(&mut self, gfx: &GfxContext, cfg: &AppConfig, dt: f32) {
        self.view
            .render(gfx, &mut self.surface, cfg, self.width, self.height, dt);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreviewWindowSnapshot {
    hwnd: isize,
    title: String,
    is_active: bool,
    is_minimized: bool,
    is_topmost: bool,
}

fn preview_windows_snapshot(windows: &[PreviewWindowInfo]) -> Vec<PreviewWindowSnapshot> {
    windows
        .iter()
        .map(|w| PreviewWindowSnapshot {
            hwnd: w.hwnd.0 as isize,
            title: w.title.clone(),
            is_active: w.is_active,
            is_minimized: w.is_minimized,
            is_topmost: w.is_topmost,
        })
        .collect()
}

fn is_window_topmost(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    unsafe { (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0 }
}

fn is_access_denied_error(err: &windows_core::Error) -> bool {
    err.code() == ERROR_ACCESS_DENIED.to_hresult()
}

fn snap_window_half(hwnd: HWND, left: bool) -> Result<(), SnapError> {
    let zone = if left {
        SnapZone::LeftHalf
    } else {
        SnapZone::RightHalf
    };
    let res = snap_window(hwnd, zone, &[]);
    if res.is_ok() {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
    res
}

fn is_valid_preview_target(
    raw_hwnd: isize,
    shown_app_id: Option<&str>,
    dock_items: &[DockAppItem],
    window_exists: impl FnOnce(HWND) -> bool,
) -> Option<HWND> {
    if raw_hwnd == 0 {
        return None;
    }
    let app_id = shown_app_id?;
    let target = HWND(raw_hwnd as *mut std::ffi::c_void);
    let belongs_to_app = dock_items.iter().any(|it| {
        it.id == app_id
            && (it.hwnds.contains(&target) || it.window_titles.iter().any(|(h, _)| *h == target))
    });
    if !belongs_to_app || !window_exists(target) {
        return None;
    }
    Some(target)
}

fn should_trigger_launch_anim(item: &DockAppItem) -> bool {
    !item.is_running || item.hwnds.is_empty()
}

fn poll_folder_picker_rx(
    rx_slot: &mut Option<mpsc::Receiver<Option<PathBuf>>>,
) -> Option<Option<PathBuf>> {
    let state = rx_slot.as_ref()?.try_recv();
    match state {
        Ok(picked) => {
            *rx_slot = None;
            Some(picked)
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            *rx_slot = None;
            Some(None)
        }
        Err(mpsc::TryRecvError::Empty) => None,
    }
}

enum IconPickerOutcome {
    Cancelled,
    Decoded { path: PathBuf, icon: RawIcon },
    Invalid,
}

struct PendingIconPicker {
    stack_id: String,
    disabled_settings: bool,
    rx: mpsc::Receiver<IconPickerOutcome>,
}

fn poll_icon_picker_rx(
    slot: &mut Option<PendingIconPicker>,
) -> Option<(String, bool, IconPickerOutcome)> {
    let state = slot.as_ref()?.rx.try_recv();
    match state {
        Ok(outcome) => {
            let pending = slot.take()?;
            Some((pending.stack_id, pending.disabled_settings, outcome))
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            let pending = slot.take()?;
            Some((
                pending.stack_id,
                pending.disabled_settings,
                IconPickerOutcome::Cancelled,
            ))
        }
        Err(mpsc::TryRecvError::Empty) => None,
    }
}

fn spawn_stack_icon_picker(
    stack_id: String,
    owner: HWND,
    disable_settings_hwnd: Option<HWND>,
    slot: &mut Option<PendingIconPicker>,
) {
    if let Some(shwnd) = disable_settings_hwnd {
        release_settings_capture(shwnd);
        unsafe {
            let _ = EnableWindow(shwnd, false);
        }
    }
    let owner_raw = owner.0 as isize;
    let (tx, rx) = mpsc::channel::<IconPickerOutcome>();
    if std::thread::Builder::new()
        .name("stack-icon-picker".into())
        .spawn(move || {
            let owner_hwnd = HWND(owner_raw as *mut std::ffi::c_void);
            let outcome = match pick_icon_file_dialog(owner_hwnd) {
                Some(path) => match decode_custom_stack_icon(&path) {
                    Some(icon) => IconPickerOutcome::Decoded { path, icon },
                    None => IconPickerOutcome::Invalid,
                },
                None => IconPickerOutcome::Cancelled,
            };
            let _ = tx.send(outcome);
        })
        .is_ok()
    {
        *slot = Some(PendingIconPicker {
            stack_id,
            disabled_settings: disable_settings_hwnd.is_some(),
            rx,
        });
    } else if let Some(shwnd) = disable_settings_hwnd {
        unsafe {
            let _ = EnableWindow(shwnd, true);
        }
    }
}

fn spawn_stack_custom_icons_loader(
    stacks: &[DockStackConfig],
) -> Option<mpsc::Receiver<(String, Option<RawIcon>)>> {
    let mut seen = HashSet::new();
    let paths: Vec<String> = stacks
        .iter()
        .take(MAX_DOCK_STACKS)
        .filter_map(|s| s.custom_icon_path.as_deref())
        .map(str::trim)
        .filter(|p| !p.is_empty() && seen.insert((*p).to_string()))
        .map(str::to_string)
        .collect();
    if paths.is_empty() {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("stack-custom-icons".into())
        .spawn(move || {
            for path_str in paths {
                let decoded = decode_custom_stack_icon(Path::new(&path_str));
                if tx.send((path_str, decoded)).is_err() {
                    break;
                }
            }
        })
        .ok()
        .map(|_| rx)
}

#[derive(Default)]
struct PreviewHoverState {
    pending_app_id: Option<String>,
    pending_since: Option<Instant>,
    shown_app_id: Option<String>,
    shown_windows_sig: Vec<PreviewWindowSnapshot>,
    last_anchor_center: Option<(i32, i32)>,
    cursor_in_preview: bool,
    leave_since: Option<Instant>,
}

fn build_preview_windows(item: &DockAppItem) -> Vec<PreviewWindowInfo> {
    let fg_hwnd = unsafe { GetForegroundWindow() };
    if !item.window_titles.is_empty() {
        item.window_titles
            .iter()
            .filter(|(hwnd, _)| !hwnd.0.is_null() && unsafe { IsWindow(*hwnd).as_bool() })
            .map(|(hwnd, title)| PreviewWindowInfo {
                hwnd: *hwnd,
                title: title.clone(),
                is_active: *hwnd == fg_hwnd,
                is_minimized: unsafe { IsIconic(*hwnd).as_bool() },
                is_topmost: is_window_topmost(*hwnd),
            })
            .collect()
    } else {
        item.hwnds
            .iter()
            .filter(|hwnd| !hwnd.0.is_null() && unsafe { IsWindow(**hwnd).as_bool() })
            .map(|hwnd| PreviewWindowInfo {
                hwnd: *hwnd,
                title: item.name.clone(),
                is_active: *hwnd == fg_hwnd,
                is_minimized: unsafe { IsIconic(*hwnd).as_bool() },
                is_topmost: is_window_topmost(*hwnd),
            })
            .collect()
    }
}

fn close_preview_popup(
    preview_pop: &mut LazyPopup<PreviewPopupHost>,
    preview_hwnd: HWND,
    state: &mut PreviewHoverState,
) {
    preview_pop.close(preview_hwnd, |h| {
        h.view.clear();
        h.visible = false;
        h.surface.release_refract_snap();
    });
    state.shown_app_id = None;
    state.shown_windows_sig.clear();
    state.last_anchor_center = None;
    state.cursor_in_preview = false;
    state.leave_since = None;
    state.pending_app_id = None;
    state.pending_since = None;
}

#[allow(clippy::too_many_arguments)]
fn show_or_update_preview_popup(
    preview_pop: &mut LazyPopup<PreviewPopupHost>,
    preview_hwnd: HWND,
    state: &mut PreviewHoverState,
    item: &DockAppItem,
    anchor_center: (i32, i32),
    mon_work: RECT,
    mon_bounds: RECT,
    dpi_scale: f32,
    gfx: &GfxContext,
    cfg: &AppConfig,
    popup_hwnds: &[HWND],
) {
    let windows = build_preview_windows(item);
    if windows.is_empty() {
        close_preview_popup(preview_pop, preview_hwnd, state);
        return;
    }
    let windows_sig = preview_windows_snapshot(&windows);
    let was_none = preview_pop.view.is_none();
    let Some(host) = preview_pop.get_or_init(|| PreviewPopupHost::new(gfx, preview_hwnd, dpi_scale))
    else {
        return;
    };
    if was_none {
        sync_all_popup_backdrops(cfg, popup_hwnds);
    }
    host.view.set_target(
        item.id.clone(),
        item.name.clone(),
        item.icon.clone(),
        windows,
        cfg.dock_position.is_vertical(),
    );
    let (w_dip, h_dip) = host.view.desired_size();
    if w_dip <= 0 || h_dip <= 0 {
        close_preview_popup(preview_pop, preview_hwnd, state);
        return;
    }
    let (avail_w, avail_h) = popup_available_space_px(
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        12.0,
        dpi_scale,
    );
    let scale = fitted_popup_scale(
        w_dip.max(1) as u32,
        h_dip.max(1) as u32,
        dpi_scale,
        avail_w,
        avail_h,
    );
    HIT_STATE.with(|h| h.borrow_mut().preview_scale = scale);
    let (w_px, h_px) = host.ensure_size(w_dip, h_dip, scale);
    let (px, py) = anchor_popup_to_dock(
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        12.0,
        anchor_center,
        w_px,
        h_px,
        dpi_scale,
    );
    host.visible = true;
    show_overlay_noactivate(preview_hwnd, px, py, w_px, h_px, cfg);
    host.view.sync_thumbnails(preview_hwnd, scale);
    host.render_now(gfx, cfg, 0.0);
    state.shown_app_id = Some(item.id.clone());
    state.shown_windows_sig = windows_sig;
    state.last_anchor_center = Some(anchor_center);
    state.leave_since = None;
    state.pending_app_id = None;
    state.pending_since = None;
}

struct ExposePopupHost {
    surface: CompositionSurface,
    view: ExposePopup,
    visible: bool,
    width: f32,
    height: f32,
    dpi_scale: f32,
}

impl ExposePopupHost {
    fn new(gfx: &GfxContext, hwnd: HWND, dpi_scale: f32) -> windows::core::Result<Self> {
        let w_px = (712.0 * dpi_scale).round().max(2.0) as u32;
        let h_px = (286.0 * dpi_scale).round().max(2.0) as u32;
        let surface = CompositionSurface::new(gfx, hwnd, w_px, h_px, dpi_scale)?;
        Ok(Self {
            surface,
            view: ExposePopup::new(),
            visible: false,
            width: 712.0,
            height: 286.0,
            dpi_scale,
        })
    }

    fn ensure_size(&mut self, w_dip: i32, h_dip: i32, dpi_scale: f32) -> (i32, i32) {
        let w_dip = w_dip.max(2);
        let h_dip = h_dip.max(2);
        let w_px = (w_dip as f32 * dpi_scale).floor().max(2.0) as u32;
        let h_px = (h_dip as f32 * dpi_scale).floor().max(2.0) as u32;
        let _ = self.surface.resize(w_px, h_px, dpi_scale);
        self.width = w_dip as f32;
        self.height = h_dip as f32;
        self.dpi_scale = dpi_scale;
        (w_px as i32, h_px as i32)
    }

    fn render_now(&mut self, gfx: &GfxContext, cfg: &AppConfig, dt: f32) {
        self.view
            .render(gfx, &mut self.surface, cfg, self.width, self.height, dt);
    }
}

#[derive(Default)]
struct ExposeState {
    shown_app_id: Option<String>,
    shown_windows_sig: Vec<PreviewWindowSnapshot>,
    last_anchor_center: Option<(i32, i32)>,
    last_closed_app_id: Option<String>,
    last_closed_at: Option<Instant>,
}

const EXPOSE_REOPEN_SUPPRESS_MS: u64 = 220;

fn should_suppress_expose_reopen(
    item_id: &str,
    last_closed_app_id: Option<&str>,
    last_closed_at: Option<Instant>,
    now: Instant,
) -> bool {
    last_closed_app_id == Some(item_id)
        && last_closed_at.is_some_and(|at| {
            now.saturating_duration_since(at) <= Duration::from_millis(EXPOSE_REOPEN_SUPPRESS_MS)
        })
}

fn close_expose_popup(
    expose_pop: &mut LazyPopup<ExposePopupHost>,
    expose_hwnd: HWND,
    state: &mut ExposeState,
    record_deactivate: bool,
) {
    let prev_app = state.shown_app_id.take();
    expose_pop.close(expose_hwnd, |h| {
        h.view.clear();
        h.visible = false;
        h.surface.release_refract_snap();
    });
    state.shown_windows_sig.clear();
    state.last_anchor_center = None;
    if record_deactivate {
        if let Some(app_id) = prev_app {
            state.last_closed_app_id = Some(app_id);
            state.last_closed_at = Some(Instant::now());
        }
    } else {
        state.last_closed_app_id = None;
        state.last_closed_at = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn show_or_update_expose_popup(
    expose_pop: &mut LazyPopup<ExposePopupHost>,
    expose_hwnd: HWND,
    state: &mut ExposeState,
    item: &DockAppItem,
    windows: Vec<PreviewWindowInfo>,
    anchor_center: (i32, i32),
    mon_work: RECT,
    mon_bounds: RECT,
    dpi_scale: f32,
    gfx: &GfxContext,
    cfg: &AppConfig,
    activate: bool,
) {
    if windows.len() < 2 {
        close_expose_popup(expose_pop, expose_hwnd, state, false);
        return;
    }
    let windows_sig = preview_windows_snapshot(&windows);
    let Some(host) = expose_pop.get_or_init(|| ExposePopupHost::new(gfx, expose_hwnd, dpi_scale))
    else {
        return;
    };
    host.view
        .set_target(item.id.clone(), item.name.clone(), item.icon.clone(), windows);
    let (w_dip, h_dip) = host.view.desired_size();
    if w_dip <= 0 || h_dip <= 0 {
        close_expose_popup(expose_pop, expose_hwnd, state, false);
        return;
    }
    let (avail_w, avail_h) = popup_available_space_px(
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        14.0,
        dpi_scale,
    );
    let scale = fitted_popup_scale(
        w_dip.max(1) as u32,
        h_dip.max(1) as u32,
        dpi_scale,
        avail_w,
        avail_h,
    );
    HIT_STATE.with(|h| h.borrow_mut().expose_scale = scale);
    let (w_px, h_px) = host.ensure_size(w_dip, h_dip, scale);
    let (ex, ey) = anchor_popup_to_dock(
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        14.0,
        anchor_center,
        w_px,
        h_px,
        dpi_scale,
    );
    host.visible = true;
    // CRITICAL: Never apply HWND-wide DWM backdrop to expose_hwnd so empty canvas stays transparent.
    show_transparent_overlay(expose_hwnd, ex, ey, w_px, h_px, cfg, activate);
    host.view.sync_thumbnails(expose_hwnd, scale);
    host.render_now(gfx, cfg, 0.0);
    state.shown_app_id = Some(item.id.clone());
    state.shown_windows_sig = windows_sig;
    state.last_anchor_center = Some(anchor_center);
    state.last_closed_app_id = None;
    state.last_closed_at = None;
}

struct StackPopupHost {
    surface: CompositionSurface,
    view: StackPopup,
    visible: bool,
    width: f32,
    height: f32,
    scale: f32,
    anchor_stack_idx: usize,
    last_anchor_center: (i32, i32),
}

impl StackPopupHost {
    fn new(gfx: &GfxContext, hwnd: HWND, scale: f32) -> windows::core::Result<Self> {
        let w_px = (STACK_WIDTH as f32 * scale).round().max(2.0) as u32;
        let h_px = (140.0 * scale).round().max(2.0) as u32;
        let surface = CompositionSurface::new(gfx, hwnd, w_px, h_px, scale)?;
        Ok(Self {
            surface,
            view: StackPopup::new(),
            visible: false,
            width: STACK_WIDTH as f32,
            height: 140.0,
            scale,
            anchor_stack_idx: 0,
            last_anchor_center: (0, 0),
        })
    }

    fn ensure_size(&mut self, w_dip: i32, h_dip: i32, scale: f32) -> (i32, i32) {
        let w_dip = w_dip.max(2);
        let h_dip = h_dip.max(2);
        let w_px = (w_dip as f32 * scale).floor().max(2.0) as u32;
        let h_px = (h_dip as f32 * scale).floor().max(2.0) as u32;
        let _ = self.surface.resize(w_px, h_px, scale);
        self.width = w_dip as f32;
        self.height = h_dip as f32;
        self.scale = scale;
        (w_px as i32, h_px as i32)
    }

    fn render_now(&mut self, gfx: &GfxContext, cfg: &AppConfig, dt: f32) {
        self.view
            .render(gfx, &mut self.surface, cfg, self.width, self.height, dt);
    }
}

#[allow(clippy::too_many_arguments)]
fn position_stack_popup(
    stack_hwnd: HWND,
    host: &mut StackPopupHost,
    mon_work: RECT,
    mon_bounds: RECT,
    dock_origin: (i32, i32),
    dock_view: &DockView,
    dpi_scale: f32,
    cfg: &AppConfig,
    activate: bool,
) {
    let (w_dip, h_dip) = host.view.desired_size();
    let (avail_w, avail_h) = popup_available_space_px(
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        12.0,
        dpi_scale,
    );
    let scale = fitted_popup_scale(
        w_dip.max(1) as u32,
        h_dip.max(1) as u32,
        dpi_scale,
        avail_w,
        avail_h,
    );
    HIT_STATE.with(|h| h.borrow_mut().stack_scale = scale);
    let (w_px, h_px) = host.ensure_size(w_dip, h_dip, scale);

    let anchor = dock_view
        .stack_anchor_rect(host.anchor_stack_idx)
        .map(|r| {
            (
                dock_origin.0 + (((r.left + r.right) * 0.5) * dpi_scale).round() as i32,
                dock_origin.1 + (((r.top + r.bottom) * 0.5) * dpi_scale).round() as i32,
            )
        })
        .unwrap_or(host.last_anchor_center);
    host.last_anchor_center = anchor;

    let (sx, sy) = anchor_popup_to_dock(
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        12.0,
        anchor,
        w_px,
        h_px,
        dpi_scale,
    );
    if activate {
        show_overlay(stack_hwnd, sx, sy, w_px, h_px, cfg);
    } else {
        let exclude = cfg.is_liquid_glass() && cfg.glass_live_refraction;
        let _ = set_window_capture_excluded(stack_hwnd, exclude);
        unsafe {
            let _ = SetWindowPos(
                stack_hwnd,
                HWND_TOPMOST,
                sx,
                sy,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            apply_dwm_backdrop(stack_hwnd, backdrop_mode_for(cfg));
        }
    }
}

fn close_stack_popup(stack_pop: &mut LazyPopup<StackPopupHost>, stack_hwnd: HWND) {
    stack_pop.close(stack_hwnd, |h| {
        h.view.on_mouse_leave();
        h.visible = false;
        h.surface.release_refract_snap();
    });
}

fn dock_items_signature(items: &[DockAppItem]) -> Vec<(String, bool, bool, usize, bool)> {
    items
        .iter()
        .map(|it| {
            (
                it.id.clone(),
                it.is_running,
                it.is_active,
                it.hwnds.len(),
                it.icon.is_some(),
            )
        })
        .collect()
}

/// Restricts a DirectComposition host window's kernel hit-test region without clipping
/// DirectComposition visuals or soft shadows, so transparent margins around the Dock and
/// Dynamic Island pass mouse clicks natively through to every other process (including
/// elevated windows such as Task Manager).
fn apply_window_hit_rgn(
    hwnd: HWND,
    base: (i32, i32, i32, i32, i32),
    extra: Option<(i32, i32, i32, i32, i32)>,
) {
    unsafe {
        let (x1, y1, x2, y2, corner_diam) = base;
        let hrgn = if x2 <= x1 || y2 <= y1 {
            CreateRectRgn(0, 0, 0, 0)
        } else if corner_diam > 0 {
            CreateRoundRectRgn(x1, y1, x2 + 1, y2 + 1, corner_diam, corner_diam)
        } else {
            CreateRectRgn(x1, y1, x2, y2)
        };
        if hrgn.is_invalid() {
            return;
        }
        if let Some((ex1, ey1, ex2, ey2, ediam)) = extra {
            if ex2 > ex1 && ey2 > ey1 {
                let extra_rgn = if ediam > 0 {
                    CreateRoundRectRgn(ex1, ey1, ex2 + 1, ey2 + 1, ediam, ediam)
                } else {
                    CreateRectRgn(ex1, ey1, ex2, ey2)
                };
                if !extra_rgn.is_invalid() {
                    let _ = CombineRgn(hrgn, hrgn, extra_rgn, RGN_OR);
                    let _ = DeleteObject(extra_rgn);
                }
            }
        }
        if SetWindowRgn(hwnd, hrgn, false) == 0 {
            let _ = DeleteObject(hrgn);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_app_menu_popup_layout(
    logical_w: f32,
    logical_h: f32,
    mon_work: RECT,
    mon_bounds: RECT,
    dock_pos: DockPosition,
    dock_height: f32,
    dock_bottom_gap: f32,
    anchor_screen_px: (i32, i32),
    dpi_scale: f32,
) -> (f32, i32, i32, i32, i32) {
    let (avail_w, avail_h) = popup_available_space_px(
        mon_work,
        mon_bounds,
        dock_pos,
        dock_height,
        dock_bottom_gap,
        12.0,
        dpi_scale,
    );
    let scale = fitted_popup_scale(
        logical_w.ceil().max(1.0) as u32,
        logical_h.ceil().max(1.0) as u32,
        dpi_scale,
        avail_w,
        avail_h,
    );
    let w_px = (logical_w * scale).floor().max(2.0) as i32;
    let h_px = (logical_h * scale).floor().max(2.0) as i32;
    let (mx, my) = anchor_popup_to_dock(
        mon_work,
        mon_bounds,
        dock_pos,
        dock_height,
        dock_bottom_gap,
        12.0,
        anchor_screen_px,
        w_px,
        h_px,
        dpi_scale,
    );
    (scale, mx, my, w_px, h_px)
}

#[allow(clippy::too_many_arguments)]
fn show_sized_app_menu_popup(
    app_menu_hwnd: HWND,
    amv: &mut AppMenuPopupView,
    mon_work: RECT,
    mon_bounds: RECT,
    dock_origin: (i32, i32),
    dock_view: &DockView,
    app_idx: usize,
    fallback_local: (f32, f32),
    cfg: &AppConfig,
    dpi_scale: f32,
) {
    let anchor = dock_action_anchor_screen(
        dock_origin,
        dock_view,
        DockAction::ActivateApp(app_idx),
        fallback_local,
        dpi_scale,
    );
    let (scale, mx, my, _, _) = compute_app_menu_popup_layout(
        amv.w,
        amv.card_height(),
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        anchor,
        dpi_scale,
    );
    HIT_STATE.with(|h| h.borrow_mut().app_menu_scale = scale);
    let (w_px, h_px) = amv.sync_surface_size(scale);
    show_overlay(app_menu_hwnd, mx, my, w_px, h_px, cfg);
}

fn compute_app_menu_popup_layout_at_point(
    logical_w: f32,
    logical_h: f32,
    mon_work: RECT,
    cursor_px: (i32, i32),
    dpi_scale: f32,
) -> (f32, i32, i32, i32, i32) {
    let pad = 8;
    let avail_w = (mon_work.right - mon_work.left - pad * 2).max(1);
    let avail_h = (mon_work.bottom - mon_work.top - pad * 2).max(1);
    let scale = fitted_popup_scale(
        logical_w.ceil().max(1.0) as u32,
        logical_h.ceil().max(1.0) as u32,
        dpi_scale,
        avail_w,
        avail_h,
    );
    let w_px = (logical_w * scale).floor().max(2.0) as i32;
    let h_px = (logical_h * scale).floor().max(2.0) as i32;
    let prefer_x = if cursor_px.0 + w_px <= mon_work.right - pad {
        cursor_px.0
    } else {
        cursor_px.0 - w_px
    };
    let prefer_y = if cursor_px.1 + h_px <= mon_work.bottom - pad {
        cursor_px.1
    } else {
        cursor_px.1 - h_px
    };
    let mx = safe_clamp(prefer_x, mon_work.left + pad, mon_work.right - w_px - pad);
    let my = safe_clamp(prefer_y, mon_work.top + pad, mon_work.bottom - h_px - pad);
    (scale, mx, my, w_px, h_px)
}

fn show_sized_app_menu_at_point(
    app_menu_hwnd: HWND,
    amv: &mut AppMenuPopupView,
    mon_work: RECT,
    cursor_px: (i32, i32),
    cfg: &AppConfig,
    dpi_scale: f32,
) {
    let (scale, mx, my, _, _) = compute_app_menu_popup_layout_at_point(
        amv.w,
        amv.card_height(),
        mon_work,
        cursor_px,
        dpi_scale,
    );
    HIT_STATE.with(|h| h.borrow_mut().app_menu_scale = scale);
    let (w_px, h_px) = amv.sync_surface_size(scale);
    show_overlay(app_menu_hwnd, mx, my, w_px, h_px, cfg);
}

fn resolve_app_menu_item(
    dock_items: &[DockAppItem],
    active_menu_item: Option<&DockAppItem>,
    id: &str,
) -> Option<DockAppItem> {
    dock_items
        .iter()
        .find(|it| it.id == id)
        .cloned()
        .or_else(|| active_menu_item.filter(|it| it.id == id).cloned())
}

fn apply_dock_pin_toggle_with_saver<F>(
    pinned_apps: &mut Vec<DockAppItem>,
    item: &DockAppItem,
    saver: F,
) -> std::io::Result<Option<(bool, String, String)>>
where
    F: FnOnce(&[DockAppItem]) -> std::io::Result<()>,
{
    let mut candidate = pinned_apps.clone();
    let next_pinned = !item.is_pinned;
    let changed = if item.is_pinned {
        unpin_app_in_memory(&mut candidate, &item.id)
    } else {
        pin_app_in_memory(&mut candidate, item)
    };
    if !changed {
        return Ok(None);
    }
    saver(&candidate)?;
    *pinned_apps = candidate;
    let (title, body) = if next_pinned {
        ("Pinned to Dock".to_string(), item.name.clone())
    } else {
        (
            "Unpinned".to_string(),
            format!("{} removed from Dock", item.name),
        )
    };
    Ok(Some((next_pinned, title, body)))
}

fn is_shortcut_target(raw: &str) -> bool {
    Path::new(raw.trim().trim_matches('"').trim())
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
}

fn find_matching_dock_item(
    dock_items: &[DockAppItem],
    target: &str,
) -> Option<DockAppItem> {
    let target_norm = canonical_target_key(target);
    let target_aumid = apps_folder_id(target);
    let target_is_lnk = is_shortcut_target(target);

    let mut best_score = 0u8;
    let mut best_item: Option<&DockAppItem> = None;
    let mut tie_at_best = false;

    for item in dock_items {
        let item_target_norm = canonical_target_key(&item.launch_target);
        let item_exe_norm = canonical_target_key(&item.exe_path);
        let item_aumid = apps_folder_id(&item.launch_target);
        let item_is_lnk = is_shortcut_target(&item.launch_target);

        let score = if let (Some(a), Some(b)) = (item_aumid, target_aumid) {
            if a.eq_ignore_ascii_case(b) {
                6
            } else {
                0
            }
        } else if !target_norm.is_empty() && item_target_norm == target_norm {
            5
        } else if !target_is_lnk
            && !item_is_lnk
            && target_aumid.is_none()
            && item_aumid.is_none()
            && !target_norm.is_empty()
            && !is_application_frame_host(target)
            && !item_exe_norm.is_empty()
            && !is_application_frame_host(&item.exe_path)
            && item_exe_norm == target_norm
            && (item_target_norm.is_empty() || item_target_norm == target_norm)
        {
            4
        } else {
            0
        };

        if score == 0 {
            continue;
        }
        match score.cmp(&best_score) {
            std::cmp::Ordering::Greater => {
                best_score = score;
                best_item = Some(item);
                tie_at_best = false;
            }
            std::cmp::Ordering::Equal => {
                tie_at_best = true;
            }
            std::cmp::Ordering::Less => {}
        }
    }

    if tie_at_best {
        return None;
    }
    best_item.cloned()
}

fn build_context_menu_item(
    dock_items: &[DockAppItem],
    catalog: &AppCatalog,
    target: &str,
    name: &str,
) -> DockAppItem {
    let trimmed_target = target.trim().trim_matches('"').trim();
    let target_path = Path::new(trimmed_target);
    let is_lnk = is_shortcut_target(trimmed_target);
    let resolved_lnk = if is_lnk && target_path.is_file() {
        resolve_lnk_target_path(target_path)
    } else {
        None
    };

    if let Some(mut live) = find_matching_dock_item(dock_items, trimmed_target) {
        if live.icon.is_none() {
            live.icon = catalog
                .get_icon_async(trimmed_target)
                .or_else(|| extract_icon(trimmed_target, 64));
        }
        return live;
    }

    let lower = trimmed_target.to_ascii_lowercase();
    let exe_path = if let Some(ref resolved) = resolved_lnk {
        resolved.to_ascii_lowercase()
    } else if !lower.starts_with("shell:")
        && !lower.starts_with("ms-")
        && !lower.starts_with("http://")
        && !lower.starts_with("https://")
        && target_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        lower.clone()
    } else {
        String::new()
    };

    let package_family = extract_package_family(trimmed_target).or_else(|| {
        (!exe_path.is_empty())
            .then(|| extract_package_family(&exe_path))
            .flatten()
    });
    let icon = catalog
        .get_icon_async(trimmed_target)
        .or_else(|| extract_icon(trimmed_target, 64))
        .or_else(|| {
            (!exe_path.is_empty())
                .then(|| extract_icon(&exe_path, 64))
                .flatten()
        });
    let id = format!("menu:{}", stable_start_pin_key("", trimmed_target, name));

    DockAppItem {
        id,
        name: name.to_string(),
        launch_target: trimmed_target.to_string(),
        exe_path,
        package_family,
        is_pinned: false,
        is_running: false,
        is_active: false,
        hwnds: Vec::new(),
        window_titles: Vec::new(),
        icon,
    }
}

fn cursor_screen_point_or_fallback(hwnd: HWND, local_x: f32, local_y: f32, scale: f32) -> POINT {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        return pt;
    }
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
        POINT {
            x: rc.left + (local_x * scale).round() as i32,
            y: rc.top + (local_y * scale).round() as i32,
        }
    } else {
        POINT {
            x: (local_x * scale).round() as i32,
            y: (local_y * scale).round() as i32,
        }
    }
}

fn monitor_and_dpi_for_point(pt: POINT, fallback_mon: MonitorMetrics) -> (MonitorMetrics, f32) {
    let target_mon = enumerate_monitors()
        .into_iter()
        .find(|m| {
            pt.x >= m.bounds.left
                && pt.x < m.bounds.right
                && pt.y >= m.bounds.top
                && pt.y < m.bounds.bottom
        })
        .unwrap_or(fallback_mon);
    let target_dpi = dpi_to_scale(monitor_dpi_for_rect(target_mon.bounds));
    (target_mon, target_dpi)
}

fn apply_start_pin_toggle_with_saver<F>(
    cfg: &mut AppConfig,
    catalog: &AppCatalog,
    item: &DockAppItem,
    saver: F,
) -> std::io::Result<(bool, String, String)>
where
    F: FnOnce(&AppConfig) -> std::io::Result<()>,
{
    let was_pinned = catalog.is_start_pinned(item);
    let next_pinned = !was_pinned;
    let target = canonical_item_target(item);
    let norm_target = canonical_target_key(&target);
    let stable_key = stable_start_pin_key(&item.id, &target, &item.name);

    let mut candidate = cfg.clone();
    if next_pinned {
        candidate.start_unpinned_apps.retain(|k| {
            let kl = k.trim().to_ascii_lowercase();
            kl != stable_key
        });
        let already_pinned = candidate.start_pinned_apps.iter().any(|sp| {
            let sp_t = canonical_target_key(&sp.target);
            if !norm_target.is_empty() && !sp_t.is_empty() {
                sp_t == norm_target
            } else {
                sp.id.eq_ignore_ascii_case(&item.id)
                    && sp.name.eq_ignore_ascii_case(&item.name)
            }
        });
        if !already_pinned {
            candidate.start_pinned_apps.push(StartPinnedApp {
                id: item.id.clone(),
                name: item.name.clone(),
                target,
            });
        }
    } else {
        candidate.start_pinned_apps.retain(|sp| {
            let sp_t = canonical_target_key(&sp.target);
            if !norm_target.is_empty() && !sp_t.is_empty() {
                sp_t != norm_target
            } else {
                !(sp.id.eq_ignore_ascii_case(&item.id)
                    && sp.name.eq_ignore_ascii_case(&item.name))
            }
        });
        if !candidate
            .start_unpinned_apps
            .iter()
            .any(|k| k.trim().eq_ignore_ascii_case(&stable_key))
        {
            candidate.start_unpinned_apps.push(stable_key);
        }
    }

    saver(&candidate)?;
    *cfg = candidate;
    catalog.set_start_pinned(item, next_pinned);

    let (title, body) = if next_pinned {
        (
            START_PIN_LABEL.replace("Pin to", "Pinned to"),
            item.name.clone(),
        )
    } else {
        (
            START_UNPIN_LABEL.replace("Unpin from", "Unpinned from"),
            format!("{} removed from ChalzDock Start", item.name),
        )
    };
    Ok((next_pinned, title, body))
}

#[allow(clippy::too_many_arguments)]
fn show_sized_tray_popup(
    tray_hwnd: HWND,
    tv: &mut TrayPopupView,
    mon_work: RECT,
    mon_bounds: RECT,
    dock_origin: (i32, i32),
    dock_view: &DockView,
    cfg: &AppConfig,
    dpi_scale: f32,
    tray_w_px: i32,
) {
    let card_h_px = (tv.sync_surface_height(dpi_scale) * dpi_scale).round() as i32;
    let fallback = (
        dock_view.dock_rect.right - 50.0,
        dock_view.dock_rect.bottom - 50.0,
    );
    let anchor = dock_action_anchor_screen(
        dock_origin,
        dock_view,
        DockAction::ToggleTrayPopup,
        fallback,
        dpi_scale,
    );
    let (tx, ty) = anchor_popup_to_dock(
        mon_work,
        mon_bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        12.0,
        anchor,
        tray_w_px,
        card_h_px,
        dpi_scale,
    );
    show_overlay(tray_hwnd, tx, ty, tray_w_px, card_h_px, cfg);
    unsafe {
        let _ = SetFocus(tray_hwnd);
    }
}

fn install_panic_log() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let p = std::path::PathBuf::from(local)
                .join("ChalzDock")
                .join("crash.log");
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(p, format!("PANIC: {}\n", info));
        }
    }));
}

fn startup_command_matches_exe(reg_value: &str, exe_path: &Path) -> bool {
    let command = reg_value.trim();
    let path = command
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(command);
    !path.is_empty()
        && exe_path
            .to_str()
            .is_some_and(|exe| path.to_lowercase() == exe.to_lowercase())
}

fn is_start_with_windows_enabled() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut size = 0;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            STARTUP_RUN_KEY,
            STARTUP_VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    // A Windows path, its enclosing quotes, and a terminating UTF-16 NUL.
    if result != ERROR_SUCCESS || !(2..=65_540).contains(&size) || size % 2 != 0 {
        return false;
    }

    let mut command = vec![0u16; size as usize / 2];
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            STARTUP_RUN_KEY,
            STARTUP_VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(command.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if result != ERROR_SUCCESS {
        return false;
    }
    command.truncate(size as usize / 2);
    let Ok(command) = String::from_utf16(&command) else {
        return false;
    };
    startup_command_matches_exe(command.trim_end_matches('\0'), &exe)
}

fn set_start_with_windows(enable: bool) -> bool {
    if !enable {
        let result =
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, STARTUP_RUN_KEY, STARTUP_VALUE) };
        return result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND;
    }

    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let command: Vec<u16> = std::iter::once(u16::from(b'"'))
        .chain(exe.as_os_str().encode_wide())
        .chain([u16::from(b'"'), 0])
        .collect();
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            STARTUP_RUN_KEY,
            STARTUP_VALUE,
            REG_SZ.0,
            Some(command.as_ptr().cast()),
            std::mem::size_of_val(command.as_slice()) as u32,
        ) == ERROR_SUCCESS
    }
}

fn ensure_settings_shortcut() {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return;
    };
    let shortcut =
        Path::new(&appdata).join(r"Microsoft\Windows\Start Menu\Programs\ChalzDock Settings.lnk");
    let Ok(exe) = std::env::current_exe() else {
        return;
    };

    const ICON: &str = "assets/chalzdock-settings.ico";
    let icon = exe
        .ancestors()
        .skip(1)
        .map(|dir| dir.join(ICON))
        .find(|path| path.is_file())
        .or_else(|| {
            let icon = AppConfig::config_path().parent()?.join(ICON);
            std::fs::create_dir_all(icon.parent()?).ok()?;
            std::fs::write(&icon, include_bytes!("../assets/chalzdock-settings.ico")).ok()?;
            Some(icon)
        });
    let Some(icon) = icon else {
        return;
    };

    let Some(windows_dir) = std::env::var_os("SystemRoot") else {
        return;
    };
    let powershell =
        PathBuf::from(windows_dir).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let _ = Command::new(powershell)
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-NonInteractive", "-Command"])
        .arg(
            "$ErrorActionPreference = 'Stop'; \
             $path = $env:CHALZDOCK_SETTINGS_SHORTCUT; \
             $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path)); \
             $shell = New-Object -ComObject WScript.Shell; \
             $link = $shell.CreateShortcut($path); \
             $icon = $env:CHALZDOCK_SETTINGS_ICON + ',0'; \
             if ([IO.File]::Exists($path) -and $link.TargetPath -eq $env:CHALZDOCK_SETTINGS_EXE -and \
                 $link.Arguments -ceq '--settings' -and $link.IconLocation -eq $icon) { exit }; \
             $link.TargetPath = $env:CHALZDOCK_SETTINGS_EXE; \
             $link.Arguments = '--settings'; \
             $link.IconLocation = $icon; \
             $link.Save()",
        )
        .env("CHALZDOCK_SETTINGS_SHORTCUT", shortcut)
        .env("CHALZDOCK_SETTINGS_EXE", exe)
        .env("CHALZDOCK_SETTINGS_ICON", icon)
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn();
}

fn settings_dimensions(dpi_scale: f32, work: RECT) -> (f32, i32, i32) {
    let avail_w = (work.right - work.left - 16).max(320);
    let avail_h = work.bottom - work.top - SETTINGS_TOP_CLEARANCE;
    let scale = fitted_popup_scale(SETTINGS_W, SETTINGS_H, dpi_scale, avail_w, avail_h);
    (
        scale,
        (SETTINGS_W as f32 * scale).round() as i32,
        (SETTINGS_H as f32 * scale).round() as i32,
    )
}

fn settings_work_area(hwnd: HWND, suggested: Option<&RECT>) -> RECT {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let current = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        // The HWND can still occupy the source monitor when Windows suggests its new position.
        let monitor = suggested
            .map(|rect| MonitorFromRect(rect, MONITOR_DEFAULTTONULL))
            .filter(|monitor| !monitor.is_invalid())
            .unwrap_or(current);
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            primary_monitor().work
        }
    }
}

fn fit_settings_rect(dpi_scale: f32, desired: RECT, work: RECT) -> (f32, RECT) {
    let (scale, width, height) = settings_dimensions(dpi_scale, work);
    let x = safe_clamp(desired.left, work.left, work.right - width);
    let y = safe_clamp(desired.top, work.top, work.bottom - height);
    (
        scale,
        RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        },
    )
}

fn position_settings(hwnd: HWND, rect: RECT) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn wake_existing_settings(message: u32) {
    if message == 0 {
        log_settings_wakeup_failure("Could not register the Settings wakeup message");
        return;
    }

    const DISCOVERY_ATTEMPTS: usize = 60;
    for attempt in 1..=DISCOVERY_ATTEMPTS {
        unsafe {
            if let Ok(existing) = FindWindowW(w!("ChalzDock_Bar"), None) {
                let mut pid = 0;
                GetWindowThreadProcessId(existing, Some(&mut pid));
                if pid != 0 {
                    let _ = AllowSetForegroundWindow(pid);
                }
                SetLastError(ERROR_SUCCESS);
                let delivered = SendMessageTimeoutW(
                    existing,
                    message,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    1500,
                    None,
                );
                if delivered.0 == 0 {
                    log_settings_wakeup_failure(&format!(
                        "ChalzDock_Bar did not acknowledge Settings wakeup (Win32 error {})",
                        GetLastError().0,
                    ));
                }
                return;
            }
        }
        if attempt < DISCOVERY_ATTEMPTS {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    log_settings_wakeup_failure("Could not find ChalzDock_Bar for Settings wakeup after 60 attempts");
}

fn log_settings_wakeup_failure(message: &str) {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let directory = Path::new(&local).join("ChalzDock");
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("panic.log"))
    {
        let _ = writeln!(log, "--settings: {message}");
    }
}

fn release_settings_capture(hwnd: HWND) {
    unsafe {
        if GetCapture() == hwnd {
            RELEASING_CAPTURE.with(|r| r.set(true));
            let _ = ReleaseCapture();
            RELEASING_CAPTURE.with(|r| r.set(false));
        }
    }
}

fn island_hud_allowed(cfg: &AppConfig) -> bool {
    cfg.dynamic_island_enabled && !cfg.dock_position.is_top()
}

struct PowerSettingNotifyGuard(Option<HPOWERNOTIFY>);

impl Drop for PowerSettingNotifyGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            unsafe {
                let _ = UnregisterPowerSettingNotification(handle);
            }
        }
    }
}

unsafe fn parse_brightness_power_setting(ptr: *const u8) -> Option<u8> {
    if ptr.is_null() {
        return None;
    }
    let guid_off = std::mem::offset_of!(POWERBROADCAST_SETTING, PowerSetting);
    let len_off = std::mem::offset_of!(POWERBROADCAST_SETTING, DataLength);
    let data_off = std::mem::offset_of!(POWERBROADCAST_SETTING, Data);
    let guid = std::ptr::read_unaligned(ptr.add(guid_off).cast::<GUID>());
    let data_len = std::ptr::read_unaligned(ptr.add(len_off).cast::<u32>());
    if guid != GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS
        || data_len < std::mem::size_of::<u32>() as u32
    {
        return None;
    }
    let raw = std::ptr::read_unaligned(ptr.add(data_off).cast::<u32>());
    Some(raw.min(100) as u8)
}

fn is_lock_key_toggled(kind: LockKeyKind) -> bool {
    let vk = match kind {
        LockKeyKind::CapsLock => VK_CAPITAL,
        LockKeyKind::NumLock => VK_NUMLOCK,
    };
    unsafe { (GetKeyState(vk.0 as i32) & 1) != 0 }
}

struct RawInputKeyboardGuard(bool);

impl Drop for RawInputKeyboardGuard {
    fn drop(&mut self) {
        if self.0 {
            let dev = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x06,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: HWND::default(),
            };
            unsafe {
                let _ = RegisterRawInputDevices(
                    &[dev],
                    std::mem::size_of::<RAWINPUTDEVICE>() as u32,
                );
            }
            self.0 = false;
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct BrightnessHudTracker {
    primed: bool,
    last_pct: Option<u8>,
    last_slider_at: Option<Instant>,
    last_slider_pct: Option<u8>,
}

impl BrightnessHudTracker {
    fn on_power_setting_changed(&mut self, pct: u8) -> Option<u8> {
        self.on_power_setting_changed_at(pct, Instant::now())
    }

    fn on_power_setting_changed_at(&mut self, pct: u8, now: Instant) -> Option<u8> {
        let clamped = pct.min(100);
        if !self.primed {
            self.primed = true;
            self.last_pct = Some(clamped);
            return None;
        }
        if let (Some(at), Some(slider_pct)) = (self.last_slider_at, self.last_slider_pct) {
            if now.saturating_duration_since(at) <= Duration::from_millis(800)
                && clamped.abs_diff(slider_pct) <= 2
            {
                self.last_pct = Some(clamped);
                return None;
            }
        }
        if self.last_pct == Some(clamped) {
            return None;
        }
        self.last_pct = Some(clamped);
        Some(clamped)
    }

    fn on_slider_changed(&mut self, prev_pct: Option<u8>, next_pct: Option<u8>) -> Option<u8> {
        self.on_slider_changed_at(prev_pct, next_pct, Instant::now())
    }

    fn on_slider_changed_at(
        &mut self,
        prev_pct: Option<u8>,
        next_pct: Option<u8>,
        now: Instant,
    ) -> Option<u8> {
        let next = next_pct?.min(100);
        self.primed = true;
        if prev_pct == Some(next) {
            self.last_pct.get_or_insert(next);
            return None;
        }
        self.last_slider_at = Some(now);
        self.last_slider_pct = Some(next);
        if self.last_pct == Some(next) {
            return None;
        }
        self.last_pct = Some(next);
        Some(next)
    }
}

fn connected_bt_names_from_snapshot(
    snap: &crate::sys::quick_controls::QuickControlsSnapshot,
) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = snap
        .bt_devices
        .iter()
        .filter(|d| d.connected)
        .map(|d| d.name.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    if snap.bt_devices.is_empty() {
        if let Some(name) = snap
            .bt_connected_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            names.insert(name.to_string());
        }
    }
    names
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct BluetoothHudTracker {
    initialized: bool,
    last_connected: BTreeSet<String>,
    last_version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BluetoothHudTransition {
    Connected(String),
    Disconnected(String),
}

impl BluetoothHudTracker {
    fn update_from_snapshot(
        &mut self,
        snap: &crate::sys::quick_controls::QuickControlsSnapshot,
    ) -> Vec<BluetoothHudTransition> {
        if snap.version == 0 {
            return Vec::new();
        }
        self.last_version = snap.version;
        let next_connected = connected_bt_names_from_snapshot(snap);
        if !self.initialized {
            self.initialized = true;
            self.last_connected = next_connected;
            return Vec::new();
        }
        let mut transitions = Vec::new();
        for name in next_connected.difference(&self.last_connected) {
            transitions.push(BluetoothHudTransition::Connected(name.clone()));
        }
        if snap.bt_available {
            for name in self.last_connected.difference(&next_connected) {
                transitions.push(BluetoothHudTransition::Disconnected(name.clone()));
            }
            self.last_connected = next_connected;
        } else {
            // Transient enumeration failure: ignore disconnects and keep previously known connected set.
            self.last_connected.extend(next_connected);
        }
        transitions
    }
}

fn dynamic_island_effectively_visible(cfg: &AppConfig, suppressed_fullscreen: bool) -> bool {
    cfg.dynamic_island_enabled
        && !cfg.dock_position.is_top()
        && !(suppressed_fullscreen && cfg.dynamic_island_hide_in_fullscreen)
}

fn island_notifications_visible(cfg: &AppConfig, suppressed_fullscreen: bool) -> bool {
    dynamic_island_effectively_visible(cfg, suppressed_fullscreen)
        && cfg.island_notifications_enabled
}

fn should_display_notification_banner(dnd_enabled: bool, island_allowed: bool) -> bool {
    !dnd_enabled && island_allowed
}

fn should_suppress_native_toasts(
    cfg: &AppConfig,
    suppressed_fullscreen: bool,
    _island_expanded: bool,
    pending_notif_count: usize,
) -> bool {
    island_notifications_visible(cfg, false)
        && (cfg.island_suppress_native_toasts || cfg.dnd_enabled)
        && !suppressed_fullscreen
        && pending_notif_count < MAX_PENDING_NOTIFICATIONS
}

fn enqueue_pending_notification(
    pending_notifs: &mut VecDeque<SystemNotification>,
    resume_pending_notif: bool,
    notif: SystemNotification,
) {
    while pending_notifs.len() >= MAX_PENDING_NOTIFICATIONS {
        if resume_pending_notif && pending_notifs.len() > 1 {
            // Keep the interrupted toast at the front until it can resume.
            pending_notifs.remove(1);
        } else {
            pending_notifs.pop_front();
        }
    }
    pending_notifs.push_back(notif);
}

fn requeue_interrupted_notification(
    interrupted: bool,
    active_notif: &mut Option<SystemNotification>,
    pending_notifs: &mut VecDeque<SystemNotification>,
    resume_pending_notif: &mut bool,
) {
    if interrupted {
        if let Some(notif) = active_notif.take() {
            if pending_notifs.len() == MAX_PENDING_NOTIFICATIONS {
                pending_notifs.pop_front();
            }
            pending_notifs.push_front(notif);
            *resume_pending_notif = true;
        }
    }
}

fn refresh_scan_pinned_flags(results: &mut [ScannedApp], pinned: &[DockAppItem]) {
    let keys: HashSet<_> = pinned_identity_keys(pinned).into_iter().collect();
    for app in results {
        app.already_pinned = app.matches_pinned_keys(&keys);
    }
}

fn invalidate_scan_undo_after_manual_edit(
    changed: bool,
    undo_backup: &mut Option<Vec<DockAppItem>>,
) -> bool {
    if changed {
        *undo_backup = None;
    }
    changed
}

fn apply_scan_selection(
    selected: &[ScannedApp],
    replace: bool,
    pinned: &mut Vec<DockAppItem>,
    undo_backup: &mut Option<Vec<DockAppItem>>,
    status_note: &mut Option<String>,
    save: impl FnOnce(&[DockAppItem]) -> std::io::Result<()>,
) -> bool {
    if selected.is_empty() {
        return false;
    }

    let next_pinned = if replace {
        replace_pinned_with_scanned(selected)
    } else {
        merge_scanned_into_pinned(pinned, selected)
    };
    let added_count = if replace {
        next_pinned.len()
    } else {
        next_pinned.len().saturating_sub(pinned.len())
    };
    if added_count == 0 {
        if !replace {
            *status_note = Some("All selected apps already pinned".into());
        }
        return false;
    }

    if replace
        && next_pinned
            .iter()
            .map(|app| (&app.id, &app.launch_target))
            .eq(pinned.iter().map(|app| (&app.id, &app.launch_target)))
    {
        *status_note = Some("Dock already matches selection".into());
        return false;
    }
    if save(&next_pinned).is_err() {
        *status_note = Some("Could not save pinned apps".into());
        return false;
    }

    *undo_backup = Some(std::mem::replace(pinned, next_pinned));
    *status_note = Some(if replace {
        format!("Replaced dock ({} apps)", pinned.len())
    } else {
        format!("Added {} app{}", added_count, if added_count == 1 { "" } else { "s" })
    });
    true
}

fn undo_scan_selection(
    pinned: &mut Vec<DockAppItem>,
    undo_backup: &mut Option<Vec<DockAppItem>>,
    status_note: &mut Option<String>,
    save: impl FnOnce(&[DockAppItem]) -> std::io::Result<()>,
) -> bool {
    let Some(previous) = undo_backup.as_mut() else {
        return false;
    };
    if save(previous).is_err() {
        *status_note = Some("Could not save pinned apps".into());
        return false;
    }

    *pinned = std::mem::take(previous);
    *undo_backup = None;
    *status_note = Some("Restored previous dock".into());
    true
}

fn main() {
    if shell::taskbar::maybe_run_watchdog_mode() {
        return;
    }
    if sys::updater::maybe_run_apply_update_mode() {
        return;
    }
    install_panic_log();
    let just_updated = std::env::args().any(|a| a.eq_ignore_ascii_case("--updated"));
    let open_settings_on_start = std::env::args().any(|a| a.eq_ignore_ascii_case("--settings"));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let open_settings_msg = RegisterWindowMessageW(w!("ChalzDock_OpenSettings"));
        OPEN_SETTINGS_MSG.store(open_settings_msg, Ordering::Relaxed);

        // Enforce single instance; re-launching opens Settings on the running instance
        let update_guard = if !just_updated {
            sys::updater::lock_startup_against_update()
        } else {
            None
        };
        let _mutex = CreateMutexW(None, false, w!("Global\\ChalzDock_SingleInstance"));
        let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
        drop(update_guard);
        if already_running {
            wake_existing_settings(open_settings_msg);
            return;
        }
    }

    std::thread::spawn(sys::updater::cleanup_stale_update_files);
    std::thread::spawn(ensure_settings_shortcut);
    let (mut cfg, is_first_run) = AppConfig::load_with_first_run();
    crate::i18n::set_lang(cfg.language.resolve());
    crate::sys::stats::set_hour_format(cfg.hour_format);
    let open_settings_on_start = !just_updated && (open_settings_on_start || is_first_run);
    let mut taskbar_guard = NativeTaskbarGuard::acquire(cfg.smart_auto_hide);
    // Reverse drop order stops forwarding before the guard restores Explorer's appbar.
    let _tray_proxy = TrayProxyService::start();

    let gfx = match GfxContext::new() {
        Ok(g) => g,
        Err(_) => return,
    };

    let mut cached_monitors = enumerate_monitors();
    let mut primary_mon = primary_monitor();
    let mut mon = primary_mon;
    let mut dpi_scale = monitor_dpi_for_rect(mon.bounds) / 96.0;
    let (mut dock_origin_x, mut dock_origin_y, mut dock_w_px, mut dock_h_px) =
        dock_host_rect(mon.bounds, cfg.dock_position, dpi_scale);
    let avail_w = (mon.bounds.right - mon.bounds.left - 16).max(1);
    let avail_h = (mon.bounds.bottom - mon.bounds.top - 16).max(1);
    let mut start_scale = fitted_popup_scale(START_W, START_H, dpi_scale, avail_w, avail_h);
    let mut start_w_px = (START_W as f32 * start_scale).round() as i32;
    let mut start_h_px = (START_H as f32 * start_scale).round() as i32;
    let mut spot_scale = fitted_popup_scale(SPOTLIGHT_W, SPOTLIGHT_H, dpi_scale, avail_w, avail_h);
    let mut spot_w_px = (SPOTLIGHT_W as f32 * spot_scale).round() as i32;
    let mut spot_h_px = (SPOTLIGHT_H as f32 * spot_scale).round() as i32;
    let mut clip_scale = fitted_popup_scale(CLIPBOARD_W, CLIPBOARD_H, dpi_scale, avail_w, avail_h);
    let mut clip_w_px = (CLIPBOARD_W as f32 * clip_scale).round() as i32;
    let mut clip_h_px = (CLIPBOARD_H as f32 * clip_scale).round() as i32;
    let mut run_scale = fitted_popup_scale(RUN_W, RUN_H, dpi_scale, avail_w, avail_h);
    let mut run_w_px = (RUN_W as f32 * run_scale).round() as i32;
    let mut run_h_px = (RUN_H as f32 * run_scale).round() as i32;
    let mut tray_w_px = (TRAY_W as f32 * dpi_scale).round() as i32;
    let (mut audio_scale, mut audio_w_px, mut audio_h_px) =
        audio_popup_dimensions(mon.work, mon.bounds, &cfg, dpi_scale);
    let (mut island_scale, mut island_w_px, mut island_h_px, mut island_x, mut island_y) =
        island_work_area_geometry(primary_mon.work, dpi_scale, cfg.dynamic_island_scale);
    if let Some(off_x) = cfg.island_offset_x {
        island_x = off_x.clamp(
            primary_mon.bounds.left + 4,
            primary_mon.bounds.right - island_w_px as i32 - 4,
        );
    }
    if let Some(off_y) = cfg.island_offset_y {
        island_y = off_y.clamp(
            primary_mon.bounds.top + 4,
            primary_mon.bounds.bottom - island_h_px as i32 - 4,
        );
    }
    // (down_x, down_y, start_x, start_y, moved beyond drag threshold)
    let mut island_drag: Option<(i32, i32, i32, i32, bool)> = None;
    let (mut settings_scale, settings_w_px, settings_h_px) =
        settings_dimensions(dpi_scale, mon.work);
    let mut clock_scale = fitted_popup_scale(CLOCK_W, CLOCK_H, dpi_scale, avail_w, avail_h);
    let mut stats_scale = fitted_popup_scale(STATS_W, STATS_H, dpi_scale, avail_w, avail_h);
    let mut clock_w_px = (CLOCK_W as f32 * clock_scale).round() as i32;
    let mut clock_h_px = (CLOCK_H as f32 * clock_scale).round() as i32;
    let mut memo_dialog_scale =
        fitted_popup_scale(MEMO_DIALOG_W, MEMO_DIALOG_H, dpi_scale, avail_w, avail_h);
    let mut memo_dialog_w_px = (MEMO_DIALOG_W as f32 * memo_dialog_scale).round() as i32;
    let mut memo_dialog_h_px = (MEMO_DIALOG_H as f32 * memo_dialog_scale).round() as i32;
    let mut stats_w_px = (STATS_W as f32 * stats_scale).round() as i32;
    let mut stats_h_px = (STATS_H as f32 * stats_scale).round() as i32;
    let app_menu_w_px = (APP_MENU_W as f32 * dpi_scale).round() as i32;
    let app_menu_h_px = (APP_MENU_H as f32 * dpi_scale).round() as i32;

    register_class(w!("ChalzDock_Bar"), dock_wnd_proc);
    register_class(w!("ChalzDock_Island"), island_wnd_proc);
    register_class(w!("ChalzDock_Settings"), settings_wnd_proc);
    register_class(w!("ChalzDock_Start"), start_wnd_proc);
    register_class(w!("ChalzDock_Spotlight"), spot_wnd_proc);
    register_class(w!("ChalzDock_Clipboard"), clip_wnd_proc);
    register_class(w!("ChalzDock_Run"), run_wnd_proc);
    register_class(w!("ChalzDock_Tray"), tray_wnd_proc);
    register_class(w!("ChalzDock_Audio"), audio_wnd_proc);
    register_class(w!("ChalzDock_Clock"), clock_wnd_proc);
    register_class(w!("ChalzDock_MemoDlg"), memo_dlg_wnd_proc);
    register_class(w!("ChalzDock_Stats"), stats_wnd_proc);
    register_class(w!("ChalzDock_AppMenu"), app_menu_wnd_proc);
    register_class(w!("ChalzDock_Preview"), preview_wnd_proc);
    register_class(w!("ChalzDock_Expose"), expose_wnd_proc);
    register_class(w!("ChalzDock_Stack"), stack_wnd_proc);
    register_class_with_cursor(
        w!("ChalzDockScreenTool"),
        screen_tool_wnd_proc,
        Some(IDC_CROSS),
    );
    register_class(w!("ChalzDockAltTab3D"), alt_tab_wnd_proc);

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let noact_ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
    let overlay_ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;

    let dock_hwnd = unsafe {
        CreateWindowExW(
            noact_ex,
            w!("ChalzDock_Bar"),
            w!("ChalzDock"),
            WS_POPUP,
            dock_origin_x,
            dock_origin_y,
            dock_w_px as i32,
            dock_h_px as i32,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let island_hwnd = unsafe {
        CreateWindowExW(
            noact_ex,
            w!("ChalzDock_Island"),
            w!("ChalzDock Island"),
            WS_POPUP,
            island_x,
            island_y,
            island_w_px as i32,
            island_h_px as i32,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let mut shelf_store = ShelfStore::new();
    let (drag_tx, drag_rx) = mpsc::channel::<IslandDragEvent>();
    let dock_wake_raw = dock_hwnd.0 as isize;
    let shelf_drop_guard = install_island_drop_target(
        island_hwnd,
        drag_tx,
        Arc::new(move || unsafe {
            let _ = PostMessageW(
                HWND(dock_wake_raw as *mut std::ffi::c_void),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
        }),
    );
    if let Err(err) = &shelf_drop_guard {
        eprintln!("Could not register the Shelf drop target: {err}");
    }
    if let Err(err) = unsafe { AddClipboardFormatListener(island_hwnd) } {
        eprintln!("Could not register the Shelf clipboard listener: {err}");
    }

    let (hidden_x, hidden_y) = current_hidden_overlay_pos(settings_w_px, settings_h_px);
    let settings_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Settings"),
            w!("ChalzDock Settings"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            settings_w_px,
            settings_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let start_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Start"),
            w!("ChalzDock Start"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            start_w_px,
            start_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let spot_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Spotlight"),
            w!("ChalzDock Spotlight"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            spot_w_px,
            spot_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let clip_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Clipboard"),
            w!("ChalzDock Clipboard"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            clip_w_px,
            clip_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let run_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Run"),
            w!("ChalzDock Run"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            run_w_px,
            run_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let tray_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Tray"),
            w!("ChalzDock Tray"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            tray_w_px,
            (TRAY_H as f32 * dpi_scale).round() as i32,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let audio_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Audio"),
            w!("ChalzDock Audio"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            audio_w_px,
            audio_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let clock_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Clock"),
            w!("ChalzDock Clock"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            clock_w_px,
            clock_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let memo_dlg_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_MemoDlg"),
            w!("ChalzDock Memo"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            memo_dialog_w_px,
            memo_dialog_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let stats_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Stats"),
            w!("ChalzDock Stats"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            stats_w_px,
            stats_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let app_menu_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_AppMenu"),
            w!("ChalzDock App Menu"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            app_menu_w_px,
            app_menu_h_px,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let preview_hwnd = unsafe {
        CreateWindowExW(
            noact_ex,
            w!("ChalzDock_Preview"),
            w!("ChalzDock Preview"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            (240.0 * dpi_scale).round() as i32,
            (172.0 * dpi_scale).round() as i32,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    // Dedicated transparent activatable overlay for Floating App Exposé.
    // Intentionally excluded from `popup_hwnds` so `sync_all_popup_backdrops` never applies
    // HWND-wide Acrylic/Mica behind the transparent canvas around floating cards.
    let expose_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Expose"),
            w!("ChalzDock Expose"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            (712.0 * dpi_scale).round() as i32,
            (286.0 * dpi_scale).round() as i32,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    let stack_hwnd = unsafe {
        CreateWindowExW(
            overlay_ex,
            w!("ChalzDock_Stack"),
            w!("ChalzDock Stack"),
            WS_POPUP,
            hidden_x,
            hidden_y,
            (STACK_WIDTH as f32 * dpi_scale).round() as i32,
            (MAX_STACK_HEIGHT as f32 * dpi_scale).round() as i32,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default()
    };

    // All 12 backdrop-bearing popup HWNDs (never apply HWND-wide DWM Acrylic to dock_hwnd, island_hwnd, or expose_hwnd)
    let popup_hwnds = [
        settings_hwnd,
        audio_hwnd,
        start_hwnd,
        spot_hwnd,
        clip_hwnd,
        stats_hwnd,
        clock_hwnd,
        memo_dlg_hwnd,
        run_hwnd,
        tray_hwnd,
        app_menu_hwnd,
        preview_hwnd,
        stack_hwnd,
    ];
    let mut live_capture_ok =
        sync_all_capture_affinities(&cfg, dock_hwnd, island_hwnd, expose_hwnd, &popup_hwnds, None);
    gfx.set_live_capture_allowed(live_capture_ok && cfg.is_liquid_glass() && cfg.glass_live_refraction);

    spawn_island_paste_hook();
    spawn_outside_click_hook();
    let mut suppressed_fullscreen = is_any_true_fullscreen_on_primary();
    let mut dock_suppressed_fullscreen = is_any_true_fullscreen_on_monitor(mon.bounds, &[]);
    let mut dock_badges = DockBadgeTracker::default();
    let mut win_key_hook = if should_keep_win_key_hook(&cfg) {
        let hook = WinKeyHook::start_with_all_options(
            dock_hwnd,
            cfg.intercept_win_key,
            cfg.intercept_win_r,
            cfg.intercept_win_a,
            cfg.block_win_key_in_fullscreen,
            suppressed_fullscreen,
        );
        if let Some(h) = hook.as_ref() {
            h.set_alt_tab_enabled(cfg.alt_tab_3d_enabled);
        }
        hook
    } else {
        WinKeyHook::set_options(false, false);
        WinKeyHook::set_win_a_enabled(false);
        WinKeyHook::set_block_in_fullscreen(false);
        WinKeyHook::set_suppressed(suppressed_fullscreen);
        None
    };
    let mut registered_spotlight_hotkey = if register_spotlight_hotkey(dock_hwnd, cfg.spotlight_hotkey) {
        Some(cfg.spotlight_hotkey)
    } else {
        None
    };
    unsafe {
        let _ = ShowWindow(dock_hwnd, SW_SHOWNOACTIVATE);
    }
    set_island_window_visible(
        island_hwnd,
        dynamic_island_effectively_visible(&cfg, suppressed_fullscreen),
        island_x,
        island_y,
    );
    unsafe {
        let _ = RegisterHotKey(
            dock_hwnd,
            HOTKEY_REVEAL_DOCK,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_D.0 as u32,
        );
    }
    let mut global_shortcuts_state = GlobalShortcutState::default();
    let startup_shortcut_conflicts = sync_global_shortcuts(
        dock_hwnd,
        cfg.global_shortcuts_enabled,
        &mut global_shortcuts_state,
    );

    let mut dock_view = match DockView::new(&gfx, dock_hwnd, dock_w_px, dock_h_px, dpi_scale) {
        Ok(v) => v,
        Err(_) => return,
    };
    let mut island_view = match DynamicIslandView::new(&gfx, island_hwnd, island_scale) {
        Ok(v) => v,
        Err(_) => return,
    };
    island_view.set_dnd_active(cfg.dnd_enabled);
    island_view.set_visibility_mode(cfg.island_visibility_mode);
    island_view.set_hover_hide_delay_ms(cfg.island_hover_hide_delay_ms);
    island_view.sync_converter_and_ticker_config(&cfg);
    if cfg.global_shortcuts_enabled
        && !startup_shortcut_conflicts.is_empty()
        && island_hud_allowed(&cfg)
    {
        island_view.post_toast(
            "Global Hotkeys".into(),
            format_shortcut_conflict_notice(&startup_shortcut_conflicts),
            3600,
        );
    }
    let power_brightness_notify = PowerSettingNotifyGuard(unsafe {
        RegisterPowerSettingNotification(
            HANDLE(dock_hwnd.0),
            &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .ok()
    });
    let raw_keyboard_guard = {
        let dev = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x06,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: dock_hwnd,
        };
        let ok = unsafe {
            RegisterRawInputDevices(&[dev], std::mem::size_of::<RAWINPUTDEVICE>() as u32).is_ok()
        };
        RawInputKeyboardGuard(ok)
    };
    let wts_session_registered =
        unsafe { WTSRegisterSessionNotification(dock_hwnd, NOTIFY_FOR_THIS_SESSION).is_ok() };
    // Popup DirectComposition swapchains are allocated lazily on first open & freed after 10s idle
    let mut settings_pop: LazyPopup<SettingsWindowView> = LazyPopup::default();
    let mut settings_visible = false;
    let mut startup_enabled = false;
    let mut ai_blur_enabled = false;
    let mut start_pop: LazyPopup<StartMenuView> = LazyPopup::default();
    let mut spot_pop: LazyPopup<SpotlightView> = LazyPopup::default();
    let mut clip_pop: LazyPopup<ClipboardView> = LazyPopup::default();
    let mut clipboard_prev_fg: Option<ClipboardPasteTarget> = None;
    let mut clip_pending_deactivate = false;
    let mut run_pop: LazyPopup<RunPopupView> = LazyPopup::default();
    let (browse_tx, browse_rx) = std::sync::mpsc::channel::<(u64, Option<String>)>();
    let mut browse_in_progress = false;
    let mut browse_generation: u64 = 0;
    let mut tray_pop: LazyPopup<TrayPopupView> = LazyPopup::default();
    let mut audio_pop: LazyPopup<AudioPopupView> = LazyPopup::default();
    let mut clock_pop: LazyPopup<ClockPopupView> = LazyPopup::default();
    let mut memo_dlg_pop: LazyPopup<MemoDialogView> = LazyPopup::default();
    let mut last_clock_caret_vis = false;
    let mut stats_pop: LazyPopup<StatsPopupView> = LazyPopup::default();
    let mut app_menu_pop: LazyPopup<AppMenuPopupView> = LazyPopup::default();
    let mut app_menu_pending_deactivate = false;
    let mut preview_pop: LazyPopup<PreviewPopupHost> = LazyPopup::default();
    let mut preview_state = PreviewHoverState::default();
    let mut expose_pop: LazyPopup<ExposePopupHost> = LazyPopup::default();
    let mut expose_state = ExposeState::default();
    let mut stack_pop: LazyPopup<StackPopupHost> = LazyPopup::default();
    let mut alt_tab_pop: LazyPopup<AltTab3DView> = LazyPopup::default();
    let mut alt_tab_hwnd: Option<HWND> = None;
    let mut alt_tab_open = false;
    let mut force_alt_tab_render = false;
    let mut alt_tab_gen: u64 = 0;
    let mut alt_tab_capture_cancel: Option<std::sync::Arc<AtomicBool>> = None;
    let (alt_tab_cap_tx, alt_tab_cap_rx) = mpsc::channel::<(u64, usize, u32, u32, Vec<u8>)>();
    let mut screen_tool_hwnd: Option<HWND> = None;
    let mut screen_tool_overlay: Option<ScreenToolOverlay> = None;
    let mut folder_picker_rx: Option<mpsc::Receiver<Option<PathBuf>>> = None;
    let mut music_dir_picker_rx: Option<mpsc::Receiver<Option<PathBuf>>> = None;
    let mut icon_picker_rx: Option<PendingIconPicker> = None;
    let mut convert_picker_rx: Option<mpsc::Receiver<Vec<PathBuf>>> = None;
    let mut convert_dir_picker_rx: Option<mpsc::Receiver<Option<PathBuf>>> = None;
    let mut qr_files_picker_rx: Option<mpsc::Receiver<Vec<PathBuf>>> = None;
    let mut qr_dir_picker_rx: Option<mpsc::Receiver<Option<Result<PathBuf, String>>>> = None;
    let (qr_shelf_icon_tx, qr_shelf_icon_rx) = mpsc::channel::<(u64, RawIcon)>();
    let file_converter = FileConverter::new();
    let mut last_converter_version: u64 = file_converter.version();
    let qr_transfer = QrTransferService::new();
    let mut last_qr_version: u64 = qr_transfer.version();
    let mut last_qr_countdown_tick = Instant::now();
    island_view.set_qr_snapshot(qr_transfer.snapshot());
    let mut stack_icons_rx = spawn_stack_custom_icons_loader(&cfg.dock_stacks);
    let mut weather_prev_fg: Option<HWND> = None;

    HIT_STATE.with(|h| {
        let mut st = h.borrow_mut();
        st.dock_hwnd = dock_hwnd;
        st.island_hwnd = island_hwnd;
        st.dock_pos = cfg.dock_position;
        st.dock_host_w = dock_w_px as f32 / dpi_scale;
        st.dock_host_h = dock_h_px as f32 / dpi_scale;
        st.dpi_scale = dpi_scale;
        st.island_scale = island_scale;
        st.settings_scale = settings_scale;
        st.start_scale = start_scale;
        st.spot_scale = spot_scale;
        st.clip_scale = clip_scale;
        st.run_scale = run_scale;
        st.audio_scale = audio_scale;
        st.clock_scale = clock_scale;
        st.memo_dialog_scale = memo_dialog_scale;
        st.stats_scale = stats_scale;
        st.preview_scale = dpi_scale;
        st.expose_scale = dpi_scale;
        st.stack_scale = dpi_scale;
    });

    // Core services
    let mut pinned_apps = load_pinned_apps();
    let mut catalog = AppCatalog::start_with_pins(
        &pinned_apps,
        &cfg.start_pinned_apps,
        &cfg.start_unpinned_apps,
    );
    let mut last_catalog_entries_ver = catalog.entries_version();
    let mut last_catalog_icons_ver = catalog.icons_version();
    let mut dock_items: Vec<DockAppItem> = pinned_apps.clone();
    let mut last_dock_sig = dock_items_signature(&dock_items);
    let mut icon_cache: HashMap<String, CachedIcon> = HashMap::new();
    let mut audio = AudioController::new();
    let (mut audio_state, _) = audio.poll();
    let mic_mon = MicPrivacyMonitor::start();
    let mut mic_usage = mic_mon.snapshot();
    let mut last_mic_version = mic_mon.version();
    island_view.set_mic_usage(mic_usage.clone());
    let mut awake_ctrl = AwakeController::new();
    let mut last_awake_poll = Instant::now();
    let mut last_awake_badge_sync = Instant::now();
    let brightness = BrightnessController::new();
    let mut last_audio_brightness = if brightness.supported() {
        brightness.percent()
    } else {
        None
    };
    let monitors_ctrl = crate::sys::monitors::MultiMonitorController::new();
    monitors_ctrl.sync_internal_brightness(last_audio_brightness);
    let mut last_monitors_version: u64 = u64::MAX;
    let quick_controls = crate::sys::quick_controls::QuickControlsController::new();
    quick_controls.request_refresh();
    let mut last_qc_version = quick_controls.version();
    let mut last_start_update_pending = quick_controls.snapshot().windows_update_pending;
    let mut last_start_update_poll = Instant::now();
    let mut last_qc_poll = Instant::now();
    let mut brightness_hud = BrightnessHudTracker::default();
    let mut bt_hud = BluetoothHudTracker::default();
    let mut last_bt_device_refresh: Option<Instant> = None;
    let mut pending_bt_device_refresh = false;
    let mut last_caps_lock = is_lock_key_toggled(LockKeyKind::CapsLock);
    let mut last_num_lock = is_lock_key_toggled(LockKeyKind::NumLock);
    let mut lock_recheck_until: Option<Instant> = None;
    let mut update_status = if just_updated
        && (!cfg.dynamic_island_enabled
            || cfg.dock_position.is_top()
            || !cfg.island_notifications_enabled)
    {
        UpdateStatus::UpToDate
    } else {
        UpdateStatus::Idle
    };
    let mut manual_update_toast = false;
    let mut pending_manual_update_toast: Option<SystemNotification> = if just_updated
        && cfg.dynamic_island_enabled
        && !cfg.dock_position.is_top()
        && cfg.island_notifications_enabled
    {
        let mut notif = SystemNotification {
            id: -1001,
            event_id: 0,
            app_name: "ChalzDock".into(),
            title: "ChalzDock updated".into(),
            body: format!("Now running v{}", sys::updater::current_version()),
            avatar_bgra: None,
            received_unix: now_unix_secs(),
        };
        if island_view.record_notification(&gfx, &mut notif) && !cfg.dnd_enabled {
            Some(notif)
        } else {
            None
        }
    } else {
        None
    };
    let (update_tx, update_rx) =
        std::sync::mpsc::channel::<Result<Option<UpdateInfo>, String>>();
    let (install_tx, install_rx) =
        std::sync::mpsc::channel::<Result<StagedUpdate, String>>();
    let (sleep_fail_tx, sleep_fail_rx) =
        std::sync::mpsc::channel::<(&'static str, &'static str)>();
    let mut startup_update_pending = cfg.auto_check_updates;
    let mut startup_gpu_trim_pending = true;
    let startup_time = Instant::now();
    let stats_worker = StatsWorker::new();
    stats_worker.request_battery_basic();
    let (mut stats_snap, mut last_stats_version) = stats_worker.snapshot_with_version();
    let storage_svc = StorageService::start();
    let mut storage_snap = StorageSnapshot::default();
    let mut pending_storage_scans = 0_usize;
    let mut power_mon = PowerMonitor::new();
    let mut last_dock_awake_sync = Instant::now();
    let mut last_dock_battery_sync = Instant::now();
    let mut last_stock_sync = Instant::now();
    let mut stock_quotes_cache: std::collections::HashMap<String, crate::sys::stock::StockQuote> =
        std::collections::HashMap::new();
    let mut last_battery_history_sync = Instant::now();
    let mut prev_sample_battery_rate = false;
    let mut battery_health = BatteryHealth::default();
    let mut cached_connected_batteries: Vec<ConnectedBatteryDevice> = Vec::new();
    let mut cached_connected_peripherals: Vec<ConnectedPeripheral> = Vec::new();
    let mut last_power_poll = Instant::now();
    let mut last_dock_stats = (
        stats_snap.cpu_pct,
        stats_snap.ram_pct,
        stats_snap.gpu_pct,
        stats_snap.clock_text.clone(),
    );
    let mut stats_tick_count: u64 = 0;
    let app_scanner = AppScannerService::start();
    let mut scan_version: u64 = 0;
    let mut scan_results: Vec<ScannedApp> = Vec::new();
    let mut scan_checked: HashSet<String> = HashSet::new();
    let mut scan_status_note: Option<String> = None;
    let mut scan_undo_backup: Option<Vec<DockAppItem>> = None;
    let media_svc = MediaService::start(cfg.light_player_path.clone());
    let mut last_media_version: u64 = u64::MAX;
    let ai_mgr = AiQuotaManager::start();
    let api_key_mgr = crate::ai::api_key::ApiKeyQuotaManager::start();
    let chat_mgr = crate::ai::chat::ChatManager::start();
    let mut last_chat_version: u64 = u64::MAX;
    let folder_player = crate::sys::folder_player::FolderPlayer::start(cfg.music_library_dir.clone());
    let mut folder_ready = false;
    let mut light_online = false;
    let mut last_folder_sig: (
        bool,
        String,
        bool,
        usize,
        usize,
        crate::sys::folder_player::RepeatMode,
        usize,
    ) = (
        false,
        String::new(),
        false,
        0,
        0,
        crate::sys::folder_player::RepeatMode::RepeatAll,
        0,
    );
    let mut last_folder_render = Instant::now();
    let mut last_ai_version: u64 = 0;
    let screen_time = ScreenTimeService::new(cfg.screen_time_enabled);
    let mut last_screentime_version: u64 = 0;
    let mut last_screentime_query: Option<(ScreenTimeRange, i32)> = None;
    let ai_analytics = AiAnalyticsManager::new();
    let mut last_ai_analytics_version: u64 = 0;
    let mut last_ai_analytics_query: Option<(AiProvider, AiActivityRange)> = None;
    let mut last_ai_analytics_poll: Option<Instant> = None;
    let mut was_ai_page_open = false;
    let mut last_shelf_version: u64 = shelf_store.version();
    let mut weather_started = should_start_weather_service(
        cfg.dynamic_island_enabled,
        cfg.dock_position.is_top(),
        cfg.widget_weather,
        false,
    );
    let mut weather_svc = WeatherService::start_if_with_location(
        weather_started,
        saved_to_weather_loc(cfg.weather_location.as_ref()),
    );
    let mut weather_snap = weather_svc.snapshot();
    let mut last_weather_version: u64 = weather_svc.version();
    let mut last_weather_search_version: u64 = u64::MAX;
    let mut last_island_clock_check = Instant::now();
    let mut last_island_clock_min: (u16, u16) = unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        (st.wHour, st.wMinute)
    };
    let mut was_island_kb_open = false;
    let mut pending_notifs: VecDeque<SystemNotification> =
        VecDeque::with_capacity(MAX_PENDING_NOTIFICATIONS);
    let want_notif_suppress = should_suppress_native_toasts(
        &cfg,
        suppressed_fullscreen,
        island_view.expanded,
        pending_notifs.len(),
    );
    let mut last_notif_suppress = want_notif_suppress;
    let notif_svc = NotificationService::start(
        (cfg.dynamic_island_enabled
            && !cfg.dock_position.is_top()
            && cfg.island_notifications_enabled)
            || cfg.dock_badges_enabled,
        want_notif_suppress,
    );
    let mut active_notif: Option<SystemNotification> = None;
    let mut resume_pending_notif = false;
    if registered_spotlight_hotkey.is_none() {
        let body = match cfg.spotlight_hotkey {
            SpotlightHotkey::AltSpace => "Another app is already using Alt+Space",
            SpotlightHotkey::CtrlSpace => "Another app is already using Ctrl+Space",
        };
        surface_settings_feedback(
            island_notifications_visible(&cfg, suppressed_fullscreen),
            &mut island_view,
            &gfx,
            &mut pending_notifs,
            resume_pending_notif,
            "Shortcut unavailable",
            body,
        );
    }
    let mut drag_dirty = false;
    let (auth_tx, auth_rx) = mpsc::channel::<AuthToastEvent>();
    let (ocr_tx, ocr_rx) = mpsc::channel::<(u64, Result<String, String>)>();
    let mut ocr_gen: u64 = 0;

    let mut last_frame = Instant::now();
    let mut last_win_poll = Instant::now() - Duration::from_secs(5);
    let mut last_audio_poll = Instant::now();
    let mut last_stats_poll = Instant::now() - Duration::from_secs(5);
    let mut last_fs_poll = Instant::now();
    let mut last_topmost_pulse = Instant::now();
    let mut last_reap_poll = Instant::now();
    let mut last_backdrop_poll = Instant::now() - Duration::from_secs(1);
    let mut overlay_opened_at = Instant::now() - Duration::from_secs(5);
    let mut running = true;
    let mut force_dock_render = true;
    let mut force_island_render = true;
    let mut last_dock_rgn = None;
    let mut last_island_rgn: Option<(i32, i32, i32, i32, i32)> = None;

    if open_settings_on_start {
        push_event(UiEvent::OpenSettingsWindow);
    }

    sys::updater::signal_update_ready();

    while running {
        // Drain Win32 message queue without blocking
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                    running = false;
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !running {
            break;
        }

        // Drain OAuth background events
        while let Ok(ev) = auth_rx.try_recv() {
            requeue_interrupted_notification(
                island_view.has_notification_toast(),
                &mut active_notif,
                &mut pending_notifs,
                &mut resume_pending_notif,
            );
            island_view.post_toast(ev.title, ev.subtitle, 3200);
            island_view.refresh_ai_accounts_cache();
            ai_mgr.request_refresh(ev.provider);
            force_island_render = true;
        }

        // Drain background OCR completions (ignore stale generations)
        while let Ok((gen_id, res)) = ocr_rx.try_recv() {
            if gen_id != ocr_gen {
                continue;
            }
            match res {
                Ok(text) if !text.trim().is_empty() => {
                    let (saved_to_shelf, copied) = shelf_store.push_and_copy_text(&text);
                    let (words, preview) = ocr_preview_summary(&text);
                    if island_hud_allowed(&cfg) {
                        requeue_interrupted_notification(
                            island_view.has_notification_toast(),
                            &mut active_notif,
                            &mut pending_notifs,
                            &mut resume_pending_notif,
                        );
                        island_view.post_ocr_hud(words, &preview, copied, saved_to_shelf);
                    }
                    force_island_render = true;
                }
                Ok(_) => {
                    if island_hud_allowed(&cfg) {
                        requeue_interrupted_notification(
                            island_view.has_notification_toast(),
                            &mut active_notif,
                            &mut pending_notifs,
                            &mut resume_pending_notif,
                        );
                        island_view.post_ocr_hud(0, "", false, false);
                        force_island_render = true;
                    }
                }
                Err(err_msg) => {
                    if island_hud_allowed(&cfg) {
                        requeue_interrupted_notification(
                            island_view.has_notification_toast(),
                            &mut active_notif,
                            &mut pending_notifs,
                            &mut resume_pending_notif,
                        );
                        island_view.post_toast("Text Extractor".into(), err_msg, 2400);
                        force_island_render = true;
                    }
                }
            }
        }

        while let Ok(ev) = drag_rx.try_recv() {
            match ev {
                IslandDragEvent::DragEnter {
                    has_convertible,
                    screen_pt,
                } => {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    let client_dip = screen_pt_to_island_dip(island_hwnd, screen_pt, island_scale);
                    island_view.expand_to_shelf_for_drag(has_convertible, client_dip);
                }
                IslandDragEvent::DragOver { screen_pt } => {
                    let client_dip = screen_pt_to_island_dip(island_hwnd, screen_pt, island_scale);
                    if !island_view.update_drag_cursor(client_dip) {
                        continue;
                    }
                }
                IslandDragEvent::DragLeave => island_view.collapse_after_drag_leave_if_auto(),
                IslandDragEvent::Drop {
                    paths,
                    has_convertible,
                    screen_pt,
                } => {
                    let client_dip = screen_pt_to_island_dip(island_hwnd, screen_pt, island_scale);
                    match island_view.resolve_file_drop(&paths, has_convertible, client_dip) {
                        DropRoute::Convert(conv_paths) => {
                            if !file_converter.snapshot_batch().working {
                                file_converter.clear_batch();
                                last_converter_version = file_converter.version();
                                island_view.set_converter_batch(file_converter.snapshot_batch());
                            }
                            island_view.open_converter_with_files(conv_paths);
                        }
                        DropRoute::QrDrop(qr_paths) => {
                            let on_qr_page = island_view.expanded
                                && island_view.current_page() == IslandPage::QrTransfer;
                            if on_qr_page
                                && qr_transfer.is_active()
                                && qr_transfer.snapshot().mode == QrMode::Send
                            {
                                qr_transfer.add_send_files(qr_paths);
                                island_view.finish_qr_drop_keep_open();
                            } else if on_qr_page
                                && island_view.qr_selected_mode() == QrMode::Send
                                && !island_view.qr_staged_paths().is_empty()
                            {
                                island_view.add_qr_staged_files(&qr_paths);
                                let combined = island_view.qr_staged_paths().to_vec();
                                island_view.finish_qr_drop_keep_open();
                                qr_transfer.start_send(combined);
                            } else {
                                island_view.open_qr_with_send_files(qr_paths.clone());
                                qr_transfer.start_send(qr_paths);
                            }
                            last_qr_version = qr_transfer.version();
                            last_qr_countdown_tick = Instant::now();
                            island_view.set_qr_snapshot(qr_transfer.snapshot());
                        }
                        DropRoute::Shelf => {
                            // 在媒体页拖入音频文件或文件夹时，整批追加到内置播放器歌单。
                            if island_view.expanded
                                && island_view.current_page() == IslandPage::Media
                            {
                                let sources: Vec<PathBuf> = paths
                                    .iter()
                                    .filter(|p| {
                                        p.is_dir()
                                            || p.extension().and_then(|e| e.to_str()).is_some_and(
                                                |e| {
                                                    matches!(
                                                        e.to_ascii_lowercase().as_str(),
                                                        "mp3" | "wav" | "flac" | "ogg"
                                                            | "oga" | "m4a" | "aac" | "opus"
                                                    )
                                                },
                                            )
                                    })
                                    .cloned()
                                    .collect();
                                if !sources.is_empty() {
                                    folder_player.enqueue_paths(sources);
                                    island_view.finish_shelf_drop();
                                    force_dock_render = true;
                                    continue;
                                }
                            }
                            let added = shelf_store.push_files(&paths);
                            island_view.finish_shelf_drop();
                            if island_view.expanded {
                                if island_view.current_page() != IslandPage::Shelf {
                                    island_view.select_shelf_page();
                                }
                                if added > 0 {
                                    island_view.scroll_shelf(-(shelf_store.items().len() as isize));
                                }
                            } else if added > 0 {
                                requeue_interrupted_notification(
                                    island_view.has_notification_toast(),
                                    &mut active_notif,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                );
                                let items = if added == 1 { "item" } else { "items" };
                                island_view
                                    .show_shelf_toast("Added to Shelf", &format!("{added} {items}"));
                            }
                        }
                    }
                }
            }
            force_island_render = true;
        }

        // Process queued UI events
        let previous_island_scale = cfg.dynamic_island_scale;
        let mut display_changed = false;
        let mut settings_dirty = false;
        let mut audio_dirty = false;
        let mut stats_dirty = false;
        let mut scan_pins_changed = false;
        let mut scan_requested = false;
        let mut screen_tool_dirty = false;
        macro_rules! switch_dock_monitor {
            ($next_mon:expr) => {{
                mon = $next_mon;
                dpi_scale = monitor_dpi_for_rect(mon.bounds) / 96.0;
                let avail_w = (mon.bounds.right - mon.bounds.left - 16).max(1);
                let avail_h = (mon.bounds.bottom - mon.bounds.top - 16).max(1);
                start_scale = fitted_popup_scale(START_W, START_H, dpi_scale, avail_w, avail_h);
                start_w_px = (START_W as f32 * start_scale).round() as i32;
                start_h_px = (START_H as f32 * start_scale).round() as i32;
                spot_scale =
                    fitted_popup_scale(SPOTLIGHT_W, SPOTLIGHT_H, dpi_scale, avail_w, avail_h);
                spot_w_px = (SPOTLIGHT_W as f32 * spot_scale).round() as i32;
                spot_h_px = (SPOTLIGHT_H as f32 * spot_scale).round() as i32;
                clip_scale =
                    fitted_popup_scale(CLIPBOARD_W, CLIPBOARD_H, dpi_scale, avail_w, avail_h);
                clip_w_px = (CLIPBOARD_W as f32 * clip_scale).round() as i32;
                clip_h_px = (CLIPBOARD_H as f32 * clip_scale).round() as i32;
                run_scale = fitted_popup_scale(RUN_W, RUN_H, dpi_scale, avail_w, avail_h);
                run_w_px = (RUN_W as f32 * run_scale).round() as i32;
                run_h_px = (RUN_H as f32 * run_scale).round() as i32;
                tray_w_px = (TRAY_W as f32 * dpi_scale).round() as i32;
                let (next_audio_scale, next_audio_w_px, next_audio_h_px) =
                    audio_popup_dimensions(mon.work, mon.bounds, &cfg, dpi_scale);
                audio_scale = next_audio_scale;
                audio_w_px = next_audio_w_px;
                audio_h_px = next_audio_h_px;
                settings_scale = settings_dimensions(dpi_scale, mon.work).0;
                clock_scale = fitted_popup_scale(CLOCK_W, CLOCK_H, dpi_scale, avail_w, avail_h);
                memo_dialog_scale =
                    fitted_popup_scale(MEMO_DIALOG_W, MEMO_DIALOG_H, dpi_scale, avail_w, avail_h);
                stats_scale = fitted_popup_scale(STATS_W, STATS_H, dpi_scale, avail_w, avail_h);
                clock_w_px = (CLOCK_W as f32 * clock_scale).round() as i32;
                clock_h_px = (CLOCK_H as f32 * clock_scale).round() as i32;
                memo_dialog_w_px = (MEMO_DIALOG_W as f32 * memo_dialog_scale).round() as i32;
                memo_dialog_h_px = (MEMO_DIALOG_H as f32 * memo_dialog_scale).round() as i32;
                stats_w_px = (STATS_W as f32 * stats_scale).round() as i32;
                stats_h_px = (STATS_H as f32 * stats_scale).round() as i32;
                (dock_origin_x, dock_origin_y, dock_w_px, dock_h_px) = reposition_dock_for_edge(
                    dock_hwnd,
                    &mut dock_view,
                    mon.bounds,
                    cfg.dock_position,
                    dpi_scale,
                );
                start_pop.close(start_hwnd, |v| v.visible = false);
                spot_pop.close(spot_hwnd, |v| v.visible = false);
                clip_pop.close(clip_hwnd, |v| v.visible = false);
                clip_pending_deactivate = false;
                clipboard_prev_fg = None;
                close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                close_tray_popup(&mut tray_pop, tray_hwnd);
                close_audio_popup(&mut audio_pop, audio_hwnd);
                clock_pop.close(clock_hwnd, |v| v.visible = false);
                memo_dlg_pop.close(memo_dlg_hwnd, |v| v.visible = false);
                close_stats_popup(&mut stats_pop, stats_hwnd);
                app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                close_stack_popup(&mut stack_pop, stack_hwnd);
                start_pop.view = None;
                spot_pop.view = None;
                clip_pop.view = None;
                run_pop.view = None;
                tray_pop.view = None;
                audio_pop.view = None;
                clock_pop.view = None;
                memo_dlg_pop.view = None;
                stats_pop.view = None;
                app_menu_pop.view = None;
                preview_pop.view = None;
                expose_pop.view = None;
                stack_pop.view = None;
                HIT_STATE.with(|h| {
                    let mut st = h.borrow_mut();
                    st.dpi_scale = dpi_scale;
                    st.settings_scale = settings_scale;
                    st.start_scale = start_scale;
                    st.spot_scale = spot_scale;
                    st.clip_scale = clip_scale;
                    st.run_scale = run_scale;
                    st.audio_scale = audio_scale;
                    st.clock_scale = clock_scale;
                    st.memo_dialog_scale = memo_dialog_scale;
                    st.stats_scale = stats_scale;
                    st.preview_scale = dpi_scale;
                    st.expose_scale = dpi_scale;
                    st.stack_scale = dpi_scale;
                });
                dock_suppressed_fullscreen = is_any_true_fullscreen_on_monitor(mon.bounds, &[]);
                last_dock_rgn = None;
            }};
        }
        macro_rules! screen_tool_ctx {
            () => {
                ScreenToolCtx {
                    gfx: &gfx,
                    cfg: &mut cfg,
                    hinst,
                    dock_hwnd,
                    screen_tool_hwnd: &mut screen_tool_hwnd,
                    screen_tool_overlay: &mut screen_tool_overlay,
                    ocr_tx: &ocr_tx,
                    ocr_gen: &mut ocr_gen,
                    awake_ctrl: &mut awake_ctrl,
                    shelf_store: &mut shelf_store,
                    island_view: &mut island_view,
                    active_notif: &mut active_notif,
                    pending_notifs: &mut pending_notifs,
                    resume_pending_notif: &mut resume_pending_notif,
                    force_island_render: &mut force_island_render,
                    audio_pop: &mut audio_pop,
                    audio_hwnd,
                    audio_dirty: &mut audio_dirty,
                    pending_manual_update_toast: &mut pending_manual_update_toast,
                    start_pop: &mut start_pop,
                    start_hwnd,
                    spot_pop: &mut spot_pop,
                    spot_hwnd,
                    clip_pop: &mut clip_pop,
                    clip_hwnd,
                    clip_pending_deactivate: &mut clip_pending_deactivate,
                    clipboard_prev_fg: &mut clipboard_prev_fg,
                    run_pop: &mut run_pop,
                    run_hwnd,
                    browse_generation: &mut browse_generation,
                    preview_pop: &mut preview_pop,
                    preview_hwnd,
                    preview_state: &mut preview_state,
                    expose_pop: &mut expose_pop,
                    expose_hwnd,
                    expose_state: &mut expose_state,
                    stack_pop: &mut stack_pop,
                    stack_hwnd,
                    clock_pop: &mut clock_pop,
                    clock_hwnd,
                    stats_pop: &mut stats_pop,
                    stats_hwnd,
                    tray_pop: &mut tray_pop,
                    tray_hwnd,
                    app_menu_pop: &mut app_menu_pop,
                    app_menu_hwnd,
                    settings_pop: &mut settings_pop,
                    settings_hwnd,
                    settings_visible: &mut settings_visible,
                    update_status: &mut update_status,
                    update_tx: &update_tx,
                    install_tx: &install_tx,
                    manual_update_toast: &mut manual_update_toast,
                    dock_view: &mut dock_view,
                    settings_dirty: &mut settings_dirty,
                    force_dock_render: &mut force_dock_render,
                }
            };
        }
        let drained: Vec<UiEvent> = EVENTS.with(|q| q.borrow_mut().drain(..).collect());
        for ev in drained {
            match ev {
                UiEvent::Quit => running = false,
                UiEvent::DockMouseMove(x, y, left_down) => {
                    if let Some((id, target_idx)) =
                        dock_view.on_mouse_move(x, y, left_down, &dock_items)
                    {
                        let reordered = reorder_pinned_in_memory(&mut pinned_apps, &id, target_idx);
                        if invalidate_scan_undo_after_manual_edit(reordered, &mut scan_undo_backup) {
                            settings_dirty = true;
                            let clamped = target_idx.min(pinned_apps.len().saturating_sub(1));
                            let _ = reorder_pinned_in_memory(&mut dock_items, &id, clamped);
                            last_dock_sig = dock_items_signature(&dock_items);
                            drag_dirty = true;
                        }
                    } else if drag_dirty && !left_down {
                        save_pinned_apps(&pinned_apps);
                        drag_dirty = false;
                    }
                    force_dock_render = true;
                }
                UiEvent::DockMouseLeave => {
                    dock_view.set_mouse(None);
                    force_dock_render = true;
                }
                UiEvent::DockMouseDown(x, y) => {
                    if dock_view.on_mouse_down(x, y, cfg.dock_position.is_vertical(), &dock_items) {
                        force_dock_render = true;
                    }
                }
                UiEvent::DockCaptureLost => {
                    dock_view.cancel_drag();
                    if drag_dirty {
                        save_pinned_apps(&pinned_apps);
                        drag_dirty = false;
                    }
                    force_dock_render = true;
                }
                UiEvent::DockMouseUp(x, y) => {
                    let (was_drag, click_act) = dock_view.on_mouse_up(x, y);
                    if was_drag {
                        if drag_dirty {
                            save_pinned_apps(&pinned_apps);
                            drag_dirty = false;
                        }
                        force_dock_render = true;
                    } else if let Some(act) = click_act {
                        match act {
                            DockAction::ToggleStartMenu => {
                                close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                toggle_start_menu(
                                    &mut start_pop,
                                    &mut spot_pop,
                                    &mut tray_pop,
                                    &mut audio_pop,
                                    &mut clock_pop,
                                    &mut stats_pop,
                                    &mut app_menu_pop,
                                    start_hwnd,
                                    spot_hwnd,
                                    tray_hwnd,
                                    audio_hwnd,
                                    clock_hwnd,
                                    stats_hwnd,
                                    app_menu_hwnd,
                                    mon.work,
                                    mon.bounds,
                                    (dock_origin_x, dock_origin_y),
                                    &dock_view,
                                    start_w_px,
                                    start_h_px,
                                    start_scale,
                                    dpi_scale,
                                    &gfx,
                                    &cfg,
                                    &mut catalog,
                                    &quick_controls,
                                    &mut last_qc_version,
                                    &mut last_start_update_pending,
                                    &mut last_start_update_poll,
                                    &mut overlay_opened_at,
                                );
                            }
                            DockAction::ToggleSpotlight => {
                                close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                                close_audio_popup(&mut audio_pop, audio_hwnd);
                                clock_pop.close(clock_hwnd, |v| v.visible = false);
                                close_stats_popup(&mut stats_pop, stats_hwnd);
                                app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                                overlay_opened_at = Instant::now();
                                let sx = safe_clamp(
                                    mon.bounds.left
                                        + (((mon.bounds.right - mon.bounds.left) - spot_w_px) / 2),
                                    mon.bounds.left + 8,
                                    mon.bounds.right - spot_w_px - 8,
                                );
                                let sy = safe_clamp(
                                    mon.bounds.top + (86.0 * dpi_scale) as i32,
                                    mon.bounds.top + 8,
                                    mon.bounds.bottom - spot_h_px - 8,
                                );
                                toggle_spotlight(
                                    &mut spot_pop,
                                    &mut start_pop,
                                    &mut tray_pop,
                                    spot_hwnd,
                                    start_hwnd,
                                    tray_hwnd,
                                    sx,
                                    sy,
                                    spot_w_px,
                                    spot_h_px,
                                    spot_scale,
                                    &gfx,
                                    &cfg,
                                    &mut catalog,
                                    collect_running_apps_for_spotlight(&dock_items),
                                );
                            }
                            DockAction::ToggleAudioPopup => {
                                if audio_pop.is_visible(|v| v.visible) {
                                    close_audio_popup(&mut audio_pop, audio_hwnd);
                                } else {
                                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                    close_stack_popup(&mut stack_pop, stack_hwnd);
                                    start_pop.close(start_hwnd, |v| v.visible = false);
                                    spot_pop.close(spot_hwnd, |v| v.visible = false);
                                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                                    close_tray_popup(&mut tray_pop, tray_hwnd);
                                    clock_pop.close(clock_hwnd, |v| v.visible = false);
                                    close_stats_popup(&mut stats_pop, stats_hwnd);
                                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                                    let was_none = audio_pop.view.is_none();
                                    if let Some(av) = audio_pop.get_or_init(|| {
                                        AudioPopupView::new(&gfx, audio_hwnd, audio_scale, cfg.acrylic_backdrop)
                                    }) {
                                        if was_none {
                                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                                        }
                                        av.refresh(&mut audio);
                                        av.reset_page();
                                        let now_awake = Instant::now();
                                        av.set_awake_badge(awake_ctrl.badge_label(now_awake));
                                        av.set_mic_usage(mic_usage.clone());
                                        av.set_battery_devices(
                                            battery_health,
                                            cached_connected_batteries.clone(),
                                        );
                                        av.set_connected_peripherals(
                                            cached_connected_peripherals.clone(),
                                        );
                                        if av.is_devices_tab() {
                                            stats_worker.request_sample_with(
                                                false, false, false, true,
                                            );
                                            last_stats_poll = Instant::now();
                                            prev_sample_battery_rate = true;
                                        }
                                        mic_mon.request_refresh();
                                        last_awake_badge_sync = now_awake;
                                        brightness.request_refresh();
                                        quick_controls.request_refresh();
                                        audio_state = audio.poll().0;
                                        last_audio_brightness = if brightness.supported() {
                                            brightness.percent()
                                        } else {
                                            None
                                        };
                                        monitors_ctrl.sync_internal_brightness(last_audio_brightness);
                                        monitors_ctrl.refresh();
                                        let qc_snap = quick_controls.snapshot();
                                        let (mon_ver, mon_snap) = monitors_ctrl.snapshot_with_version();
                                        last_monitors_version = mon_ver;
                                        last_qc_version = qc_snap.version;
                                        last_qc_poll = Instant::now();
                                        av.visible = true;
                                        overlay_opened_at = Instant::now();
                                        let anchor = dock_action_anchor_screen(
                                            (dock_origin_x, dock_origin_y),
                                            &dock_view,
                                            DockAction::ToggleAudioPopup,
                                            (x, y),
                                            dpi_scale,
                                        );
                                        let (ax, ay) = anchor_popup_to_dock(
                                            mon.work,
                                            mon.bounds,
                                            cfg.dock_position,
                                            cfg.dock_height,
                                            cfg.dock_bottom_gap,
                                            12.0,
                                            anchor,
                                            audio_w_px,
                                            audio_h_px,
                                            dpi_scale,
                                        );
                                        show_overlay(
                                            audio_hwnd,
                                            ax,
                                            ay,
                                            audio_w_px,
                                            audio_h_px,
                                            &cfg,
                                        );
                                        av.render(
                                            &gfx,
                                            &cfg,
                                            audio_state,
                                            last_audio_brightness,
                                            &qc_snap,
                                            &mon_snap,
                                        );
                                    }
                                }
                            }
                            DockAction::ToggleStatsPopup => {
                                if stats_pop.is_visible(|v| v.visible) {
                                    close_stats_popup(&mut stats_pop, stats_hwnd);
                                } else {
                                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                    close_stack_popup(&mut stack_pop, stack_hwnd);
                                    start_pop.close(start_hwnd, |v| v.visible = false);
                                    spot_pop.close(spot_hwnd, |v| v.visible = false);
                                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                                    close_tray_popup(&mut tray_pop, tray_hwnd);
                                    close_audio_popup(&mut audio_pop, audio_hwnd);
                                    clock_pop.close(clock_hwnd, |v| v.visible = false);
                                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                                    let was_none = stats_pop.view.is_none();
                                    if let Some(sv) = stats_pop.get_or_init(|| {
                                        StatsPopupView::new(&gfx, stats_hwnd, stats_scale, cfg.acrylic_backdrop)
                                    }) {
                                        if was_none {
                                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                                        }
                                        let on_monitor = sv.current_tab() == StatsTab::Monitor;
                                        sv.set_processes(stats_snap.top_memory_apps.clone());
                                        stats_worker.request_sample_with(
                                            true,
                                            on_monitor,
                                            on_monitor,
                                            on_monitor,
                                        );
                                        if sv.current_tab() == StatsTab::Storage
                                            && storage_snap.drives.is_empty()
                                        {
                                            storage_snap.drives = scan_drives();
                                        }
                                        sv.on_open();
                                        sv.visible = true;
                                        overlay_opened_at = Instant::now();
                                        let anchor = dock_action_anchor_screen(
                                            (dock_origin_x, dock_origin_y),
                                            &dock_view,
                                            DockAction::ToggleStatsPopup,
                                            (x, y),
                                            dpi_scale,
                                        );
                                        let (sx, sy) = anchor_popup_to_dock(
                                            mon.work,
                                            mon.bounds,
                                            cfg.dock_position,
                                            cfg.dock_height,
                                            cfg.dock_bottom_gap,
                                            12.0,
                                            anchor,
                                            stats_w_px,
                                            stats_h_px,
                                            dpi_scale,
                                        );
                                        show_overlay(
                                            stats_hwnd,
                                            sx,
                                            sy,
                                            stats_w_px,
                                            stats_h_px,
                                            &cfg,
                                        );
                                        sv.render(&cfg, &stats_snap, &battery_health, &storage_snap);
                                    }
                                }
                            }
                            DockAction::ToggleClockPopup => {
                                if clock_pop.is_visible(|v| v.visible) {
                                    clock_pop.close(clock_hwnd, |v| v.visible = false);
                                } else {
                                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                    close_stack_popup(&mut stack_pop, stack_hwnd);
                                    start_pop.close(start_hwnd, |v| v.visible = false);
                                    spot_pop.close(spot_hwnd, |v| v.visible = false);
                                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                                    close_tray_popup(&mut tray_pop, tray_hwnd);
                                    close_audio_popup(&mut audio_pop, audio_hwnd);
                                    close_stats_popup(&mut stats_pop, stats_hwnd);
                                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                                    let was_none = clock_pop.view.is_none();
                                    if let Some(cv) = clock_pop.get_or_init(|| {
                                        ClockPopupView::new(
                                            &gfx,
                                            clock_hwnd,
                                            clock_scale,
                                            cfg.acrylic_backdrop,
                                        )
                                    }) {
                                        if was_none {
                                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                                        }
                                        cv.reset_to_today();
                                        cv.visible = true;
                                        overlay_opened_at = Instant::now();
                                        let anchor = dock_action_anchor_screen(
                                            (dock_origin_x, dock_origin_y),
                                            &dock_view,
                                            DockAction::ToggleClockPopup,
                                            (x, y),
                                            dpi_scale,
                                        );
                                        let (cx, cy) = anchor_popup_to_dock(
                                            mon.work,
                                            mon.bounds,
                                            cfg.dock_position,
                                            cfg.dock_height,
                                            cfg.dock_bottom_gap,
                                            12.0,
                                            anchor,
                                            clock_w_px,
                                            clock_h_px,
                                            dpi_scale,
                                        );
                                        show_overlay(
                                            clock_hwnd,
                                            cx,
                                            cy,
                                            clock_w_px,
                                            clock_h_px,
                                            &cfg,
                                        );
                                        let is_active = unsafe {
                                            GetForegroundWindow() == clock_hwnd
                                                || GetFocus() == clock_hwnd
                                        };
                                        cv.set_window_active(is_active);
                                        cv.render(&cfg);
                                    }
                                }
                            }
                            DockAction::ToggleTrayPopup => {
                                if tray_pop.is_visible(|v| v.visible) {
                                    close_tray_popup(&mut tray_pop, tray_hwnd);
                                } else {
                                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                    close_stack_popup(&mut stack_pop, stack_hwnd);
                                    start_pop.close(start_hwnd, |v| v.visible = false);
                                    spot_pop.close(spot_hwnd, |v| v.visible = false);
                                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                                    close_audio_popup(&mut audio_pop, audio_hwnd);
                                    clock_pop.close(clock_hwnd, |v| v.visible = false);
                                    close_stats_popup(&mut stats_pop, stats_hwnd);
                                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                                    let was_none = tray_pop.view.is_none();
                                    if let Some(tv) = tray_pop.get_or_init(|| {
                                        TrayPopupView::new(&gfx, tray_hwnd, dpi_scale, cfg.acrylic_backdrop)
                                    }) {
                                        if was_none {
                                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                                        }
                                        tv.refresh();
                                        tv.visible = true;
                                        overlay_opened_at = Instant::now();
                                        show_sized_tray_popup(
                                            tray_hwnd,
                                            tv,
                                            mon.work,
                                            mon.bounds,
                                            (dock_origin_x, dock_origin_y),
                                            &dock_view,
                                            &cfg,
                                            dpi_scale,
                                            tray_w_px,
                                        );
                                        tv.render(&gfx, &cfg);
                                    }
                                }
                            }
                            DockAction::TriggerAppUpdate => {
                                trigger_app_update(
                                    &cfg,
                                    &mut update_status,
                                    &update_tx,
                                    &install_tx,
                                    &mut manual_update_toast,
                                    &mut island_view,
                                    &mut dock_view,
                                    &mut settings_dirty,
                                    &mut force_island_render,
                                    &mut force_dock_render,
                                    false,
                                );
                            }
                            DockAction::MediaPrevious => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::Previous);
                                force_dock_render = true;
                            }
                            DockAction::MediaTogglePlayPause => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::TogglePlayPause);
                                force_dock_render = true;
                            }
                            DockAction::MediaNext => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::Next);
                                force_dock_render = true;
                            }
                            DockAction::OpenMediaWidget => {
                                if cfg.widget_media.on_dock() {
                                    dock_view.trigger_droplet_pulse(&cfg);
                                    force_dock_render = true;
                                    if dynamic_island_effectively_visible(
                                        &cfg,
                                        suppressed_fullscreen,
                                    ) {
                                        island_view.sync_module_visibility(&cfg);
                                        if island_view.expand_to_media() {
                                            force_island_render = true;
                                        }
                                    } else {
                                        route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::TogglePlayPause);
                                    }
                                }
                            }
                            DockAction::OpenWeatherWidget => {
                                if cfg.widget_weather.on_dock() {
                                    dock_view.trigger_droplet_pulse(&cfg);
                                    force_dock_render = true;
                                    if dynamic_island_effectively_visible(
                                        &cfg,
                                        suppressed_fullscreen,
                                    ) {
                                        island_view.sync_module_visibility(&cfg);
                                        if island_view.expand_to_weather() {
                                            force_island_render = true;
                                        }
                                    } else {
                                        weather_svc.request_refresh();
                                    }
                                }
                            }
                            DockAction::OpenStockWidget => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                force_dock_render = true;
                                if dynamic_island_effectively_visible(&cfg, suppressed_fullscreen) {
                                    if island_view.expand_to_stock() {
                                        force_island_render = true;
                                    }
                                } else {
                                    last_stock_sync = Instant::now() - Duration::from_secs(30);
                                }
                            }
                            DockAction::OpenAiWidget => {
                                if cfg.widget_ai.on_dock() {
                                    dock_view.trigger_droplet_pulse(&cfg);
                                    force_dock_render = true;
                                    if dynamic_island_effectively_visible(
                                        &cfg,
                                        suppressed_fullscreen,
                                    ) {
                                        island_view.sync_module_visibility(&cfg);
                                        if island_view.expand_to_ai() {
                                            force_island_render = true;
                                        }
                                    } else {
                                        for provider in AiProvider::ALL {
                                            ai_mgr.request_refresh(provider);
                                        }
                                    }
                                }
                            }
                            DockAction::OpenTimerWidget => {
                                if cfg.widget_timer.on_dock() {
                                    dock_view.trigger_droplet_pulse(&cfg);
                                    force_dock_render = true;
                                    if dynamic_island_effectively_visible(
                                        &cfg,
                                        suppressed_fullscreen,
                                    ) {
                                        island_view.sync_module_visibility(&cfg);
                                        if island_view.expand_to_timer() {
                                            force_island_render = true;
                                        }
                                    } else {
                                        island_view.timer_toggle();
                                    }
                                }
                            }
                            DockAction::ToggleTimerWidget => {
                                if cfg.widget_timer.on_dock() {
                                    dock_view.trigger_droplet_pulse(&cfg);
                                    island_view.timer_toggle();
                                    force_dock_render = true;
                                    force_island_render = true;
                                }
                            }
                            DockAction::OpenShelfWidget => {
                                if cfg.widget_shelf.on_dock() {
                                    dock_view.trigger_droplet_pulse(&cfg);
                                    force_dock_render = true;
                                    if dynamic_island_effectively_visible(
                                        &cfg,
                                        suppressed_fullscreen,
                                    ) {
                                        island_view.sync_module_visibility(&cfg);
                                        if island_view.expand_to_shelf() {
                                            force_island_render = true;
                                        }
                                    } else if let Some(top_id) =
                                        shelf_store.items().first().map(|item| item.id)
                                    {
                                        let _ = shelf_store.copy_item_to_clipboard(top_id);
                                    }
                                }
                            }
                            DockAction::CycleAwakeWidget => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                cycle_awake(
                                    &mut awake_ctrl,
                                    &cfg,
                                    &mut island_view,
                                    &mut active_notif,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                    &mut force_island_render,
                                    &mut audio_pop,
                                    &mut audio_dirty,
                                );
                                last_awake_badge_sync = Instant::now();
                                force_dock_render = true;
                                force_island_render = true;
                            }
                            DockAction::ToggleDndWidget => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                toggle_dnd(
                                    &mut cfg,
                                    &mut island_view,
                                    &mut active_notif,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                    &mut pending_manual_update_toast,
                                    &mut force_island_render,
                                    &audio_pop,
                                    &mut audio_dirty,
                                );
                                force_dock_render = true;
                            }
                            DockAction::StartColorPicker => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                start_screen_tool(
                                    ScreenToolMode::ColorPicker,
                                    false,
                                    &mut screen_tool_ctx!(),
                                );
                            }
                            DockAction::StartRegionSnip => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                start_screen_tool(
                                    ScreenToolMode::RegionSnip,
                                    false,
                                    &mut screen_tool_ctx!(),
                                );
                            }
                            DockAction::StartTextExtract => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                start_screen_tool(
                                    ScreenToolMode::TextExtract,
                                    false,
                                    &mut screen_tool_ctx!(),
                                );
                            }
                            DockAction::AdjustVolume(delta) => {
                                audio.set_volume(audio_state.volume + delta as f32 / 100.0);
                                audio_state = audio.poll().0;
                                requeue_interrupted_notification(
                                    island_view.has_notification_toast(),
                                    &mut active_notif,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                );
                                island_view.post_volume_hud(audio_state);
                                force_dock_render = true;
                                force_island_render = true;
                            }
                            DockAction::OpenRecycleBin => {
                                dock_view.trigger_droplet_pulse(&cfg);
                                force_dock_render = true;
                                launch_target(RECYCLE_BIN_SHELL);
                            }
                            DockAction::ActivateApp(idx) => {
                                close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                if let Some(item) = dock_items.get(idx).cloned() {
                                    let live_windows = build_preview_windows(&item);
                                    let expose_already_open_for_app = expose_pop
                                        .is_visible(|h| h.visible)
                                        && expose_state.shown_app_id.as_deref()
                                            == Some(item.id.as_str());
                                    let suppressed_reopen = should_suppress_expose_reopen(
                                        &item.id,
                                        expose_state.last_closed_app_id.as_deref(),
                                        expose_state.last_closed_at,
                                        Instant::now(),
                                    );
                                    if cfg.dock_click_expose_enabled && live_windows.len() >= 2 {
                                        if expose_already_open_for_app || suppressed_reopen {
                                            close_expose_popup(
                                                &mut expose_pop,
                                                expose_hwnd,
                                                &mut expose_state,
                                                false,
                                            );
                                            dock_view.trigger_droplet_pulse(&cfg);
                                            force_dock_render = true;
                                        } else {
                                            close_stack_popup(&mut stack_pop, stack_hwnd);
                                            start_pop.close(start_hwnd, |v| v.visible = false);
                                            spot_pop.close(spot_hwnd, |v| v.visible = false);
                                            clip_pop.close(clip_hwnd, |v| v.visible = false);
                                            clip_pending_deactivate = false;
                                            clipboard_prev_fg = None;
                                            close_run_popup(
                                                &mut run_pop,
                                                run_hwnd,
                                                &mut browse_generation,
                                            );
                                            close_tray_popup(&mut tray_pop, tray_hwnd);
                                            close_audio_popup(&mut audio_pop, audio_hwnd);
                                            clock_pop.close(clock_hwnd, |v| v.visible = false);
                                            close_stats_popup(&mut stats_pop, stats_hwnd);
                                            app_menu_pop
                                                .close(app_menu_hwnd, |v| v.visible = false);
                                            if settings_visible {
                                                release_settings_capture(settings_hwnd);
                                                settings_pop.close(settings_hwnd, |v| {
                                                    v.on_mouse_leave();
                                                    v.surface.release_refract_snap();
                                                });
                                                settings_visible = false;
                                            }
                                            close_alt_tab_overlay(
                                                &mut alt_tab_pop,
                                                alt_tab_hwnd,
                                                &mut alt_tab_open,
                                                &mut force_alt_tab_render,
                                                &mut alt_tab_gen,
                                                &mut alt_tab_capture_cancel,
                                                win_key_hook.as_ref(),
                                            );
                                            let anchor = dock_action_anchor_screen(
                                                (dock_origin_x, dock_origin_y),
                                                &dock_view,
                                                DockAction::ActivateApp(idx),
                                                (x, y),
                                                dpi_scale,
                                            );
                                            dock_badges.clear_for_item(&item);
                                            sync_dock_badges(
                                                &mut dock_view,
                                                dock_badges.counts(),
                                                cfg.dock_badges_enabled,
                                            );
                                            dock_view.trigger_droplet_pulse(&cfg);
                                            force_dock_render = true;
                                            overlay_opened_at = Instant::now();
                                            show_or_update_expose_popup(
                                                &mut expose_pop,
                                                expose_hwnd,
                                                &mut expose_state,
                                                &item,
                                                live_windows,
                                                anchor,
                                                mon.work,
                                                mon.bounds,
                                                dpi_scale,
                                                &gfx,
                                                &cfg,
                                                true,
                                            );
                                        }
                                    } else {
                                        close_expose_popup(
                                            &mut expose_pop,
                                            expose_hwnd,
                                            &mut expose_state,
                                            false,
                                        );
                                        dock_badges.clear_for_item(&item);
                                        sync_dock_badges(
                                            &mut dock_view,
                                            dock_badges.counts(),
                                            cfg.dock_badges_enabled,
                                        );
                                        dock_view.trigger_droplet_pulse(&cfg);
                                        if should_trigger_launch_anim(&item) {
                                            dock_view.trigger_launch_anim(idx, &dock_items, &cfg);
                                        }
                                        force_dock_render = true;
                                        activate_or_launch(&item);
                                    }
                                }
                            }
                            DockAction::ToggleStack(idx) => {
                                let Some(stack) = cfg.dock_stacks.get(idx).cloned() else {
                                    continue;
                                };
                                if stack_pop.is_visible(|h| {
                                    h.visible && h.view.stack_id() == Some(stack.id.as_str())
                                }) {
                                    close_stack_popup(&mut stack_pop, stack_hwnd);
                                } else {
                                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                    start_pop.close(start_hwnd, |v| v.visible = false);
                                    spot_pop.close(spot_hwnd, |v| v.visible = false);
                                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                                    close_tray_popup(&mut tray_pop, tray_hwnd);
                                    close_audio_popup(&mut audio_pop, audio_hwnd);
                                    clock_pop.close(clock_hwnd, |v| v.visible = false);
                                    close_stats_popup(&mut stats_pop, stats_hwnd);
                                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                                    let was_none = stack_pop.view.is_none();
                                    if let Some(sh) = stack_pop.get_or_init(|| {
                                        StackPopupHost::new(&gfx, stack_hwnd, dpi_scale)
                                    }) {
                                        if was_none {
                                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                                        }
                                        sh.anchor_stack_idx = idx;
                                        sh.last_anchor_center = (
                                            dock_origin_x + (x * dpi_scale).round() as i32,
                                            dock_origin_y + (y * dpi_scale).round() as i32,
                                        );
                                        sh.view.open_folder(
                                            stack.id,
                                            stack.name,
                                            PathBuf::from(&stack.path),
                                        );
                                        sh.view.set_stack_appearance(stack.icon, stack.color);
                                        sh.visible = true;
                                        dock_view.trigger_droplet_pulse(&cfg);
                                        force_dock_render = true;
                                        overlay_opened_at = Instant::now();
                                        position_stack_popup(
                                            stack_hwnd,
                                            sh,
                                            mon.work,
                                            mon.bounds,
                                            (dock_origin_x, dock_origin_y),
                                            &dock_view,
                                            dpi_scale,
                                            &cfg,
                                            true,
                                        );
                                        sh.render_now(&gfx, &cfg, 0.0);
                                    }
                                }
                            }
                        }
                    }
                }
                UiEvent::DockRightClick(x, y) => match dock_view.click(x, y) {
                    Some(DockAction::ToggleAudioPopup) => {
                        audio.toggle_mute();
                        audio_state = audio.poll().0;
                        requeue_interrupted_notification(
                            island_view.has_notification_toast(),
                            &mut active_notif,
                            &mut pending_notifs,
                            &mut resume_pending_notif,
                        );
                        island_view.post_volume_hud(audio_state);
                        force_dock_render = true;
                        force_island_render = true;
                    }
                    Some(DockAction::ActivateApp(idx)) => {
                        if let Some(item) = dock_items.get(idx).cloned() {
                            close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                            close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                            close_stack_popup(&mut stack_pop, stack_hwnd);
                            start_pop.close(start_hwnd, |v| v.visible = false);
                            spot_pop.close(spot_hwnd, |v| v.visible = false);
                            close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                            close_tray_popup(&mut tray_pop, tray_hwnd);
                            close_audio_popup(&mut audio_pop, audio_hwnd);
                            clock_pop.close(clock_hwnd, |v| v.visible = false);
                            close_stats_popup(&mut stats_pop, stats_hwnd);
                            let was_none = app_menu_pop.view.is_none();
                            if let Some(amv) = app_menu_pop.get_or_init(|| {
                                AppMenuPopupView::new(
                                    &gfx,
                                    app_menu_hwnd,
                                    dpi_scale,
                                    cfg.acrylic_backdrop,
                                )
                            }) {
                                if was_none {
                                    sync_all_popup_backdrops(&cfg, &popup_hwnds);
                                }
                                let is_start_pinned = catalog.is_start_pinned(&item);
                                amv.open_for(&gfx, item, is_start_pinned);
                                app_menu_pending_deactivate = false;
                                overlay_opened_at = Instant::now();
                                show_sized_app_menu_popup(
                                    app_menu_hwnd,
                                    amv,
                                    mon.work,
                                    mon.bounds,
                                    (dock_origin_x, dock_origin_y),
                                    &dock_view,
                                    idx,
                                    (x, y),
                                    &cfg,
                                    dpi_scale,
                                );
                                amv.render(&cfg);
                            }
                        }
                    }
                    Some(
                        DockAction::ToggleStatsPopup
                        | DockAction::ToggleClockPopup
                        | DockAction::ToggleStartMenu
                        | DockAction::ToggleSpotlight
                        | DockAction::ToggleTrayPopup
                        | DockAction::OpenRecycleBin
                        | DockAction::ToggleDndWidget
                        | DockAction::StartColorPicker
                        | DockAction::StartRegionSnip
                        | DockAction::StartTextExtract,
                    ) => {
                        island_view.expanded = false;
                        force_island_render = true;
                        push_event(UiEvent::OpenSettingsWidgets(
                            WidgetsScrollTarget::DockElements,
                        ));
                    }
                    Some(
                        DockAction::MediaPrevious
                        | DockAction::MediaTogglePlayPause
                        | DockAction::MediaNext
                        | DockAction::OpenMediaWidget
                        | DockAction::OpenWeatherWidget
                        | DockAction::OpenStockWidget
                        | DockAction::OpenAiWidget
                        | DockAction::OpenTimerWidget
                        | DockAction::ToggleTimerWidget
                        | DockAction::OpenShelfWidget
                        | DockAction::CycleAwakeWidget,
                    ) => {
                        island_view.expanded = false;
                        force_island_render = true;
                        push_event(UiEvent::OpenSettingsWidgets(WidgetsScrollTarget::Top));
                    }
                    None => {
                        island_view.expanded = false;
                        force_island_render = true;
                        push_event(UiEvent::OpenSettingsWindow);
                    }
                    _ => {}
                },
                UiEvent::DockWheel(x, y, delta) => {
                    if let Some(DockAction::AdjustVolume(step)) = dock_view.wheel(x, y, delta) {
                        audio.set_volume(audio_state.volume + step as f32 / 100.0);
                        audio_state = audio.poll().0;
                        requeue_interrupted_notification(
                            island_view.has_notification_toast(),
                            &mut active_notif,
                            &mut pending_notifs,
                            &mut resume_pending_notif,
                        );
                        island_view.post_volume_hud(audio_state);
                        force_dock_render = true;
                        force_island_render = true;
                    }
                }
                UiEvent::IslandMouseMove(x, y) => {
                    island_view.set_mouse(Some((x, y)));
                    while let Some(act) = island_view.take_pending_media_action() {
                        match act {
                            IslandAction::SetVolume(v) => {
                                audio.set_volume(v);
                                if folder_ready {
                                    folder_player.set_volume(v);
                                }
                                audio_state = audio.poll().0;
                                force_dock_render = true;
                            }
                            IslandAction::MediaSeek(sec) => {
                                route_media_command(
                                    &folder_player,
                                    &media_svc,
                                    folder_ready,
                                    light_online,
                                    MediaCommand::SeekSeconds(sec),
                                );
                            }
                            _ => {}
                        }
                    }
                    if let Some((down_x, down_y, start_x, start_y, moved)) = island_drag.as_mut() {
                        let mut pt = POINT::default();
                        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                            if !*moved
                                && (pt.x - *down_x).abs() + (pt.y - *down_y).abs() > 6
                            {
                                *moved = true;
                            }
                            if *moved {
                                island_x = (*start_x + pt.x - *down_x).clamp(
                                    mon.bounds.left + 4,
                                    mon.bounds.right - island_w_px as i32 - 4,
                                );
                                island_y = (*start_y + pt.y - *down_y).clamp(
                                    mon.bounds.top + 4,
                                    mon.bounds.bottom - island_h_px as i32 - 4,
                                );
                                unsafe {
                                    let _ = SetWindowPos(
                                        island_hwnd,
                                        HWND_TOPMOST,
                                        island_x,
                                        island_y,
                                        0,
                                        0,
                                        SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                                    );
                                }
                            }
                        }
                    }
                    force_island_render = true;
                }
                UiEvent::IslandMouseLeave => {
                    island_view.set_mouse(None);
                    force_island_render = true;
                }
                UiEvent::IslandMouseDown(x, y) => {
                    if island_view.handle_mouse_down(x, y) {
                        unsafe {
                            SetCapture(island_hwnd);
                        }
                        force_island_render = true;
                    } else if island_view.is_window_drag_zone(x, y) {
                        // 仅在展开/弹窗状态按住顶部标题栏时允许拖动定位。
                        let mut pt = POINT::default();
                        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                            island_drag = Some((pt.x, pt.y, island_x, island_y, false));
                        }
                    }
                }
                UiEvent::IslandCaptureLost => {
                    island_drag = None;
                    island_view.cancel_pointer_drag();
                    sync_island_slider_capture(island_hwnd, island_view.is_slider_dragging());
                    force_island_render = true;
                }
                UiEvent::IslandWheel(delta) => {
                    let had_detailed_battery =
                        dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
                            && island_view.expanded
                            && matches!(
                                island_view.current_page(),
                                IslandPage::Stats | IslandPage::Battery
                            );
                    if island_view.on_wheel(delta) {
                        if !island_view.expanded {
                            match island_view.current_page() {
                                IslandPage::Hub | IslandPage::ScreenTime => {
                                    last_screentime_query = None;
                                }
                                IslandPage::Stats => {
                                    stats_worker.request_sample(false, false);
                                }
                                IslandPage::Battery => {
                                    stats_worker.request_battery_basic();
                                }
                                _ => {}
                            }
                        }
                        let is_detailed_battery_now =
                            (dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
                                && island_view.expanded
                                && matches!(
                                    island_view.current_page(),
                                    IslandPage::Stats | IslandPage::Battery
                                ))
                                || stats_pop.as_mut().is_some_and(|v| {
                                    v.visible && v.current_tab() == StatsTab::Monitor
                                })
                                || audio_pop.is_visible(|v| v.visible && v.is_devices_tab());
                        if had_detailed_battery && !is_detailed_battery_now {
                            stats_worker.cancel_battery_rate_request();
                            prev_sample_battery_rate = false;
                        }
                        force_island_render = true;
                    }
                }
                UiEvent::OutsideClick => {
                    // 点击本程序窗口之外的任意位置：收起所有弹窗并收回展开的灵动岛。
                    let mut changed = false;
                    if settings_visible {
                        release_settings_capture(settings_hwnd);
                        settings_pop.close(settings_hwnd, |v| {
                            v.on_mouse_leave();
                            v.surface.release_refract_snap();
                        });
                        settings_visible = false;
                        changed = true;
                    }
                    if start_pop.is_visible(|v| v.visible) {
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        changed = true;
                    }
                    if spot_pop.is_visible(|v| v.visible) {
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        changed = true;
                    }
                    if clip_pop.is_visible(|v| v.visible) {
                        clip_pop.close(clip_hwnd, |v| v.visible = false);
                        clip_pending_deactivate = false;
                        clipboard_prev_fg = None;
                        changed = true;
                    }
                    if run_pop.is_visible(|v| v.visible) {
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        changed = true;
                    }
                    if tray_pop.is_visible(|v| v.visible) {
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        changed = true;
                    }
                    if audio_pop.is_visible(|v| v.visible) {
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                        changed = true;
                    }
                    if clock_pop.is_visible(|v| v.visible) {
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        changed = true;
                    }
                    if memo_dlg_pop.is_visible(|v| v.visible) {
                        memo_dlg_pop.close(memo_dlg_hwnd, |v| v.visible = false);
                        changed = true;
                    }
                    if stats_pop.is_visible(|v| v.visible) {
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                        changed = true;
                    }
                    if app_menu_pop.is_visible(|v| v.visible) {
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                        changed = true;
                    }
                    if preview_pop.is_visible(|v| v.visible) {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        changed = true;
                    }
                    if expose_pop.is_visible(|v| v.visible) {
                        close_expose_popup(
                            &mut expose_pop,
                            expose_hwnd,
                            &mut expose_state,
                            false,
                        );
                        changed = true;
                    }
                    if stack_pop.is_visible(|v| v.visible) {
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        changed = true;
                    }
                    if island_view.is_custom_modal_open() {
                        island_view.close_custom_modal();
                        changed = true;
                    }
                    if island_view.expanded {
                        island_view.expanded = false;
                        island_view.close_weather_search();
                        island_view.close_web_search();
                        island_view.close_ticker_input();
                        set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
                        HIT_STATE.with(|h| h.borrow_mut().island_keyboard_input_active = false);
                        force_island_render = true;
                        changed = true;
                    }
                    if changed {
                        force_dock_render = true;
                    }
                }
                UiEvent::ClipboardUpdated => {
                    if shelf_store.capture_from_clipboard() {
                        force_island_render = true;
                        if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::IslandClick(x, y) => {
                    if island_drag
                        .take()
                        .is_some_and(|(_, _, _, _, moved)| moved)
                    {
                        cfg.island_offset_x = Some(island_x);
                        cfg.island_offset_y = Some(island_y);
                        cfg.save();
                        force_island_render = true;
                        continue;
                    }
                    if island_view.handle_mouse_up(x, y) {
                        sync_island_slider_capture(island_hwnd, island_view.is_slider_dragging());
                        while let Some(act) = island_view.take_pending_media_action() {
                            match act {
                                IslandAction::SetVolume(v) => {
                                    audio.set_volume(v);
                                    if folder_ready {
                                        folder_player.set_volume(v);
                                    }
                                    audio_state = audio.poll().0;
                                    force_dock_render = true;
                                }
                                IslandAction::MediaSeek(sec) => {
                                    route_media_command(
                                        &folder_player,
                                        &media_svc,
                                        folder_ready,
                                        light_online,
                                        MediaCommand::SeekSeconds(sec),
                                    );
                                }
                                _ => {}
                            }
                        }
                        force_island_render = true;
                    } else {
                        let had_detailed_battery =
                            dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
                                && island_view.expanded
                                && matches!(
                                    island_view.current_page(),
                                    IslandPage::Stats | IslandPage::Battery
                                );
                        if let Some(act) = island_view.handle_click(x, y) {
                            match act {
                                IslandAction::ToggleExpand => {
                                    island_view.expanded = !island_view.expanded;
                                    if island_view.expanded {
                                        match island_view.current_page() {
                                            IslandPage::Hub => {
                                                last_screentime_query = None;
                                                stats_worker.request_battery_basic();
                                            }
                                            IslandPage::ScreenTime => {
                                                last_screentime_query = None;
                                            }
                                            IslandPage::Stats => {
                                                stats_worker.request_sample_with(
                                                    true, true, false, true,
                                                );
                                                last_stats_poll = Instant::now();
                                                prev_sample_battery_rate = true;
                                            }
                                            IslandPage::Battery => {
                                                stats_worker.request_sample_with(
                                                    false, false, false, true,
                                                );
                                                last_stats_poll = Instant::now();
                                                prev_sample_battery_rate = true;
                                            }
                                            IslandPage::Ai => {
                                                ai_analytics.request_refresh();
                                                last_ai_analytics_poll = Some(Instant::now());
                                                last_ai_analytics_query = None;
                                            }
                                            _ => {}
                                        }
                                    } else {
                                        ai_analytics.cancel_pending();
                                        last_ai_analytics_poll = None;
                                    }
                                }
                                IslandAction::OpenAppSettings => {
                                    ai_analytics.cancel_pending();
                                    last_ai_analytics_poll = None;
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    weather_svc.clear_search();
                                    last_weather_search_version = u64::MAX;
                                    push_event(UiEvent::OpenSettingsWindow);
                                }
                                IslandAction::OpenIslandHubSettings => {
                                    ai_analytics.cancel_pending();
                                    last_ai_analytics_poll = None;
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    weather_svc.clear_search();
                                    last_weather_search_version = u64::MAX;
                                    push_event(UiEvent::OpenSettingsWidgets(
                                        WidgetsScrollTarget::IslandHubModules,
                                    ));
                                }
                                IslandAction::SelectPage(i) => {
                                    let was_ai = island_view.current_page() == IslandPage::Ai;
                                    island_view.select_page(i);
                                    match island_view.current_page() {
                                        IslandPage::Stats => {
                                            stats_worker.request_sample_with(
                                                true, true, false, true,
                                            );
                                            last_stats_poll = Instant::now();
                                            prev_sample_battery_rate = true;
                                        }
                                        IslandPage::Battery => {
                                            stats_worker.request_sample_with(
                                                false, false, false, true,
                                            );
                                            last_stats_poll = Instant::now();
                                            prev_sample_battery_rate = true;
                                        }
                                        IslandPage::Hub | IslandPage::ScreenTime => {
                                            last_screentime_query = None;
                                        }
                                        IslandPage::Ai => {
                                            ai_analytics.request_refresh();
                                            last_ai_analytics_poll = Some(Instant::now());
                                            last_ai_analytics_query = None;
                                        }
                                        _ => {}
                                    }
                                    if was_ai && island_view.current_page() != IslandPage::Ai {
                                        ai_analytics.cancel_pending();
                                        last_ai_analytics_poll = None;
                                    }
                                }
                            IslandAction::MediaToggle => {
                                route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::TogglePlayPause);
                            }
                            IslandAction::MediaPrev => route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::Previous),
                            IslandAction::MediaNext => route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::Next),
                            IslandAction::MediaSeek(sec) => {
                                route_media_command(&folder_player, &media_svc, folder_ready, light_online, MediaCommand::SeekSeconds(sec));
                            }
                            IslandAction::MediaToggleRepeat => {
                                folder_player.toggle_repeat();
                            }
                            IslandAction::MediaSelectTrack(idx) => {
                                folder_player.play_index(idx);
                            }
                            IslandAction::ToggleMute => {
                                audio.toggle_mute();
                                audio_state = audio.poll().0;
                                force_dock_render = true;
                            }
                            IslandAction::ToggleMicMute => {
                                let next_muted = audio.toggle_mic_mute_state();
                                audio_state = audio.poll().0;
                                mic_usage.muted = next_muted;
                                island_view.set_mic_usage(mic_usage.clone());
                                requeue_interrupted_notification(
                                    island_view.has_notification_toast(),
                                    &mut active_notif,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                );
                                island_view.post_mic_hud(
                                    mic_usage.app_name.as_deref(),
                                    next_muted,
                                    true,
                                );
                                mic_mon.request_refresh();
                                if let Some(av) = audio_pop.as_mut() {
                                    av.set_mic_usage(mic_usage.clone());
                                    if av.visible {
                                        audio_dirty = true;
                                    }
                                }
                            }
                            IslandAction::SetVolume(v) => {
                                audio.set_volume(v);
                                if folder_ready {
                                    folder_player.set_volume(v);
                                }
                                audio_state = audio.poll().0;
                                force_dock_render = true;
                            }
                            IslandAction::RefreshAudioOutputs => {
                                let outputs = audio.list_devices(false);
                                island_view.set_audio_outputs(outputs);
                            }
                            IslandAction::SelectAudioOutput(dev_id) => {
                                let switched = audio.set_default_device(&dev_id);
                                let outputs = audio.list_devices(false);
                                island_view.set_audio_outputs(outputs);
                                audio_state = audio.poll().0;
                                force_dock_render = true;
                                if audio_pop.is_visible(|v| v.visible) {
                                    if let Some(av) = audio_pop.as_mut() {
                                        av.refresh(&mut audio);
                                    }
                                    audio_dirty = true;
                                }
                                if !switched && island_hud_allowed(&cfg) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    island_view.post_toast(
                                        "Audio Output".into(),
                                        "Could not switch output device".into(),
                                        2400,
                                    );
                                }
                            }
                            IslandAction::SelectAiAccount(prov, id) => {
                                AiAccountStore::set_active_slot(prov, &id);
                                island_view.refresh_ai_accounts_cache();
                                ai_mgr.request_refresh(prov);
                            }
                            IslandAction::RemoveAiAccount(prov, id) => {
                                AiAccountStore::remove_slot(prov, &id);
                                island_view.refresh_ai_accounts_cache();
                                ai_mgr.request_refresh(prov);
                            }
                            IslandAction::AddAiAccount(prov) => {
                                if let Some(slot) = AiAccountStore::create_slot(prov) {
                                    island_view.refresh_ai_accounts_cache();
                                    DynamicIslandView::trigger_ai_signin(prov, slot, auth_tx.clone());
                                } else {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    island_view.post_toast(
                                        "Account limit reached".into(),
                                        format!(
                                            "Up to {} accounts per provider",
                                            MAX_SLOTS_PER_PROVIDER
                                        ),
                                        2600,
                                    );
                                }
                            }
                            IslandAction::SignInAiAccount(prov, slot) => {
                                island_view.refresh_ai_accounts_cache();
                                DynamicIslandView::trigger_ai_signin(prov, slot, auth_tx.clone());
                            }
                            IslandAction::ToggleAiBlur => {
                                ai_blur_enabled = AiAccountStore::toggle_blur();
                                island_view.refresh_ai_accounts_cache();
                                settings_dirty = true;
                            }
                            IslandAction::RefreshAi(_prov) => {
                                for api_prov in crate::ai::api_key::ApiKeyStore::configured_providers() {
                                    api_key_mgr.request_refresh(api_prov);
                                }
                                if let Some(chat_cfg) = derive_chat_config_from_configured_key() {
                                    let snap = chat_mgr.configure_now(chat_cfg);
                                    island_view.sync_ai_chat(&snap);
                                }
                                island_view.refresh_ai_accounts_cache();
                                for p in AiProvider::ALL {
                                    ai_mgr.request_refresh(p);
                                }
                                ai_analytics.request_refresh();
                                last_ai_analytics_poll = Some(Instant::now());
                            }
                            IslandAction::OpenAiDashboard(prov) => {
                                DynamicIslandView::open_ai_dashboard(prov);
                            }
                            IslandAction::EnableScreenTime => {
                                if !cfg.screen_time_enabled {
                                    cfg.screen_time_enabled = true;
                                    cfg.save();
                                    screen_time.set_enabled(true);
                                    last_screentime_query = None;
                                    settings_dirty = true;
                                }
                            }
                            IslandAction::TimerToggle => {
                                island_view.timer_toggle();
                                requeue_interrupted_notification(
                                    island_view.has_any_toast() && !island_view.has_notification_toast(),
                                    &mut active_notif,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                );
                                if cfg.widget_timer.on_dock() {
                                    force_dock_render = true;
                                }
                            }
                            IslandAction::TimerReset => {
                                island_view.timer_reset();
                                if cfg.widget_timer.on_dock() {
                                    force_dock_render = true;
                                }
                            }
                            IslandAction::TimerSetPreset(mins) => {
                                island_view.timer_set_preset(mins);
                                if cfg.widget_timer.on_dock() {
                                    force_dock_render = true;
                                }
                            }
                            IslandAction::RefreshWeather => {
                                weather_svc.request_refresh();
                            }
                            IslandAction::SetWeatherFahrenheit(use_f) => {
                                if cfg.weather_use_fahrenheit != use_f {
                                    cfg.weather_use_fahrenheit = use_f;
                                    cfg.save();
                                    if cfg.widget_weather.on_dock() {
                                        force_dock_render = true;
                                    }
                                }
                            }
                            IslandAction::OpenSystemMonitor => {
                                if !stats_pop.is_visible(|v| v.visible) {
                                    push_event(UiEvent::HotkeySystemMonitor);
                                }
                            }
                            IslandAction::SubmitConvertBatch(req) => {
                                file_converter.submit_batch(req);
                                last_converter_version = file_converter.version();
                                island_view.set_converter_batch(file_converter.snapshot_batch());
                            }
                            IslandAction::ClearConvertBatch => {
                                file_converter.clear_batch();
                                last_converter_version = file_converter.version();
                                island_view.set_converter_batch(file_converter.snapshot_batch());
                            }
                            IslandAction::BrowseConvertFiles => {
                                spawn_convert_files_picker(island_hwnd, &mut convert_picker_rx);
                            }
                            IslandAction::PickConvertOutputDir => {
                                spawn_convert_output_dir_picker(
                                    island_hwnd,
                                    &mut convert_dir_picker_rx,
                                );
                            }
                            IslandAction::RevealConvertedFile(path) => {
                                reveal_file_in_explorer(&path);
                            }
                            IslandAction::SetTickerFont(font) => {
                                if cfg.ticker_font != font {
                                    cfg.ticker_font = font;
                                    cfg.save();
                                    island_view.sync_converter_and_ticker_config(&cfg);
                                }
                            }
                            IslandAction::SetTickerMotion(motion) => {
                                if cfg.ticker_motion != motion {
                                    cfg.ticker_motion = motion;
                                    cfg.save();
                                    island_view.sync_converter_and_ticker_config(&cfg);
                                }
                            }
                            IslandAction::SetTickerIcon(icon) => {
                                if cfg.ticker_icon != icon {
                                    cfg.ticker_icon = icon;
                                    cfg.save();
                                    island_view.sync_converter_and_ticker_config(&cfg);
                                }
                            }
                            IslandAction::SetTickerAccent(accent) => {
                                if cfg.ticker_accent != accent {
                                    cfg.ticker_accent = accent;
                                    cfg.save();
                                    island_view.sync_converter_and_ticker_config(&cfg);
                                }
                            }
                            IslandAction::SetTickerDefaultMins(mins) => {
                                let clamped = mins.clamp(1, 240);
                                if cfg.ticker_default_mins != clamped {
                                    cfg.ticker_default_mins = clamped;
                                    cfg.save();
                                    island_view.sync_converter_and_ticker_config(&cfg);
                                }
                            }
                            IslandAction::TickerInputFocusChanged(focused) => {
                                set_island_keyboard_focus(island_hwnd, focused, &mut weather_prev_fg);
                                HIT_STATE.with(|h| {
                                    h.borrow_mut().island_keyboard_input_active =
                                        island_view.is_keyboard_input_active();
                                });
                            }
                            IslandAction::SearchWeatherLocations(q) => {
                                weather_svc.search_locations(&q);
                            }
                            IslandAction::SelectWeatherLocation(loc) => {
                                cfg.weather_location = Some(weather_to_saved_loc(&loc));
                                cfg.save();
                                weather_svc.set_custom_location(Some(loc));
                                weather_svc.clear_search();
                                last_weather_search_version = u64::MAX;
                                set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
                                HIT_STATE.with(|h| {
                                    h.borrow_mut().island_keyboard_input_active = false;
                                });
                            }
                            IslandAction::ResetWeatherLocationAuto => {
                                cfg.weather_location = None;
                                cfg.save();
                                weather_svc.set_custom_location(None);
                                weather_svc.clear_search();
                                last_weather_search_version = u64::MAX;
                                set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
                                HIT_STATE.with(|h| {
                                    h.borrow_mut().island_keyboard_input_active = false;
                                });
                            }
                            IslandAction::WeatherSearchFocusChanged(focused) => {
                                set_island_keyboard_focus(island_hwnd, focused, &mut weather_prev_fg);
                                HIT_STATE.with(|h| {
                                    h.borrow_mut().island_keyboard_input_active =
                                        island_view.is_keyboard_input_active();
                                });
                                last_weather_search_version = u64::MAX;
                                if !focused {
                                    weather_svc.clear_search();
                                }
                            }
                            IslandAction::WebSearchFocusChanged(focused) => {
                                set_island_keyboard_focus(island_hwnd, focused, &mut weather_prev_fg);
                                HIT_STATE.with(|h| {
                                    h.borrow_mut().island_keyboard_input_active =
                                        island_view.is_keyboard_input_active();
                                });
                            }
                            IslandAction::WebSearch(query) => {
                                set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
                                HIT_STATE.with(|h| {
                                    h.borrow_mut().island_keyboard_input_active = false;
                                });
                                if let Some(url) = build_default_browser_search_url(&query) {
                                    open_http_url_in_default_browser(&url);
                                }
                            }
                            IslandAction::ShelfActivateItem(id) => {
                                let file_path = shelf_store.get(id).and_then(|item| match &item.kind {
                                    ShelfKind::File { path, .. } => Some(path.clone()),
                                    _ => None,
                                });
                                if let Some(path) = file_path {
                                    open_shelf_file(&path);
                                } else if shelf_store.copy_item_to_clipboard(id) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    island_view.show_shelf_toast(
                                        "Copied to Clipboard",
                                        "From Shelf",
                                    );
                                }
                            }
                            IslandAction::ShelfRemoveItem(id) => {
                                shelf_store.remove(id);
                            }
                            IslandAction::ShelfClearAll => shelf_store.clear(),
                            IslandAction::ShelfShareQr => {
                                let paths = visible_shelf_file_paths(shelf_store.items());
                                if !paths.is_empty() {
                                    island_view.open_qr_with_send_files(paths.clone());
                                    qr_transfer.start_send(paths);
                                    last_qr_version = qr_transfer.version();
                                    last_qr_countdown_tick = Instant::now();
                                    island_view.set_qr_snapshot(qr_transfer.snapshot());
                                }
                            }
                            IslandAction::QrStartSend(paths) => {
                                qr_transfer.start_send(paths);
                                last_qr_version = qr_transfer.version();
                                last_qr_countdown_tick = Instant::now();
                                island_view.set_qr_snapshot(qr_transfer.snapshot());
                            }
                            IslandAction::QrStartReceive => {
                                qr_transfer.start_receive(None);
                                last_qr_version = qr_transfer.version();
                                last_qr_countdown_tick = Instant::now();
                                island_view.set_qr_snapshot(qr_transfer.snapshot());
                            }
                            IslandAction::QrStop => {
                                qr_transfer.stop();
                                last_qr_version = qr_transfer.version();
                                island_view.set_qr_snapshot(qr_transfer.snapshot());
                            }
                            IslandAction::QrClearSendFiles => {
                                qr_transfer.clear_send_files();
                                last_qr_version = qr_transfer.version();
                                island_view.set_qr_snapshot(qr_transfer.snapshot());
                            }
                            IslandAction::QrAddFiles => {
                                spawn_qr_files_picker(island_hwnd, &mut qr_files_picker_rx);
                            }
                            IslandAction::QrAddSendPaths(paths) => {
                                qr_transfer.add_send_files(paths);
                            }
                            IslandAction::QrRemoveSendFile(index) => {
                                qr_transfer.remove_send_file(index);
                                last_qr_version = qr_transfer.version();
                                island_view.set_qr_snapshot(qr_transfer.snapshot());
                            }
                            IslandAction::QrPickOutputDir => {
                                spawn_qr_output_dir_picker(island_hwnd, &mut qr_dir_picker_rx);
                            }
                            IslandAction::QrOpenOutputDir => {
                                spawn_qr_open_dir(qr_transfer.snapshot().output_dir);
                            }
                            IslandAction::QrRevealFile(path) => {
                                spawn_qr_reveal_file(path);
                            }
                            IslandAction::QrAddReceivedToShelf {
                                path,
                                name,
                                size_bytes,
                            } => {
                                // Insert immediately with known metadata (zero UI-thread fs::metadata)
                                if let Some(item_id) = shelf_store.push_known_file(
                                    path.clone(),
                                    name,
                                    size_bytes,
                                    None,
                                ) {
                                    island_view.mark_qr_received_added_to_shelf(&path);
                                    // Hydrate shell icon asynchronously by ID only (never resurrects removed items)
                                    let icon_tx = qr_shelf_icon_tx.clone();
                                    let _ = std::thread::Builder::new()
                                        .name("qr-shelf-icon".into())
                                        .spawn(move || {
                                            if let Some(icon) =
                                                extract_icon(&path.to_string_lossy(), 32)
                                            {
                                                let _ = icon_tx.send((item_id, icon));
                                            }
                                        });
                                }
                            }
                            IslandAction::OpenNotificationsFromToast => {
                                match apply_island_toast_effect(
                                    &IslandAction::OpenNotificationsFromToast,
                                    cfg.island_mod_alerts,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                    &mut active_notif,
                                    &mut dock_badges,
                                ) {
                                    ToastActionEffect::OpenedAlerts { badges_changed } => {
                                        island_view.expanded = true;
                                        island_view.dismiss_toast();
                                        if badges_changed
                                            && sync_dock_badges(
                                                &mut dock_view,
                                                dock_badges.counts(),
                                                cfg.dock_badges_enabled,
                                            )
                                        {
                                            force_dock_render = true;
                                        }
                                    }
                                    ToastActionEffect::Ignored
                                    | ToastActionEffect::Dismissed { .. } => {}
                                }
                            }
                            IslandAction::DismissToast => {
                                let effect = apply_island_toast_effect(
                                    &IslandAction::DismissToast,
                                    cfg.island_mod_alerts,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                    &mut active_notif,
                                    &mut dock_badges,
                                );
                                island_view.expanded = false;
                                island_view.dismiss_toast();
                                if let ToastActionEffect::Dismissed {
                                    badges_changed: true,
                                } = effect
                                {
                                    if sync_dock_badges(
                                        &mut dock_view,
                                        dock_badges.counts(),
                                        cfg.dock_badges_enabled,
                                    ) {
                                        force_dock_render = true;
                                    }
                                }
                            }
                            IslandAction::NotificationHistoryDismissed {
                                seq_id,
                                app_name,
                                notif_id,
                            } => {
                                let dismissed_active = dismiss_queued_notification_match(
                                    &mut pending_notifs,
                                    &mut pending_manual_update_toast,
                                    &mut active_notif,
                                    seq_id,
                                    notif_id,
                                );
                                if dismissed_active && island_view.has_notification_toast() {
                                    island_view.dismiss_notification_toast();
                                }
                                if dock_badges.on_dismiss_notification(notif_id, &app_name)
                                    && sync_dock_badges(
                                        &mut dock_view,
                                        dock_badges.counts(),
                                        cfg.dock_badges_enabled,
                                    )
                                {
                                    force_dock_render = true;
                                }
                            }
                            IslandAction::NotificationHistoryCleared => {
                                let badges_changed = clear_all_notification_state(
                                    &mut dock_badges,
                                    &mut pending_notifs,
                                    &mut pending_manual_update_toast,
                                    &mut resume_pending_notif,
                                    &mut active_notif,
                                );
                                if island_view.has_notification_toast() {
                                    island_view.dismiss_notification_toast();
                                }
                                if badges_changed
                                    && sync_dock_badges(
                                        &mut dock_view,
                                        dock_badges.counts(),
                                        cfg.dock_badges_enabled,
                                    )
                                {
                                    force_dock_render = true;
                                }
                            }
                            IslandAction::OpenCalendar => {
                                push_event(UiEvent::OpenCalendarPopup);
                            }
                            IslandAction::OpenMemoDetail(id) => {
                                push_event(UiEvent::OpenMemoDetail(id, false));
                            }
                            IslandAction::OpenAiConfigDialog => {
                                island_view.open_custom_ai_config();
                            }
                            IslandAction::OpenAiConfigProvider(prov) => {
                                island_view.open_custom_ai_config_for(prov);
                            }
                            IslandAction::RefreshApiBalances => {
                                for api_prov in crate::ai::api_key::ApiKeyStore::configured_providers() {
                                    api_key_mgr.request_refresh(api_prov);
                                }
                                island_view.sync_custom_api_balances(&api_key_mgr);
                            }
                            IslandAction::OpenAiChatDialog => {
                                if let Some(chat_cfg) = derive_chat_config_from_configured_key() {
                                    let snap = chat_mgr.configure_now(chat_cfg);
                                    island_view.sync_ai_chat(&snap);
                                }
                                island_view.open_custom_ai_chat();
                            }
                            IslandAction::AiChatSend(prompt) => {
                                if let Some(chat_cfg) = derive_chat_config_from_configured_key() {
                                    let _ = chat_mgr.configure_now(chat_cfg);
                                }
                                chat_mgr.send(prompt);
                            }
                            IslandAction::AiChatConfigure(chat_cfg) => {
                                chat_mgr.configure(chat_cfg);
                            }
                            IslandAction::AiChatClear => {
                                chat_mgr.clear();
                            }
                            IslandAction::RemoveAiService(prov) => {
                                let _ = crate::ai::api_key::ApiKeyStore::remove_provider(prov);
                            }
                            IslandAction::StockAddDialog => {
                                island_view.open_custom_stock_add();
                            }
                            IslandAction::StockAlertDialog(code) => {
                                island_view.open_custom_stock_alert(code);
                            }
                            IslandAction::StockDetailDialog(code) => {
                                island_view.open_custom_stock_detail(code, crate::sys::stock::KlinePeriod::Intraday);
                            }
                            IslandAction::StockRemove(code) => {
                                let _ = crate::sys::stock::WatchlistStore::remove(&code);
                                island_view.sync_custom_stocks(
                                    crate::sys::stock::WatchlistStore::load(),
                                    std::collections::HashMap::new(),
                                    String::new(),
                                    "EastMoney",
                                );
                            }
                            IslandAction::StockRefresh => {
                                let stocks = crate::sys::stock::WatchlistStore::load();
                                let quotes = crate::sys::stock::fetch_quotes(&stocks);
                                stock_quotes_cache = quotes.map.clone();
                                force_dock_render = true;
                                island_view.sync_custom_stocks(
                                    stocks,
                                    quotes.map,
                                    quotes.updated_label,
                                    quotes.source,
                                );
                            }
                            IslandAction::StockDeleteMemo(id) => {
                                island_view.custom_delete_memo(id);
                            }
                            IslandAction::StockClearSelectedMemos => {
                                island_view.custom_clear_selected_memos();
                            }
                            IslandAction::StockSelectMemo(id) => {
                                island_view.custom_toggle_memo_selection(id);
                            }
                            IslandAction::StockPaste(ref text) => {
                                island_view.custom_modal_on_paste(text);
                            }
                            IslandAction::TriggerAppUpdate => {
                                trigger_app_update(
                                    &cfg,
                                    &mut update_status,
                                    &update_tx,
                                    &install_tx,
                                    &mut manual_update_toast,
                                    &mut island_view,
                                    &mut dock_view,
                                    &mut settings_dirty,
                                    &mut force_island_render,
                                    &mut force_dock_render,
                                    false,
                                );
                            }
                        }
                        force_island_render = true;
                        }
                        let is_detailed_battery_now =
                            (dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
                                && island_view.expanded
                                && matches!(
                                    island_view.current_page(),
                                    IslandPage::Stats | IslandPage::Battery
                                ))
                                || stats_pop.as_mut().is_some_and(|v| {
                                    v.visible && v.current_tab() == StatsTab::Monitor
                                })
                                || audio_pop.is_visible(|v| v.visible && v.is_devices_tab());
                        if had_detailed_battery && !is_detailed_battery_now {
                            stats_worker.cancel_battery_rate_request();
                            prev_sample_battery_rate = false;
                        }
                    }
                }
                UiEvent::IslandPaste(ref text) => {
                    if island_view.is_custom_modal_open() {
                        island_view.custom_modal_on_paste(text);
                        force_island_render = true;
                    }
                }
                UiEvent::IslandChar(ch) => {
                    if island_view.is_keyboard_input_active() {
                        if let Some(act) = island_view.on_char(ch) {
                            match act {
                                IslandAction::SearchWeatherLocations(q) => {
                                    weather_svc.search_locations(&q);
                                }
                                IslandAction::SelectWeatherLocation(loc) => {
                                    cfg.weather_location = Some(weather_to_saved_loc(&loc));
                                    cfg.save();
                                    weather_svc.set_custom_location(Some(loc));
                                    weather_svc.clear_search();
                                    last_weather_search_version = u64::MAX;
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active = false;
                                    });
                                }
                                IslandAction::ResetWeatherLocationAuto => {
                                    cfg.weather_location = None;
                                    cfg.save();
                                    weather_svc.set_custom_location(None);
                                    weather_svc.clear_search();
                                    last_weather_search_version = u64::MAX;
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active = false;
                                    });
                                }
                                IslandAction::WeatherSearchFocusChanged(focused) => {
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        focused,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active =
                                            island_view.is_keyboard_input_active();
                                    });
                                    last_weather_search_version = u64::MAX;
                                    if !focused {
                                        weather_svc.clear_search();
                                    }
                                }
                                IslandAction::WebSearchFocusChanged(focused)
                                | IslandAction::TickerInputFocusChanged(focused) => {
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        focused,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active =
                                            island_view.is_keyboard_input_active();
                                    });
                                }
                                IslandAction::WebSearch(query) => {
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active = false;
                                    });
                                    if let Some(url) = build_default_browser_search_url(&query) {
                                        open_http_url_in_default_browser(&url);
                                    }
                                }
                                _ => {}
                            }
                        }
                        force_island_render = true;
                    }
                }
                UiEvent::IslandKey(vk) => {
                    if island_view.is_keyboard_input_active() {
                        if let Some(act) = island_view.on_key_down(vk) {
                            match act {
                                IslandAction::SearchWeatherLocations(q) => {
                                    weather_svc.search_locations(&q);
                                }
                                IslandAction::SelectWeatherLocation(loc) => {
                                    cfg.weather_location = Some(weather_to_saved_loc(&loc));
                                    cfg.save();
                                    weather_svc.set_custom_location(Some(loc));
                                    weather_svc.clear_search();
                                    last_weather_search_version = u64::MAX;
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active = false;
                                    });
                                }
                                IslandAction::ResetWeatherLocationAuto => {
                                    cfg.weather_location = None;
                                    cfg.save();
                                    weather_svc.set_custom_location(None);
                                    weather_svc.clear_search();
                                    last_weather_search_version = u64::MAX;
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active = false;
                                    });
                                }
                                IslandAction::WeatherSearchFocusChanged(focused) => {
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        focused,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active =
                                            island_view.is_keyboard_input_active();
                                    });
                                    last_weather_search_version = u64::MAX;
                                    if !focused {
                                        weather_svc.clear_search();
                                    }
                                }
                                IslandAction::WebSearchFocusChanged(focused)
                                | IslandAction::TickerInputFocusChanged(focused) => {
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        focused,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active =
                                            island_view.is_keyboard_input_active();
                                    });
                                }
                                IslandAction::WebSearch(query) => {
                                    set_island_keyboard_focus(
                                        island_hwnd,
                                        false,
                                        &mut weather_prev_fg,
                                    );
                                    HIT_STATE.with(|h| {
                                        h.borrow_mut().island_keyboard_input_active = false;
                                    });
                                    if let Some(url) = build_default_browser_search_url(&query) {
                                        open_http_url_in_default_browser(&url);
                                    }
                                }
                                _ => {}
                            }
                        }
                        force_island_render = true;
                    }
                }
                UiEvent::IslandKillFocus => {
                    if island_view.is_keyboard_input_active()
                        && unsafe { GetFocus() != island_hwnd }
                        && !island_view.is_custom_modal_open()
                    {
                        island_view.close_weather_search();
                        island_view.close_web_search();
                        island_view.close_ticker_input();
                        set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
                        HIT_STATE.with(|h| h.borrow_mut().island_keyboard_input_active = false);
                        weather_svc.clear_search();
                        last_weather_search_version = u64::MAX;
                        force_island_render = true;
                    }
                }
                UiEvent::OpenSettingsWindow | UiEvent::OpenSettingsWidgets(_) => {
                    let widgets_scroll_target = match ev {
                        UiEvent::OpenSettingsWidgets(scroll_to_dock_elements) => {
                            Some(scroll_to_dock_elements)
                        }
                        _ => None,
                    };
                    island_view.expanded = false;
                    island_view.close_weather_search();
                    island_view.close_web_search();
                    island_view.close_ticker_input();
                    island_view.cancel_pointer_drag();
                    sync_island_slider_capture(island_hwnd, island_view.is_slider_dragging());
                    set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
                    HIT_STATE.with(|h| h.borrow_mut().island_keyboard_input_active = false);
                    weather_svc.clear_search();
                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                    close_stack_popup(&mut stack_pop, stack_hwnd);
                    close_alt_tab_overlay(
                        &mut alt_tab_pop,
                        alt_tab_hwnd,
                        &mut alt_tab_open,
                        &mut force_alt_tab_render,
                        &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                        win_key_hook.as_ref(),
                    );
                    alt_tab_pop = LazyPopup::default();
                    force_island_render = true;
                    if settings_visible {
                        if let Some(scroll_to_dock) = widgets_scroll_target {
                            if let Some(sv) = settings_pop.as_mut() {
                                sv.select_widgets_tab(scroll_to_dock);
                                settings_dirty = true;
                            }
                        }
                        unsafe {
                            let _ = SetForegroundWindow(settings_hwnd);
                        }
                    } else {
                        let work = primary_monitor().work;
                        let (scale, settings_w_px, settings_h_px) =
                            settings_dimensions(dpi_scale, work);
                        if scale != settings_scale {
                            settings_pop = LazyPopup::default();
                            settings_scale = scale;
                            HIT_STATE.with(|h| h.borrow_mut().settings_scale = scale);
                        }
                        let was_none = settings_pop.view.is_none();
                        if settings_pop
                            .get_or_init(|| {
                                SettingsWindowView::new(
                                    &gfx,
                                    settings_hwnd,
                                    settings_scale,
                                    cfg.acrylic_backdrop,
                                )
                            })
                            .is_some()
                        {
                            if let Some(scroll_to_dock) = widgets_scroll_target {
                                if let Some(sv) = settings_pop.as_mut() {
                                    sv.select_widgets_tab(scroll_to_dock);
                                }
                            }
                            if was_none {
                                sync_all_popup_backdrops(&cfg, &popup_hwnds);
                            }
                            let sx = safe_clamp(
                                work.left + (work.right - work.left - settings_w_px) / 2,
                                work.left,
                                work.right - settings_w_px,
                            );
                            let top_clearance = if cfg.dock_position.is_top() {
                                SETTINGS_TOP_CLEARANCE.max(
                                    ((cfg.dock_height + cfg.dock_bottom_gap + 12.0) * dpi_scale)
                                        .round() as i32,
                                )
                            } else {
                                SETTINGS_TOP_CLEARANCE
                            };
                            let sy = safe_clamp(
                                work.top + (work.bottom - work.top - settings_h_px) / 2,
                                work.top + top_clearance,
                                work.bottom - settings_h_px,
                            );
                            show_overlay(
                                settings_hwnd,
                                sx,
                                sy,
                                settings_w_px,
                                settings_h_px,
                                &cfg,
                            );
                            settings_visible = true;
                        }
                    }
                    if settings_visible {
                        startup_enabled = is_start_with_windows_enabled();
                        ai_blur_enabled = AiAccountStore::is_blur_enabled();
                        settings_dirty = true;
                    }
                }
                UiEvent::SettingsDpiChanged(new_dpi_scale, rect) => {
                    if settings_visible {
                        let work = settings_work_area(settings_hwnd, Some(&rect));
                        settings_scale = settings_dimensions(new_dpi_scale, work).0;
                        settings_dirty = true;
                    }
                }
                UiEvent::SettingsMoveCompleted => {
                    if !settings_visible {
                        continue;
                    }
                    let mut current = RECT::default();
                    if unsafe { GetWindowRect(settings_hwnd, &mut current) }.is_err() {
                        continue;
                    }
                    let dpi = unsafe { GetDpiForWindow(settings_hwnd) };
                    let monitor_dpi_scale = if dpi == 0 {
                        dpi_scale
                    } else {
                        dpi as f32 / 96.0
                    };
                    let work = settings_work_area(settings_hwnd, None);
                    let (scale, rect) = fit_settings_rect(monitor_dpi_scale, current, work);
                    settings_scale = scale;
                    HIT_STATE.with(|h| h.borrow_mut().settings_scale = scale);
                    if rect != current {
                        position_settings(settings_hwnd, rect);
                    }
                    settings_dirty = true;
                }
                UiEvent::SettingsWheel(delta) => {
                    if settings_visible {
                        if let Some(sv) = settings_pop.as_mut() {
                            if sv.handle_wheel(delta) {
                                settings_dirty = true;
                            }
                        }
                    }
                }
                event @ (UiEvent::SettingsMouseMove(..)
                | UiEvent::SettingsMouseLeave { .. }
                | UiEvent::SettingsMouseDown(..)
                | UiEvent::SettingsMouseUp
                | UiEvent::SettingsRightClick(..)
                | UiEvent::SettingsKey(_)
                | UiEvent::SettingsPaint
                | UiEvent::SettingsClose) => {
                    if !settings_visible {
                        continue;
                    }
                    if (folder_picker_rx.is_some()
                        || icon_picker_rx.is_some()
                        || music_dir_picker_rx.is_some())
                        && !matches!(event, UiEvent::SettingsPaint)
                    {
                        continue;
                    }
                    let Some(sv) = settings_pop.as_mut() else {
                        continue;
                    };
                    let action = match event {
                        UiEvent::SettingsMouseMove(x, y) => sv.on_mouse_move(x, y),
                        UiEvent::SettingsMouseLeave { captured } => {
                            // A captured slider still receives moves outside the window.
                            if !captured {
                                sv.on_mouse_leave();
                            }
                            None
                        }
                        UiEvent::SettingsMouseDown(x, y) => {
                            if sv.is_header_drag(x, y) {
                                unsafe {
                                    let _ = ReleaseCapture();
                                    let _ = SendMessageW(
                                        settings_hwnd,
                                        WM_NCLBUTTONDOWN,
                                        WPARAM(HTCAPTION as usize),
                                        LPARAM(0),
                                    );
                                }
                                None
                            } else {
                                sv.on_mouse_down(x, y)
                            }
                        }
                        UiEvent::SettingsMouseUp => {
                            sv.on_mouse_up();
                            None
                        }
                        UiEvent::SettingsRightClick(x, y) => sv.on_right_mouse_up(x, y),
                        UiEvent::SettingsKey(vk) if vk == VK_ESCAPE.0 => {
                            Some(SettingsAction::Close)
                        }
                        UiEvent::SettingsClose => Some(SettingsAction::Close),
                        _ => None,
                    };
                    settings_dirty = true;
                    let Some(action) = action else {
                        continue;
                    };
                    let old_acrylic = cfg.acrylic_backdrop;
                    let old_auto_hide = cfg.smart_auto_hide;
                    let old_dock_position = cfg.dock_position;
                    let old_island_visible =
                        dynamic_island_effectively_visible(&cfg, suppressed_fullscreen);

                    // Non-config actions that do not write AppConfig
                    match action {
                        SettingsAction::Close => {
                            release_settings_capture(settings_hwnd);
                            settings_pop.close(settings_hwnd, |v| {
                                v.on_mouse_leave();
                                v.surface.release_refract_snap();
                            });
                            settings_visible = false;
                            continue;
                        }
                        SettingsAction::ExitChalzDock => {
                            running = false;
                            break;
                        }
                        SettingsAction::AddDockStack => {
                            if cfg.dock_stacks.len() < MAX_DOCK_STACKS
                                && folder_picker_rx.is_none()
                                && icon_picker_rx.is_none()
                            {
                                release_settings_capture(settings_hwnd);
                                unsafe {
                                    let _ = EnableWindow(settings_hwnd, false);
                                }
                                let owner_raw = settings_hwnd.0 as isize;
                                let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
                                if std::thread::Builder::new()
                                    .name("stack-folder-picker".into())
                                    .spawn(move || {
                                        let owner = HWND(owner_raw as *mut std::ffi::c_void);
                                        let _ = tx.send(pick_folder_dialog(owner));
                                    })
                                    .is_ok()
                                {
                                    folder_picker_rx = Some(rx);
                                } else {
                                    unsafe {
                                        let _ = EnableWindow(settings_hwnd, true);
                                    }
                                }
                            }
                            continue;
                        }
                        SettingsAction::BrowseMusicLibraryDir => {
                            if music_dir_picker_rx.is_none() {
                                release_settings_capture(settings_hwnd);
                                unsafe {
                                    let _ = EnableWindow(settings_hwnd, false);
                                }
                                let owner_raw = settings_hwnd.0 as isize;
                                let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
                                if std::thread::Builder::new()
                                    .name("music-library-picker".into())
                                    .spawn(move || {
                                        let owner = HWND(owner_raw as *mut std::ffi::c_void);
                                        let _ = tx.send(pick_folder_dialog(owner));
                                    })
                                    .is_ok()
                                {
                                    music_dir_picker_rx = Some(rx);
                                } else {
                                    unsafe {
                                        let _ = EnableWindow(settings_hwnd, true);
                                    }
                                }
                            }
                            continue;
                        }
                        SettingsAction::OpenStackCustomizer(ref id) => {
                            if let Some((idx, stack)) = cfg
                                .dock_stacks
                                .iter()
                                .enumerate()
                                .find(|(_, s)| s.id == *id)
                                .map(|(idx, s)| (idx, s.clone()))
                            {
                                release_settings_capture(settings_hwnd);
                                settings_pop.close(settings_hwnd, |v| {
                                    v.on_mouse_leave();
                                    v.surface.release_refract_snap();
                                });
                                settings_visible = false;
                                close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                                close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                                start_pop.close(start_hwnd, |v| v.visible = false);
                                spot_pop.close(spot_hwnd, |v| v.visible = false);
                                close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                                close_tray_popup(&mut tray_pop, tray_hwnd);
                                close_audio_popup(&mut audio_pop, audio_hwnd);
                                clock_pop.close(clock_hwnd, |v| v.visible = false);
                                close_stats_popup(&mut stats_pop, stats_hwnd);
                                app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                                let was_none = stack_pop.view.is_none();
                                if let Some(sh) = stack_pop.get_or_init(|| {
                                    StackPopupHost::new(&gfx, stack_hwnd, dpi_scale)
                                }) {
                                    if was_none {
                                        sync_all_popup_backdrops(&cfg, &popup_hwnds);
                                    }
                                    sh.anchor_stack_idx = idx;
                                    if let Some(anchor) = dock_view.stack_anchor_rect(idx) {
                                        sh.last_anchor_center = (
                                            dock_origin_x
                                                + (((anchor.left + anchor.right) * 0.5) * dpi_scale)
                                                    .round() as i32,
                                            dock_origin_y
                                                + (((anchor.top + anchor.bottom) * 0.5) * dpi_scale)
                                                    .round() as i32,
                                        );
                                    }
                                    sh.view.open_folder(
                                        stack.id,
                                        stack.name,
                                        PathBuf::from(&stack.path),
                                    );
                                    sh.view.set_stack_appearance(stack.icon, stack.color);
                                    sh.view.open_customize(true);
                                    sh.visible = true;
                                    overlay_opened_at = Instant::now();
                                    position_stack_popup(
                                        stack_hwnd,
                                        sh,
                                        mon.work,
                                        mon.bounds,
                                        (dock_origin_x, dock_origin_y),
                                        &dock_view,
                                        dpi_scale,
                                        &cfg,
                                        true,
                                    );
                                    sh.render_now(&gfx, &cfg, 0.0);
                                }
                            }
                            continue;
                        }
                        SettingsAction::ResetScreenTime => {
                            // Confirm disk persistence asynchronously via `take_reset_result()`
                            // before posting any success/error toast.
                            screen_time.reset_all();
                            last_screentime_version = 0;
                            last_screentime_query = None;
                            force_island_render = true;
                            continue;
                        }
                        SettingsAction::ToggleStartWithWindows => {
                            if set_start_with_windows(!startup_enabled) {
                                startup_enabled = !startup_enabled;
                            } else {
                                startup_enabled = is_start_with_windows_enabled();
                            }
                            continue;
                        }
                        SettingsAction::ToggleAiBlur => {
                            ai_blur_enabled = AiAccountStore::toggle_blur();
                            island_view.refresh_ai_accounts_cache();
                            force_island_render = true;
                            continue;
                        }
                        SettingsAction::CheckForUpdates => {
                            if spawn_update_check(&update_tx, &mut update_status) {
                                manual_update_toast = true;
                                if sync_update_indicators(
                                    &update_status,
                                    &mut island_view,
                                    &mut dock_view,
                                ) {
                                    force_dock_render = true;
                                }
                                settings_dirty = true;
                                force_island_render = true;
                            } else if matches!(update_status, UpdateStatus::Error(_)) {
                                if sync_update_indicators(
                                    &update_status,
                                    &mut island_view,
                                    &mut dock_view,
                                ) {
                                    force_dock_render = true;
                                }
                                settings_dirty = true;
                                force_island_render = true;
                            }
                            continue;
                        }
                        SettingsAction::OpenUpdateRelease(_url) => {
                            if let UpdateStatus::Available(info) = update_status.clone() {
                                if spawn_update_install(info, &install_tx, &mut update_status)
                                    || matches!(update_status, UpdateStatus::Error(_))
                                {
                                    if sync_update_indicators(
                                        &update_status,
                                        &mut island_view,
                                        &mut dock_view,
                                    ) {
                                        force_dock_render = true;
                                    }
                                    settings_dirty = true;
                                    force_island_render = true;
                                }
                            }
                            continue;
                        }
                        SettingsAction::TriggerAutoScan {
                            categories,
                            quick_pin,
                        } => {
                            if !categories.is_empty() {
                                scan_status_note = Some(if quick_pin {
                                    "Scanning & pinning…".into()
                                } else {
                                    "Scanning…".into()
                                });
                                scan_requested = true;
                                app_scanner.request_scan(
                                    categories,
                                    quick_pin,
                                    pinned_identity_keys(&pinned_apps),
                                );
                                if !app_scanner.is_scanning() {
                                    scan_status_note = Some("App scanner unavailable".into());
                                }
                            }
                            continue;
                        }
                        SettingsAction::ToggleScanApp(id) => {
                            if !scan_checked.remove(&id)
                                && scan_results.iter().any(|app| app.id == id)
                            {
                                scan_checked.insert(id);
                            }
                            continue;
                        }
                        SettingsAction::ApplyScannedApps { replace, .. } => {
                            let selected: Vec<_> = scan_results
                                .iter()
                                .filter(|app| scan_checked.contains(&app.id))
                                .take(MAX_SCAN_RESULTS)
                                .cloned()
                                .collect();
                            scan_pins_changed |= apply_scan_selection(
                                &selected,
                                replace,
                                &mut pinned_apps,
                                &mut scan_undo_backup,
                                &mut scan_status_note,
                                try_save_pinned_apps,
                            );
                            continue;
                        }
                        SettingsAction::UndoAutoScan => {
                            scan_pins_changed |= undo_scan_selection(
                                &mut pinned_apps,
                                &mut scan_undo_backup,
                                &mut scan_status_note,
                                try_save_pinned_apps,
                            );
                            continue;
                        }
                        _ => {}
                    }

                    // Transactional config edits & ResetDefaults: reserve fallible OS resources
                    // before saving, release only newly reserved resources on save failure, and
                    // defer durable/runtime effects until persistence succeeds.
                    let tx_outcome = {
                        struct LiveSettingsTx<'a> {
                            dock_hwnd: HWND,
                            win_key_hook: &'a mut Option<WinKeyHook>,
                            suppressed_fullscreen: bool,
                            island_view: &'a mut DynamicIslandView,
                            gfx: &'a GfxContext,
                            pending_notifs: &'a mut VecDeque<SystemNotification>,
                            resume_pending_notif: bool,
                            settings_dirty: &'a mut bool,
                            force_island_render: &'a mut bool,
                            force_dock_render: &'a mut bool,
                        }
                        impl SettingsTxBackend for LiveSettingsTx<'_> {
                            fn is_win_key_hook_alive(&mut self) -> bool {
                                prune_dead_win_key_hook(self.win_key_hook);
                                self.win_key_hook.is_some()
                            }
                            fn start_win_key_hook(&mut self, next_cfg: &AppConfig) -> bool {
                                prune_dead_win_key_hook(self.win_key_hook);
                                if let Some(hook) = WinKeyHook::start_with_all_options(
                                    self.dock_hwnd,
                                    next_cfg.intercept_win_key,
                                    next_cfg.intercept_win_r,
                                    next_cfg.intercept_win_a,
                                    next_cfg.block_win_key_in_fullscreen,
                                    self.suppressed_fullscreen,
                                ) {
                                    hook.set_alt_tab_enabled(next_cfg.alt_tab_3d_enabled);
                                    *self.win_key_hook = Some(hook);
                                    true
                                } else {
                                    false
                                }
                            }
                            fn sync_win_key_hook(&mut self, active_cfg: &AppConfig) {
                                sync_win_key_hook_options(active_cfg, self.win_key_hook);
                            }
                            fn register_spotlight_hotkey(&mut self, hk: SpotlightHotkey) -> bool {
                                register_spotlight_hotkey(self.dock_hwnd, hk)
                            }
                            fn unregister_spotlight_hotkey(&mut self, hk: SpotlightHotkey) {
                                unregister_spotlight_hotkey(self.dock_hwnd, hk);
                            }
                            fn save_config(&mut self, next_cfg: &AppConfig) -> std::io::Result<()> {
                                next_cfg.try_save()
                            }
                            fn apply_committed_effects(
                                &mut self,
                                _action: &SettingsAction,
                                _prev_cfg: &AppConfig,
                                _cfg: &AppConfig,
                            ) {
                            }
                            fn emit_feedback(
                                &mut self,
                                feedback: SettingsFeedback,
                                active_cfg: &AppConfig,
                            ) {
                                let (title, body) = settings_feedback_message(feedback);
                                surface_settings_feedback(
                                    island_notifications_visible(
                                        active_cfg,
                                        self.suppressed_fullscreen,
                                    ),
                                    self.island_view,
                                    self.gfx,
                                    self.pending_notifs,
                                    self.resume_pending_notif,
                                    title,
                                    body,
                                );
                            }
                            fn reconcile_ui_after_abort(&mut self, _active_cfg: &AppConfig) {
                                *self.settings_dirty = true;
                                *self.force_island_render = true;
                                *self.force_dock_render = true;
                            }
                        }

                        let mut live_tx = LiveSettingsTx {
                            dock_hwnd,
                            win_key_hook: &mut win_key_hook,
                            suppressed_fullscreen,
                            island_view: &mut island_view,
                            gfx: &gfx,
                            pending_notifs: &mut pending_notifs,
                            resume_pending_notif,
                            settings_dirty: &mut settings_dirty,
                            force_island_render: &mut force_island_render,
                            force_dock_render: &mut force_dock_render,
                        };
                        begin_and_save_settings_tx(
                            &action,
                            &mut cfg,
                            &mut registered_spotlight_hotkey,
                            &mut live_tx,
                        )
                    };
                    let (prev_cfg, deferred_warnings) = match tx_outcome {
                        SettingsTxOutcome::NoOp | SettingsTxOutcome::Aborted { .. } => continue,
                        SettingsTxOutcome::Committed { prev_cfg, warnings } => {
                            (*prev_cfg, warnings)
                        }
                    };

                    // Apply deferred runtime & durable effects only after persistence succeeded
                    island_view.set_visibility_mode(cfg.island_visibility_mode);
                    island_view.set_hover_hide_delay_ms(cfg.island_hover_hide_delay_ms);
                    island_view.sync_module_visibility(&cfg);
                    crate::i18n::set_lang(cfg.language.resolve());
                    crate::sys::stats::set_hour_format(cfg.hour_format);
                    island_view.set_alarm(
                        cfg.timer_alarm_enabled,
                        cfg.timer_alarm_flash,
                        &cfg.timer_alarm_sound,
                    );
                    if cfg.music_library_dir != prev_cfg.music_library_dir {
                        folder_player.set_library_dir(cfg.music_library_dir.clone());
                    }
                    if matches!(
                        action,
                        SettingsAction::SetAppLanguage(_)
                            | SettingsAction::SetHourFormat(_)
                            | SettingsAction::SetWidgetMemo(_)
                            | SettingsAction::SetWidgetStock(_)
                    ) {
                        settings_dirty = true;
                        force_island_render = true;
                        force_dock_render = true;
                    }
                    if cfg.screen_time_enabled != prev_cfg.screen_time_enabled
                        || matches!(action, SettingsAction::ResetDefaults)
                    {
                        screen_time.set_enabled(cfg.screen_time_enabled);
                        last_screentime_query = None;
                    }
                    if (!cfg.dock_follow_cursor
                        && (prev_cfg.dock_follow_cursor
                            || matches!(action, SettingsAction::ResetDefaults)))
                        && mon.bounds != primary_mon.bounds
                    {
                        switch_dock_monitor!(primary_mon);
                    }
                    if cfg.dock_badges_enabled != prev_cfg.dock_badges_enabled
                        || matches!(action, SettingsAction::ResetDefaults)
                    {
                        sync_dock_badges(
                            &mut dock_view,
                            dock_badges.counts(),
                            cfg.dock_badges_enabled,
                        );
                    }
                    if !cfg.window_preview_enabled && prev_cfg.window_preview_enabled {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    }
                    if !cfg.dock_click_expose_enabled && prev_cfg.dock_click_expose_enabled {
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                    }
                    if let SettingsAction::RemoveDockStack(ref id) = action {
                        if stack_pop.is_visible(|h| {
                            h.visible && h.view.stack_id() == Some(id.as_str())
                        }) {
                            close_stack_popup(&mut stack_pop, stack_hwnd);
                        }
                    }
                    if !cfg.alt_tab_3d_enabled && alt_tab_open {
                        close_alt_tab_overlay(
                            &mut alt_tab_pop,
                            alt_tab_hwnd,
                            &mut alt_tab_open,
                            &mut force_alt_tab_render,
                            &mut alt_tab_gen,
                            &mut alt_tab_capture_cancel,
                            win_key_hook.as_ref(),
                        );
                    }
                    if alt_tab_open
                        && matches!(
                            action,
                            SettingsAction::ToggleAltTab3DReflections
                                | SettingsAction::SetAltTab3DCardScale(_)
                                | SettingsAction::SetAltTab3DTiltDeg(_)
                                | SettingsAction::SetAltTab3DBackdropDim(_)
                                | SettingsAction::ResetDefaults
                        )
                    {
                        force_alt_tab_render = true;
                    }
                    if cfg.dock_battery_enabled && !prev_cfg.dock_battery_enabled {
                        stats_worker.request_battery_basic();
                    }
                    if matches!(
                        action,
                        SettingsAction::SetTheme(_)
                            | SettingsAction::ToggleGlassLiveRefraction
                            | SettingsAction::ResetThemeGlass
                            | SettingsAction::ResetDefaults
                    ) {
                        sync_all_popup_backdrops(&cfg, &popup_hwnds);
                        live_capture_ok = sync_all_capture_affinities(
                            &cfg,
                            dock_hwnd,
                            island_hwnd,
                            expose_hwnd,
                            &popup_hwnds,
                            alt_tab_hwnd,
                        );
                        let want_live =
                            live_capture_ok && cfg.is_liquid_glass() && cfg.glass_live_refraction;
                        gfx.set_live_capture_allowed(want_live);
                        if want_live && !matches!(action, SettingsAction::ResetDefaults) {
                            let _ = gfx.poll_live_backdrop();
                        }
                    }
                    if matches!(
                        action,
                        SettingsAction::SetGlobalShortcuts(_) | SettingsAction::ResetDefaults
                    ) {
                        let conflicts = sync_global_shortcuts(
                            dock_hwnd,
                            cfg.global_shortcuts_enabled,
                            &mut global_shortcuts_state,
                        );
                        if cfg.global_shortcuts_enabled && !conflicts.is_empty() {
                            requeue_interrupted_notification(
                                island_view.has_notification_toast(),
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                            );
                            island_view.post_toast(
                                "Global Hotkeys".into(),
                                format_shortcut_conflict_notice(&conflicts),
                                3600,
                            );
                        }
                    }
                    if matches!(action, SettingsAction::ResetDefaults) {
                        let had_custom_weather = prev_cfg.weather_location.is_some();
                        catalog = AppCatalog::start_with_pins(
                            &pinned_apps,
                            &cfg.start_pinned_apps,
                            &cfg.start_unpinned_apps,
                        );
                        last_catalog_entries_ver = catalog.entries_version();
                        last_catalog_icons_ver = catalog.icons_version();
                        if let Some(sv) = spot_pop.as_mut() {
                            sv.invalidate_catalog();
                        }
                        if let Some(stv) = start_pop.as_mut() {
                            stv.invalidate_catalog();
                        }
                        island_view.set_dnd_active(cfg.dnd_enabled);
                        island_view.sync_converter_and_ticker_config(&cfg);
                        let _ = awake_ctrl.set_mode(AwakeMode::Off, Instant::now());
                        island_view.set_awake_active(false);
                        if let Some(av) = audio_pop.as_mut() {
                            av.set_awake_badge(None);
                            if av.visible {
                                audio_dirty = true;
                            }
                        }
                        pending_manual_update_toast = None;
                        dock_view.clear_stack_custom_icons();
                        stack_icons_rx = spawn_stack_custom_icons_loader(&cfg.dock_stacks);
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        if had_custom_weather && weather_started {
                            weather_svc.set_custom_location(None);
                            weather_snap = weather_svc.snapshot();
                            last_weather_version = weather_svc.version();
                        }
                        AiAccountStore::set_blur_enabled(true);
                        ai_blur_enabled = AiAccountStore::is_blur_enabled();
                        island_view.refresh_ai_accounts_cache();
                    }
                    for warning in deferred_warnings {
                        let (title, body) = settings_feedback_message(warning);
                        surface_settings_feedback(
                            island_notifications_visible(&cfg, suppressed_fullscreen),
                            &mut island_view,
                            &gfx,
                            &mut pending_notifs,
                            resume_pending_notif,
                            title,
                            body,
                        );
                    }
                    force_island_render = true;
                    if cfg.dock_position != old_dock_position {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                        (dock_origin_x, dock_origin_y, dock_w_px, dock_h_px) =
                            reposition_dock_for_edge(
                                dock_hwnd,
                                &mut dock_view,
                                mon.bounds,
                                cfg.dock_position,
                                dpi_scale,
                            );
                        last_dock_rgn = None;
                        if cfg.dock_position.is_top() {
                            island_view.expanded = false;
                            last_island_rgn = None;
                        }
                    }
                    if matches!(
                        action,
                        SettingsAction::SetDockPosition(_)
                            | SettingsAction::SetDockHeight(_)
                            | SettingsAction::SetDockBottomGap(_)
                            | SettingsAction::ResetDefaults
                    ) {
                        let (next_scale, next_w, next_h) =
                            audio_popup_dimensions(mon.work, mon.bounds, &cfg, dpi_scale);
                        if (next_scale - audio_scale).abs() > 0.001
                            || next_w != audio_w_px
                            || next_h != audio_h_px
                        {
                            close_audio_popup(&mut audio_pop, audio_hwnd);
                            audio_pop.view = None;
                            audio_scale = next_scale;
                            audio_w_px = next_w;
                            audio_h_px = next_h;
                            HIT_STATE.with(|h| h.borrow_mut().audio_scale = audio_scale);
                        }
                    }
                    if matches!(
                        action,
                        SettingsAction::ToggleIslandEnabled
                            | SettingsAction::ToggleIslandNotifications
                            | SettingsAction::ToggleDockBadges
                            | SettingsAction::SetDockPosition(_)
                            | SettingsAction::ResetDefaults
                    ) {
                        let island_enabled = cfg.dynamic_island_enabled
                            && !cfg.dock_position.is_top()
                            && cfg.island_notifications_enabled;
                        notif_svc.set_enabled(island_enabled || cfg.dock_badges_enabled);
                        if !island_enabled {
                            pending_notifs.clear();
                            resume_pending_notif = false;
                            active_notif = None;
                            island_view.dismiss_notification_toast();
                        }
                    }

                    if cfg.acrylic_backdrop != old_acrylic {
                        sync_all_popup_backdrops(&cfg, &popup_hwnds);
                    }
                    if matches!(
                        action,
                        SettingsAction::SetTheme(_)
                            | SettingsAction::ToggleGlassLiveRefraction
                            | SettingsAction::SetGlassRefraction(_)
                            | SettingsAction::SetGlassDispersion(_)
                            | SettingsAction::SetGlassFrost(_)
                            | SettingsAction::SetGlassTint(_)
                            | SettingsAction::ResetThemeGlass
                            | SettingsAction::ToggleAcrylic
                            | SettingsAction::ResetDefaults
                    ) {
                        settings_dirty = true;
                        if let Some(av) = audio_pop.as_mut() {
                            if av.visible {
                                let qc_snap = quick_controls.snapshot();
                                let (mon_ver, mon_snap) = monitors_ctrl.snapshot_with_version();
                                last_monitors_version = mon_ver;
                                av.render(
                                    &gfx,
                                    &cfg,
                                    audio_state,
                                    last_audio_brightness,
                                    &qc_snap,
                                    &mon_snap,
                                );
                            }
                        }
                        if let Some(sv) = stats_pop.as_mut() {
                            if sv.visible {
                                sv.render(&cfg, &stats_snap, &battery_health, &storage_snap);
                            }
                        }
                        if let Some(cv) = clock_pop.as_mut() {
                            if cv.visible {
                                cv.render(&cfg);
                            }
                        }
                        if let Some(sv) = start_pop.as_mut() {
                            if sv.visible {
                                let qc_snap = quick_controls.snapshot();
                                last_start_update_pending = qc_snap.windows_update_pending;
                                sv.render(
                                    &gfx,
                                    &cfg,
                                    &mut catalog,
                                    qc_snap.windows_update_pending,
                                );
                            }
                        }
                        if let Some(sv) = spot_pop.as_mut() {
                            if sv.visible {
                                sv.render(&gfx, &cfg, &mut catalog);
                            }
                        }
                        if let Some(cv) = clip_pop.as_mut() {
                            if cv.visible {
                                cv.render(&gfx, &cfg, &shelf_store);
                            }
                        }
                        if let Some(rv) = run_pop.as_mut() {
                            if rv.visible {
                                rv.render(&gfx, &cfg);
                            }
                        }
                        if let Some(tv) = tray_pop.as_mut() {
                            if tv.visible {
                                tv.render(&gfx, &cfg);
                            }
                        }
                        if let Some(amv) = app_menu_pop.as_mut() {
                            if amv.visible {
                                amv.render(&cfg);
                            }
                        }
                        if let Some(pv) = preview_pop.as_mut() {
                            if pv.visible {
                                pv.render_now(&gfx, &cfg, 0.0);
                            }
                        }
                        if let Some(ep) = expose_pop.as_mut() {
                            if ep.visible {
                                ep.render_now(&gfx, &cfg, 0.0);
                            }
                        }
                        if let Some(sh) = stack_pop.as_mut() {
                            if sh.visible {
                                sh.render_now(&gfx, &cfg, 0.0);
                            }
                        }
                    }
                    if cfg.smart_auto_hide != old_auto_hide {
                        taskbar_guard.hide_native(cfg.smart_auto_hide);
                    }
                    let island_visible =
                        dynamic_island_effectively_visible(&cfg, suppressed_fullscreen);
                    if island_visible != old_island_visible {
                        set_island_window_visible(
                            island_hwnd,
                            island_visible,
                            island_x,
                            island_y,
                        );
                        last_island_rgn = None;
                        if island_visible {
                            force_island_render = true;
                        }
                    }
                    if should_start_weather_service(
                        cfg.dynamic_island_enabled,
                        cfg.dock_position.is_top(),
                        cfg.widget_weather,
                        weather_started,
                    ) {
                        weather_svc = WeatherService::start_if_with_location(
                            true,
                            saved_to_weather_loc(cfg.weather_location.as_ref()),
                        );
                        weather_started = true;
                        weather_snap = weather_svc.snapshot();
                        last_weather_version = weather_svc.version();
                        if island_visible {
                            force_island_render = true;
                        }
                    } else if weather_started
                        && !weather_service_wanted(
                            cfg.dynamic_island_enabled,
                            cfg.dock_position.is_top(),
                            cfg.widget_weather,
                        )
                    {
                        weather_svc = WeatherService::start_if_with_location(
                            false,
                            saved_to_weather_loc(cfg.weather_location.as_ref()),
                        );
                        weather_started = false;
                        weather_snap = weather_svc.snapshot();
                        last_weather_version = weather_svc.version();
                        if island_visible {
                            force_island_render = true;
                        }
                    }
                    force_dock_render = true;
                }
                UiEvent::StartMouseMove(x, y) => {
                    if let Some(sv) = start_pop.as_mut() {
                        if sv.set_mouse(Some((x, y))) && sv.visible {
                            let qc_snap = quick_controls.snapshot();
                            sv.render(
                                &gfx,
                                &cfg,
                                &mut catalog,
                                qc_snap.windows_update_pending,
                            );
                        }
                    }
                }
                UiEvent::StartMouseLeave => {
                    if let Some(sv) = start_pop.as_mut() {
                        if sv.set_mouse(None) && sv.visible {
                            let qc_snap = quick_controls.snapshot();
                            sv.render(
                                &gfx,
                                &cfg,
                                &mut catalog,
                                qc_snap.windows_update_pending,
                            );
                        }
                    }
                }
                UiEvent::StartWheel(delta) => {
                    if let Some(sv) = start_pop.as_mut() {
                        sv.on_wheel(delta);
                        if sv.visible {
                            let qc_snap = quick_controls.snapshot();
                            sv.render(
                                &gfx,
                                &cfg,
                                &mut catalog,
                                qc_snap.windows_update_pending,
                            );
                        }
                    }
                }
                UiEvent::StartChar(ch) => {
                    if let Some(sv) = start_pop.as_mut() {
                        sv.on_char(ch);
                        if sv.visible {
                            let qc_snap = quick_controls.snapshot();
                            sv.render(
                                &gfx,
                                &cfg,
                                &mut catalog,
                                qc_snap.windows_update_pending,
                            );
                        }
                    }
                }
                UiEvent::StartKey(vk) => {
                    if vk == VK_ESCAPE.0 {
                        start_pop.close(start_hwnd, |v| v.visible = false);
                    } else if vk == VK_RETURN.0 {
                        let act = start_pop.as_mut().and_then(|sv| sv.on_enter(&catalog));
                        if let Some(act) = act {
                            if let Some(tool) = handle_start_action(
                                act,
                                &mut catalog,
                                &mut start_pop,
                                start_hwnd,
                                &sleep_fail_tx,
                            ) {
                                dispatch_quick_tool_action(tool, true, &mut screen_tool_ctx!());
                            }
                        }
                    }
                }
                UiEvent::StartClick(x, y) => {
                    let act = start_pop.as_mut().and_then(|sv| sv.on_click(x, y));
                    if let Some(act) = act {
                        if let Some(tool) = handle_start_action(
                            act,
                            &mut catalog,
                            &mut start_pop,
                            start_hwnd,
                            &sleep_fail_tx,
                        ) {
                            dispatch_quick_tool_action(tool, true, &mut screen_tool_ctx!());
                        }
                    } else if let Some(sv) = start_pop.as_mut() {
                        if sv.visible {
                            let qc_snap = quick_controls.snapshot();
                            sv.render(
                                &gfx,
                                &cfg,
                                &mut catalog,
                                qc_snap.windows_update_pending,
                            );
                        }
                    }
                }
                UiEvent::StartRightClick(x, y) => {
                    let entry = start_pop.view.as_ref().and_then(|sv| sv.app_entry_at(x, y));
                    if let Some(entry) = entry {
                        let start_scale = HIT_STATE.with(|h| h.borrow().start_scale);
                        let cursor_pt = cursor_screen_point_or_fallback(start_hwnd, x, y, start_scale);
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        close_stats_popup(&mut stats_pop, stats_hwnd);

                        let item =
                            build_context_menu_item(&dock_items, &catalog, &entry.target, &entry.name);
                        let (target_mon, target_dpi) = monitor_and_dpi_for_point(cursor_pt, mon);
                        let was_none = app_menu_pop.view.is_none();
                        if let Some(amv) = app_menu_pop.get_or_init(|| {
                            AppMenuPopupView::new(
                                &gfx,
                                app_menu_hwnd,
                                target_dpi,
                                cfg.acrylic_backdrop,
                            )
                        }) {
                            if was_none {
                                sync_all_popup_backdrops(&cfg, &popup_hwnds);
                            }
                            let is_start_pinned = catalog.is_start_pinned(&item);
                            amv.open_for(&gfx, item, is_start_pinned);
                            app_menu_pending_deactivate = false;
                            overlay_opened_at = Instant::now();
                            show_sized_app_menu_at_point(
                                app_menu_hwnd,
                                amv,
                                target_mon.work,
                                (cursor_pt.x, cursor_pt.y),
                                &cfg,
                                target_dpi,
                            );
                            amv.render(&cfg);
                        }
                    }
                }
                UiEvent::StartPaint => {
                    if let Some(sv) = start_pop.as_mut() {
                        if sv.visible {
                            let qc_snap = quick_controls.snapshot();
                            sv.render(
                                &gfx,
                                &cfg,
                                &mut catalog,
                                qc_snap.windows_update_pending,
                            );
                        }
                    }
                }
                UiEvent::StartDeactivate => {
                    if overlay_opened_at.elapsed() >= Duration::from_millis(260) {
                        start_pop.close(start_hwnd, |v| v.visible = false);
                    }
                }
                UiEvent::SpotMouseMove(x, y) => {
                    if let Some(sv) = spot_pop.as_mut() {
                        if sv.set_mouse(Some((x, y))) && sv.visible {
                            sv.render(&gfx, &cfg, &mut catalog);
                        }
                    }
                }
                UiEvent::SpotMouseLeave => {
                    if let Some(sv) = spot_pop.as_mut() {
                        if sv.set_mouse(None) && sv.visible {
                            sv.render(&gfx, &cfg, &mut catalog);
                        }
                    }
                }
                UiEvent::SpotChar(ch) => {
                    if let Some(sv) = spot_pop.as_mut() {
                        sv.on_char(ch);
                        if sv.visible {
                            sv.render(&gfx, &cfg, &mut catalog);
                        }
                    }
                }
                UiEvent::SpotKey(vk) => {
                    if vk == VK_ESCAPE.0 {
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                    } else if vk == VK_UP.0 {
                        if let Some(sv) = spot_pop.as_mut() {
                            sv.move_selection(-1);
                            sv.render(&gfx, &cfg, &mut catalog);
                        }
                    } else if vk == VK_DOWN.0 {
                        if let Some(sv) = spot_pop.as_mut() {
                            sv.move_selection(1);
                            sv.render(&gfx, &cfg, &mut catalog);
                        }
                    } else if vk == VK_RETURN.0 {
                        let act = spot_pop.as_mut().and_then(|sv| sv.activate_selected());
                        if let Some(act) = act {
                            requeue_interrupted_notification(
                                matches!(
                                    act,
                                    SpotlightAction::CopyMath(_) | SpotlightAction::CopyConversion(_)
                                ) && island_view.has_notification_toast(),
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                            );
                            if let Some(tool) = handle_spotlight_action(
                                act,
                                &mut catalog,
                                &mut spot_pop,
                                spot_hwnd,
                                &mut island_view,
                                &sleep_fail_tx,
                            ) {
                                dispatch_quick_tool_action(tool, true, &mut screen_tool_ctx!());
                            }
                            force_island_render = true;
                        }
                    }
                }
                UiEvent::SpotClick(x, y) => {
                    let act = spot_pop.as_mut().and_then(|sv| sv.on_click(x, y));
                    if let Some(act) = act {
                        requeue_interrupted_notification(
                            matches!(
                                act,
                                SpotlightAction::CopyMath(_) | SpotlightAction::CopyConversion(_)
                            ) && island_view.has_notification_toast(),
                            &mut active_notif,
                            &mut pending_notifs,
                            &mut resume_pending_notif,
                        );
                        if let Some(tool) = handle_spotlight_action(
                            act,
                            &mut catalog,
                            &mut spot_pop,
                            spot_hwnd,
                            &mut island_view,
                            &sleep_fail_tx,
                        ) {
                            dispatch_quick_tool_action(tool, true, &mut screen_tool_ctx!());
                        }
                        force_island_render = true;
                    }
                }
                UiEvent::SpotlightRightClick(x, y) => {
                    let entry = spot_pop.view.as_ref().and_then(|sv| sv.app_entry_at(x, y));
                    if let Some((target, name)) = entry {
                        let spot_scale = HIT_STATE.with(|h| h.borrow().spot_scale);
                        let cursor_pt = cursor_screen_point_or_fallback(spot_hwnd, x, y, spot_scale);
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        close_stats_popup(&mut stats_pop, stats_hwnd);

                        let item = build_context_menu_item(&dock_items, &catalog, &target, &name);
                        let (target_mon, target_dpi) = monitor_and_dpi_for_point(cursor_pt, mon);
                        let was_none = app_menu_pop.view.is_none();
                        if let Some(amv) = app_menu_pop.get_or_init(|| {
                            AppMenuPopupView::new(
                                &gfx,
                                app_menu_hwnd,
                                target_dpi,
                                cfg.acrylic_backdrop,
                            )
                        }) {
                            if was_none {
                                sync_all_popup_backdrops(&cfg, &popup_hwnds);
                            }
                            let is_start_pinned = catalog.is_start_pinned(&item);
                            amv.open_for(&gfx, item, is_start_pinned);
                            app_menu_pending_deactivate = false;
                            overlay_opened_at = Instant::now();
                            show_sized_app_menu_at_point(
                                app_menu_hwnd,
                                amv,
                                target_mon.work,
                                (cursor_pt.x, cursor_pt.y),
                                &cfg,
                                target_dpi,
                            );
                            amv.render(&cfg);
                        }
                    }
                }
                UiEvent::SpotPaint => {
                    if let Some(sv) = spot_pop.as_mut() {
                        if sv.visible {
                            sv.render(&gfx, &cfg, &mut catalog);
                        }
                    }
                }
                UiEvent::SpotDeactivate => {
                    if overlay_opened_at.elapsed() >= Duration::from_millis(260) {
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                    }
                }
                UiEvent::ClipMouseMove(x, y) => {
                    if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                        if cv.on_mouse_move(x, y) {
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::ClipMouseLeave => {
                    if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                        if cv.on_mouse_leave() {
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::ClipWheel(delta) => {
                    if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                        if cv.on_wheel(delta) {
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::ClipChar(ch) => {
                    if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                        if cv.on_char(ch) {
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::ClipKey { vk, ctrl, shift } => {
                    if vk == VK_ESCAPE.0 {
                        clip_pop.close(clip_hwnd, |v| v.visible = false);
                        clip_pending_deactivate = false;
                        clipboard_prev_fg = None;
                    } else if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                        let (dirty, action) = cv.on_key(vk, ctrl, shift);
                        if let Some(act) = action {
                            handle_clipboard_action(
                                act,
                                &mut clip_pop,
                                clip_hwnd,
                                &mut clip_pending_deactivate,
                                &mut clipboard_prev_fg,
                                &mut shelf_store,
                                &mut island_view,
                                &cfg,
                                &gfx,
                                &mut force_island_render,
                            );
                        } else if dirty {
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::ClipClick(x, y) => {
                    if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                        let (dirty, action) = cv.on_click(x, y);
                        if let Some(act) = action {
                            handle_clipboard_action(
                                act,
                                &mut clip_pop,
                                clip_hwnd,
                                &mut clip_pending_deactivate,
                                &mut clipboard_prev_fg,
                                &mut shelf_store,
                                &mut island_view,
                                &cfg,
                                &gfx,
                                &mut force_island_render,
                            );
                        } else if dirty {
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::ClipPaint => {
                    if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                        cv.render(&gfx, &cfg, &shelf_store);
                    }
                }
                UiEvent::ClipActivate => {
                    clip_pending_deactivate = false;
                }
                UiEvent::ClipDeactivate => {
                    if clip_pop.is_visible(|v| v.visible) {
                        let clip_is_foreground = unsafe { GetForegroundWindow() == clip_hwnd };
                        match classify_clip_deactivate(
                            overlay_opened_at.elapsed(),
                            clip_is_foreground,
                        ) {
                            ClipDeactivateAction::DeferPending => {
                                clip_pending_deactivate = true;
                            }
                            ClipDeactivateAction::CloseNow => {
                                clip_pop.close(clip_hwnd, |v| v.visible = false);
                                clip_pending_deactivate = false;
                                clipboard_prev_fg = None;
                            }
                            ClipDeactivateAction::KeepOpen => {
                                clip_pending_deactivate = false;
                            }
                        }
                    } else {
                        clip_pending_deactivate = false;
                    }
                }
                UiEvent::RunMouseMove(x, y) => {
                    if !browse_in_progress {
                        if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                            if rv.set_mouse(Some((x, y))) {
                                rv.render(&gfx, &cfg);
                            }
                        }
                    }
                }
                UiEvent::RunMouseLeave => {
                    if !browse_in_progress {
                        if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                            if rv.set_mouse(None) {
                                rv.render(&gfx, &cfg);
                            }
                        }
                    }
                }
                UiEvent::RunMouseDown(x, y) => {
                    if !browse_in_progress {
                        if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                            if rv.on_mouse_down(x, y) {
                                rv.render(&gfx, &cfg);
                            }
                        }
                    }
                }
                UiEvent::RunMouseUp(x, y) => {
                    if !browse_in_progress {
                        let (act, changed) = run_pop
                            .as_mut()
                            .filter(|v| v.visible)
                            .map(|rv| rv.on_mouse_up(x, y))
                            .unwrap_or((None, false));
                        if let Some(act) = act {
                            handle_run_action(
                                act,
                                &mut run_pop,
                                run_hwnd,
                                &gfx,
                                &cfg,
                                &browse_tx,
                                &mut browse_in_progress,
                                &mut browse_generation,
                            );
                        } else if changed {
                            if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                                rv.render(&gfx, &cfg);
                            }
                        }
                    }
                }
                UiEvent::RunChar(ch) => {
                    if !browse_in_progress {
                        if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                            rv.on_char(ch);
                            rv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::RunKey { vk, ctrl, shift } => {
                    if !browse_in_progress {
                        if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                            if vk == VK_ESCAPE.0 {
                                close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                            } else if vk == VK_RETURN.0 {
                                if let Some(act) = rv.submit(ctrl && shift) {
                                    handle_run_action(
                                        act,
                                        &mut run_pop,
                                        run_hwnd,
                                        &gfx,
                                        &cfg,
                                        &browse_tx,
                                        &mut browse_in_progress,
                                        &mut browse_generation,
                                    );
                                }
                            } else if vk == VK_TAB.0 || vk == VK_RIGHT.0 {
                                if rv.accept_autocomplete() {
                                    rv.render(&gfx, &cfg);
                                }
                            } else if vk == VK_UP.0 {
                                rv.move_selection(-1);
                                rv.render(&gfx, &cfg);
                            } else if vk == VK_DOWN.0 {
                                rv.move_selection(1);
                                rv.render(&gfx, &cfg);
                            } else if ctrl && vk == VK_A.0 {
                                rv.on_select_all();
                                rv.render(&gfx, &cfg);
                            } else if ctrl && vk == VK_V.0 {
                                if let Some(clip) = read_clipboard_text() {
                                    rv.on_paste(&clip);
                                    rv.render(&gfx, &cfg);
                                }
                            }
                        }
                    }
                }
                UiEvent::RunPaint => {
                    if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                        rv.render(&gfx, &cfg);
                    }
                }
                UiEvent::RunDeactivate => {
                    if !browse_in_progress && overlay_opened_at.elapsed() >= Duration::from_millis(260)
                    {
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                    }
                }
                UiEvent::TrayMouseMove(x, y) => {
                    if let Some(tv) = tray_pop.as_mut() {
                        tv.set_mouse(Some((x, y)));
                        if tv.visible {
                            tv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::TrayMouseLeave => {
                    if let Some(tv) = tray_pop.as_mut() {
                        tv.set_mouse(None);
                        if tv.visible {
                            tv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::TrayClick(x, y) => {
                    let act = tray_pop.as_mut().and_then(|tv| tv.on_click(x, y));
                    if let Some(act) = act {
                        match act {
                            TrayAction::OpenApp(path) => {
                                close_tray_popup(&mut tray_pop, tray_hwnd);
                                open_tray_app(&path);
                            }
                            TrayAction::InvokeNativeContextMenu { .. } => {}
                            TrayAction::ForceStopApp(path, name) => {
                                let count = force_stop_tray_app(&path);
                                std::thread::sleep(Duration::from_millis(120));
                                if let Some(tv) = tray_pop.as_mut() {
                                    tv.refresh();
                                    if tv.visible {
                                        show_sized_tray_popup(
                                            tray_hwnd,
                                            tv,
                                            mon.work,
                                            mon.bounds,
                                            (dock_origin_x, dock_origin_y),
                                            &dock_view,
                                            &cfg,
                                            dpi_scale,
                                            tray_w_px,
                                        );
                                        tv.render(&gfx, &cfg);
                                    }
                                }
                                let sub = if count > 0 {
                                    format!("Closed {} ({} proc)", name, count)
                                } else {
                                    format!("Could not stop {} (elevated)", name)
                                };
                                requeue_interrupted_notification(
                                    island_view.has_notification_toast(),
                                    &mut active_notif,
                                    &mut pending_notifs,
                                    &mut resume_pending_notif,
                                );
                                island_view.post_toast("System Tray".into(), sub, 2400);
                                force_island_render = true;
                            }
                            TrayAction::OpenNativeOverflow => {
                                close_tray_popup(&mut tray_pop, tray_hwnd);
                                taskbar_guard.pause_hide_for(Duration::from_secs(6));
                                send_win_b();
                            }
                            TrayAction::Dismiss => {
                                close_tray_popup(&mut tray_pop, tray_hwnd);
                            }
                        }
                    } else if let Some(tv) = tray_pop.as_mut() {
                        if tv.visible {
                            if (tv.desired_height() - tv.h).abs() > 0.5 {
                                show_sized_tray_popup(
                                    tray_hwnd,
                                    tv,
                                    mon.work,
                                    mon.bounds,
                                    (dock_origin_x, dock_origin_y),
                                    &dock_view,
                                    &cfg,
                                    dpi_scale,
                                    tray_w_px,
                                );
                            }
                            tv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::TrayRightClick(x, y) => {
                    let act = tray_pop.as_mut().and_then(|tv| tv.on_right_click(x, y));
                    if let Some(TrayAction::InvokeNativeContextMenu {
                        target,
                        exe_path,
                        app_idx,
                    }) = act
                    {
                        let mut pt = POINT::default();
                        if unsafe { GetCursorPos(&mut pt).is_err() } {
                            let mut rect = RECT::default();
                            if unsafe { GetWindowRect(tray_hwnd, &mut rect).is_ok() } {
                                pt.x = rect.left + (x * dpi_scale).round() as i32;
                                pt.y = rect.top + (y * dpi_scale).round() as i32;
                            }
                        }
                        if invoke_native_tray_context_menu(&target, &exe_path, pt.x, pt.y) {
                            close_tray_popup(&mut tray_pop, tray_hwnd);
                        } else if let Some(tv) = tray_pop.as_mut() {
                            tv.open_context_menu(app_idx);
                            if tv.visible {
                                show_sized_tray_popup(
                                    tray_hwnd,
                                    tv,
                                    mon.work,
                                    mon.bounds,
                                    (dock_origin_x, dock_origin_y),
                                    &dock_view,
                                    &cfg,
                                    dpi_scale,
                                    tray_w_px,
                                );
                                tv.render(&gfx, &cfg);
                            }
                        }
                    } else if let Some(tv) = tray_pop.as_mut() {
                        if tv.visible {
                            if (tv.desired_height() - tv.h).abs() > 0.5 {
                                show_sized_tray_popup(
                                    tray_hwnd,
                                    tv,
                                    mon.work,
                                    mon.bounds,
                                    (dock_origin_x, dock_origin_y),
                                    &dock_view,
                                    &cfg,
                                    dpi_scale,
                                    tray_w_px,
                                );
                            }
                            tv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::TrayWheel(delta) => {
                    if let Some(tv) = tray_pop.as_mut() {
                        tv.on_wheel(delta);
                        if tv.visible {
                            tv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::TrayKey(vk) => {
                    let act = tray_pop.as_mut().and_then(|tv| tv.on_key_down(vk));
                    if matches!(act, Some(TrayAction::Dismiss)) {
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                    } else if vk == VK_ESCAPE.0 {
                        if let Some(tv) = tray_pop.as_mut().filter(|v| v.visible) {
                            if (tv.desired_height() - tv.h).abs() > 0.5 {
                                show_sized_tray_popup(
                                    tray_hwnd,
                                    tv,
                                    mon.work,
                                    mon.bounds,
                                    (dock_origin_x, dock_origin_y),
                                    &dock_view,
                                    &cfg,
                                    dpi_scale,
                                    tray_w_px,
                                );
                            }
                            tv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::TrayPaint => {
                    if let Some(tv) = tray_pop.as_mut() {
                        if tv.visible {
                            tv.render(&gfx, &cfg);
                        }
                    }
                }
                UiEvent::TrayDeactivate => {
                    if tray_pop.is_visible(|v| v.visible)
                        && unsafe { GetForegroundWindow() != tray_hwnd }
                    {
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                    }
                }
                UiEvent::TrayClose => {
                    close_tray_popup(&mut tray_pop, tray_hwnd);
                }
                UiEvent::AudioMouseMove(x, y) => {
                    if let Some(av) = audio_pop.as_mut().filter(|v| v.visible) {
                        let prev_brightness = last_audio_brightness;
                        let changed = av.on_mouse_move(x, y, &mut audio, &brightness);
                        let actions = av.drain_actions();
                        if !actions.is_empty() {
                            handle_audio_actions(
                                &actions,
                                &mut cfg,
                                &brightness,
                                &monitors_ctrl,
                                &mut audio_dirty,
                            );
                        }
                        if changed {
                            audio_state = audio.poll().0;
                            last_audio_brightness = brightness.percent();
                            if let Some(pct) =
                                brightness_hud.on_slider_changed(prev_brightness, last_audio_brightness)
                            {
                                if island_hud_allowed(&cfg) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    island_view.post_brightness_hud(pct);
                                    force_island_render = true;
                                }
                            }
                            force_dock_render = true;
                        }
                        audio_dirty = true;
                    }
                }
                UiEvent::AudioMouseLeave => {
                    if let Some(av) = audio_pop.as_mut() {
                        av.on_mouse_leave();
                        if av.visible {
                            audio_dirty = true;
                        }
                    }
                }
                UiEvent::AudioMouseDown(x, y) => {
                    if let Some(av) = audio_pop.as_mut().filter(|v| v.visible) {
                        let prev_brightness = last_audio_brightness;
                        if av.on_mouse_down(x, y, &mut audio, &brightness) {
                            let actions = av.drain_actions();
                            if !actions.is_empty() {
                                handle_audio_actions(
                                    &actions,
                                    &mut cfg,
                                    &brightness,
                                    &monitors_ctrl,
                                    &mut audio_dirty,
                                );
                            }
                            audio_state = audio.poll().0;
                            last_audio_brightness = brightness.percent();
                            if let Some(pct) =
                                brightness_hud.on_slider_changed(prev_brightness, last_audio_brightness)
                            {
                                if island_hud_allowed(&cfg) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    island_view.post_brightness_hud(pct);
                                    force_island_render = true;
                                }
                            }
                            force_dock_render = true;
                        }
                        audio_dirty = true;
                    }
                }
                UiEvent::AudioMouseUp(x, y) => {
                    let Some(av) = audio_pop.as_mut().filter(|v| v.visible) else {
                        continue;
                    };
                    let was_devices_tab = av.is_devices_tab();
                    let outcome = av.on_mouse_up(x, y, &mut audio, &quick_controls);
                    let now_devices_tab = av.is_devices_tab();
                    if !was_devices_tab && now_devices_tab {
                        av.set_battery_devices(
                            battery_health,
                            cached_connected_batteries.clone(),
                        );
                        av.set_connected_peripherals(cached_connected_peripherals.clone());
                        stats_worker.request_sample_with(false, false, false, true);
                        last_stats_poll = Instant::now();
                        prev_sample_battery_rate = true;
                    } else if was_devices_tab && !now_devices_tab {
                        let other_detailed_open =
                            (dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
                                && island_view.expanded
                                && matches!(
                                    island_view.current_page(),
                                    IslandPage::Stats | IslandPage::Battery
                                ))
                                || stats_pop.as_mut().is_some_and(|v| {
                                    v.visible && v.current_tab() == StatsTab::Monitor
                                });
                        if !other_detailed_open {
                            stats_worker.cancel_battery_rate_request();
                            prev_sample_battery_rate = false;
                        }
                    }
                    let actions = av.drain_actions();
                    if !actions.is_empty() {
                        handle_audio_actions(
                            &actions,
                            &mut cfg,
                            &brightness,
                            &monitors_ctrl,
                            &mut audio_dirty,
                        );
                    }
                    audio_state = audio.poll().0;
                    mic_mon.request_refresh();
                    last_audio_brightness = brightness.percent();
                    force_dock_render = true;
                    match outcome {
                        AudioPopupOutcome::OpenSoundSettings => {
                            close_audio_popup(&mut audio_pop, audio_hwnd);
                            launch_target("ms-settings:sound");
                        }
                        AudioPopupOutcome::ToggleDnd => {
                            toggle_dnd(
                                &mut cfg,
                                &mut island_view,
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                                &mut pending_manual_update_toast,
                                &mut force_island_render,
                                &audio_pop,
                                &mut audio_dirty,
                            );
                        }
                        AudioPopupOutcome::CycleAwake => {
                            cycle_awake(
                                &mut awake_ctrl,
                                &cfg,
                                &mut island_view,
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                                &mut force_island_render,
                                &mut audio_pop,
                                &mut audio_dirty,
                            );
                            last_awake_badge_sync = Instant::now();
                        }
                        AudioPopupOutcome::StartColorPicker => {
                            close_audio_popup(&mut audio_pop, audio_hwnd);
                            start_screen_tool(
                                ScreenToolMode::ColorPicker,
                                true,
                                &mut screen_tool_ctx!(),
                            );
                        }
                        AudioPopupOutcome::StartRegionSnip => {
                            close_audio_popup(&mut audio_pop, audio_hwnd);
                            start_screen_tool(
                                ScreenToolMode::RegionSnip,
                                true,
                                &mut screen_tool_ctx!(),
                            );
                        }
                        AudioPopupOutcome::StartTextExtract => {
                            close_audio_popup(&mut audio_pop, audio_hwnd);
                            start_screen_tool(
                                ScreenToolMode::TextExtract,
                                true,
                                &mut screen_tool_ctx!(),
                            );
                        }
                        AudioPopupOutcome::MicMuteToggled(next_muted) => {
                            mic_usage.muted = next_muted;
                            island_view.set_mic_usage(mic_usage.clone());
                            requeue_interrupted_notification(
                                island_view.has_notification_toast(),
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                            );
                            island_view.post_mic_hud(
                                mic_usage.app_name.as_deref(),
                                next_muted,
                                false,
                            );
                            force_island_render = true;
                            if audio_pop.is_visible(|v| v.visible) {
                                audio_dirty = true;
                            }
                        }
                        AudioPopupOutcome::None => {
                            if audio_pop.is_visible(|v| v.visible) {
                                audio_dirty = true;
                            }
                        }
                    }
                }
                UiEvent::AudioCancelDrag => {
                    if let Some(av) = audio_pop.as_mut() {
                        av.cancel_drag();
                        if av.visible {
                            audio_dirty = true;
                        }
                    }
                }
                UiEvent::AudioWheel(delta) => {
                    if let Some(av) = audio_pop.as_mut().filter(|v| v.visible) {
                        if av.on_scroll(delta as f32) {
                            audio_dirty = true;
                        }
                    }
                }
                UiEvent::AudioChar(ch) => {
                    if let Some(av) = audio_pop
                        .as_mut()
                        .filter(|v| v.visible && v.has_password_prompt())
                    {
                        if av.on_char(ch) {
                            audio_dirty = true;
                        }
                    }
                }
                UiEvent::AudioKey(vk) => {
                    if let Some(av) = audio_pop
                        .as_mut()
                        .filter(|v| v.visible && v.has_password_prompt())
                    {
                        if vk == VK_RETURN.0 {
                            if av.submit_password(&quick_controls) {
                                audio_dirty = true;
                            }
                            continue;
                        }
                        if vk == VK_ESCAPE.0 {
                            if av.cancel_password() {
                                audio_dirty = true;
                            }
                            continue;
                        }
                    }
                    if vk == VK_ESCAPE.0 {
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                    }
                }
                UiEvent::AudioPaint => {
                    if audio_pop.is_visible(|v| v.visible) {
                        last_audio_brightness = brightness.percent();
                        audio_dirty = true;
                    }
                }
                UiEvent::AudioDeactivate => {
                    if overlay_opened_at.elapsed() >= Duration::from_millis(260) {
                        if let Some(av) = audio_pop.as_mut() {
                            av.cancel_drag();
                        }
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                    }
                }
                UiEvent::ClockMouseMove(x, y) => {
                    if let Some(cv) = clock_pop.as_mut() {
                        cv.set_mouse(Some((x, y)));
                        if cv.visible {
                            cv.render(&cfg);
                        }
                    }
                }
                UiEvent::ClockMouseLeave => {
                    if let Some(cv) = clock_pop.as_mut() {
                        cv.set_mouse(None);
                        if cv.visible {
                            cv.render(&cfg);
                        }
                    }
                }
                UiEvent::ClockClick(x, y) => {
                    let mut pending: Option<CalendarUiEvent> = None;
                    if let Some(cv) = clock_pop.as_mut().filter(|cv| cv.visible) {
                        let is_active = unsafe {
                            let _ = SetForegroundWindow(clock_hwnd);
                            let _ = SetFocus(clock_hwnd);
                            GetForegroundWindow() == clock_hwnd
                        };
                        let active_changed = cv.set_window_active(is_active);
                        if cv.on_click(x, y) || active_changed {
                            cv.render(&cfg);
                        }
                        pending = cv.take_event();
                    }
                    match pending {
                        Some(CalendarUiEvent::OpenMemoEditor((y, m, d))) => {
                            push_event(UiEvent::OpenMemoEditor(y, m, d));
                        }
                        Some(CalendarUiEvent::OpenMemoDetail(id)) => {
                            push_event(UiEvent::OpenMemoDetail(id, true));
                        }
                        None => {}
                    }
                }
                UiEvent::ClockWheel(delta) => {
                    if let Some(cv) = clock_pop.as_mut() {
                        if cv.visible && cv.on_wheel(delta) {
                            cv.render(&cfg);
                        }
                    }
                }
                UiEvent::ClockChar(ch) => {
                    if let Some(cv) = clock_pop.as_mut() {
                        if cv.visible && cv.on_char(ch) {
                            cv.render(&cfg);
                        }
                    }
                }
                UiEvent::ClockKey(vk) => {
                    if vk == VK_ESCAPE.0 {
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                    } else if vk == VK_RETURN.0 {
                        if let Some(cv) = clock_pop.as_mut() {
                            if cv.visible && cv.on_enter() {
                                cv.render(&cfg);
                            }
                        }
                    }
                }
                UiEvent::ClockPaint => {
                    if let Some(cv) = clock_pop.as_mut() {
                        if cv.visible {
                            cv.render(&cfg);
                        }
                    }
                }
                UiEvent::ClockActivate => {
                    if let Some(cv) = clock_pop.as_mut().filter(|cv| cv.visible) {
                        let is_active = unsafe {
                            GetForegroundWindow() == clock_hwnd || GetFocus() == clock_hwnd
                        };
                        if cv.set_window_active(is_active) {
                            cv.render(&cfg);
                        }
                    }
                }
                UiEvent::ClockDeactivate => {
                    if clock_pop.is_visible(|cv| cv.visible) {
                        let clock_is_foreground = unsafe { GetForegroundWindow() == clock_hwnd };
                        if should_close_clock_on_deactivate(
                            overlay_opened_at.elapsed(),
                            clock_is_foreground,
                        ) {
                            clock_pop.close(clock_hwnd, |cv| {
                                cv.set_window_active(false);
                                cv.visible = false;
                            });
                        } else if let Some(cv) = clock_pop.as_mut() {
                            if cv.set_window_active(clock_is_foreground) {
                                cv.render(&cfg);
                            }
                        }
                    }
                }
                UiEvent::MemoDlgMouseMove(x, y) => {
                    if let Some(dv) = memo_dlg_pop.as_mut().filter(|dv| dv.visible) {
                        dv.set_mouse(Some((x, y)));
                        dv.render(&cfg);
                    }
                }
                UiEvent::MemoDlgMouseLeave => {
                    if let Some(dv) = memo_dlg_pop.as_mut().filter(|dv| dv.visible) {
                        dv.set_mouse(None);
                        dv.render(&cfg);
                    }
                }
                UiEvent::MemoDlgClick(x, y) => {
                    let ev = memo_dlg_pop
                        .as_mut()
                        .filter(|dv| dv.visible)
                        .map(|dv| dv.on_click(x, y))
                        .unwrap_or(MemoDialogEvent::None);
                    handle_memo_dialog_event(
                        ev,
                        &mut memo_dlg_pop,
                        memo_dlg_hwnd,
                        &mut clock_pop,
                        clock_hwnd,
                        &mut island_view,
                        &cfg,
                        &mut force_island_render,
                        &mut overlay_opened_at,
                    );
                }
                UiEvent::MemoDlgChar(ch) => {
                    let ev = memo_dlg_pop
                        .as_mut()
                        .filter(|dv| dv.visible)
                        .map(|dv| dv.on_char(ch))
                        .unwrap_or(MemoDialogEvent::None);
                    handle_memo_dialog_event(
                        ev,
                        &mut memo_dlg_pop,
                        memo_dlg_hwnd,
                        &mut clock_pop,
                        clock_hwnd,
                        &mut island_view,
                        &cfg,
                        &mut force_island_render,
                        &mut overlay_opened_at,
                    );
                }
                UiEvent::MemoDlgKey(vk) => {
                    let ev = memo_dlg_pop
                        .as_mut()
                        .filter(|dv| dv.visible)
                        .map(|dv| dv.on_key(vk))
                        .unwrap_or(MemoDialogEvent::None);
                    handle_memo_dialog_event(
                        ev,
                        &mut memo_dlg_pop,
                        memo_dlg_hwnd,
                        &mut clock_pop,
                        clock_hwnd,
                        &mut island_view,
                        &cfg,
                        &mut force_island_render,
                        &mut overlay_opened_at,
                    );
                }
                UiEvent::MemoDlgPaint => {
                    if let Some(dv) = memo_dlg_pop.as_mut().filter(|dv| dv.visible) {
                        dv.render(&cfg);
                    }
                }
                UiEvent::MemoDlgActivate | UiEvent::MemoDlgDeactivate => {
                    let is_active = unsafe {
                        GetForegroundWindow() == memo_dlg_hwnd || GetFocus() == memo_dlg_hwnd
                    };
                    if let Some(dv) = memo_dlg_pop.as_mut().filter(|dv| dv.visible) {
                        if dv.set_window_active(is_active) {
                            dv.render(&cfg);
                        }
                    }
                }
                UiEvent::OpenMemoEditor(y, m, d) => {
                    let was_none = memo_dlg_pop.view.is_none();
                    let mut opened = false;
                    if let Some(dv) = memo_dlg_pop.get_or_init(|| {
                        MemoDialogView::new(
                            &gfx,
                            memo_dlg_hwnd,
                            memo_dialog_scale,
                            cfg.acrylic_backdrop,
                        )
                    }) {
                        if was_none {
                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                        }
                        dv.open_edit((y, m, d));
                        opened = true;
                    }
                    if opened {
                        let (px, py) = memo_dialog_anchor(
                            &clock_pop,
                            clock_hwnd,
                            mon.work,
                            island_x,
                            island_y,
                            island_w_px,
                            island_h_px,
                            memo_dialog_w_px,
                            memo_dialog_h_px,
                            dpi_scale,
                        );
                        overlay_opened_at = Instant::now();
                        show_overlay(
                            memo_dlg_hwnd,
                            px,
                            py,
                            memo_dialog_w_px,
                            memo_dialog_h_px,
                            &cfg,
                        );
                        if let Some(dv) = memo_dlg_pop.as_mut() {
                            let is_active = unsafe {
                                GetForegroundWindow() == memo_dlg_hwnd
                                    || GetFocus() == memo_dlg_hwnd
                            };
                            dv.set_window_active(is_active);
                            dv.render(&cfg);
                        }
                    }
                }
                UiEvent::OpenMemoDetail(id, from_cal) => {
                    let was_none = memo_dlg_pop.view.is_none();
                    let mut opened = false;
                    if let Some(dv) = memo_dlg_pop.get_or_init(|| {
                        MemoDialogView::new(
                            &gfx,
                            memo_dlg_hwnd,
                            memo_dialog_scale,
                            cfg.acrylic_backdrop,
                        )
                    }) {
                        if was_none {
                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                        }
                        opened = dv.open_detail(id);
                    }
                    if !opened {
                        if let Some(dv) = memo_dlg_pop.as_mut() {
                            dv.visible = false;
                        }
                        hide_overlay(memo_dlg_hwnd);
                        memo_dlg_pop.mark_closed();
                        refresh_memo_views_after_dialog(
                            &mut island_view,
                            &mut clock_pop,
                            &cfg,
                            &mut force_island_render,
                        );
                        continue;
                    }
                    let (px, py) = memo_dialog_anchor(
                        &clock_pop,
                        clock_hwnd,
                        mon.work,
                        island_x,
                        island_y,
                        island_w_px,
                        island_h_px,
                        memo_dialog_w_px,
                        memo_dialog_h_px,
                        dpi_scale,
                    );
                    overlay_opened_at = Instant::now();
                    show_overlay(
                        memo_dlg_hwnd,
                        px,
                        py,
                        memo_dialog_w_px,
                        memo_dialog_h_px,
                        &cfg,
                    );
                    if let Some(dv) = memo_dlg_pop.as_mut() {
                        let is_active = unsafe {
                            GetForegroundWindow() == memo_dlg_hwnd || GetFocus() == memo_dlg_hwnd
                        };
                        dv.set_window_active(is_active);
                        dv.render(&cfg);
                    }
                }
                UiEvent::OpenCalendarPopup => {
                    // 复用日历弹窗，但点击日期直接打开独立备忘录编辑窗口（v35 行为）。
                    if clock_pop.is_visible(|v| v.visible) {
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                    }
                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                    close_stack_popup(&mut stack_pop, stack_hwnd);
                    start_pop.close(start_hwnd, |v| v.visible = false);
                    spot_pop.close(spot_hwnd, |v| v.visible = false);
                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                    close_tray_popup(&mut tray_pop, tray_hwnd);
                    close_audio_popup(&mut audio_pop, audio_hwnd);
                    close_stats_popup(&mut stats_pop, stats_hwnd);
                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                    let was_none = clock_pop.view.is_none();
                    if let Some(cv) = clock_pop.get_or_init(|| {
                        ClockPopupView::new(&gfx, clock_hwnd, clock_scale, cfg.acrylic_backdrop)
                    }) {
                        if was_none {
                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                        }
                        cv.set_open_editor_on_date(true);
                        cv.reload_notes();
                        cv.reset_to_today();
                        cv.visible = true;
                        overlay_opened_at = Instant::now();
                        let fallback = hotkey_dock_fallback_anchor(&dock_view, &cfg);
                        let anchor = dock_action_anchor_screen(
                            (dock_origin_x, dock_origin_y),
                            &dock_view,
                            DockAction::ToggleClockPopup,
                            fallback,
                            dpi_scale,
                        );
                        let (cx, cy) = anchor_popup_to_dock(
                            mon.work,
                            mon.bounds,
                            cfg.dock_position,
                            cfg.dock_height,
                            cfg.dock_bottom_gap,
                            12.0,
                            anchor,
                            clock_w_px,
                            clock_h_px,
                            dpi_scale,
                        );
                        show_overlay(clock_hwnd, cx, cy, clock_w_px, clock_h_px, &cfg);
                        let is_active = unsafe {
                            GetForegroundWindow() == clock_hwnd || GetFocus() == clock_hwnd
                        };
                        cv.set_window_active(is_active);
                        cv.render(&cfg);
                    }
                }
                UiEvent::StatsMouseMove(x, y) => {
                    if let Some(sv) = stats_pop.as_mut() {
                        sv.set_mouse(Some((x, y)));
                        if sv.visible {
                            stats_dirty = true;
                        }
                    }
                }
                UiEvent::StatsMouseLeave => {
                    if let Some(sv) = stats_pop.as_mut() {
                        sv.set_mouse(None);
                        if sv.visible {
                            stats_dirty = true;
                        }
                    }
                }
                UiEvent::StatsMouseDown(x, y) => {
                    if let Some(sv) = stats_pop.as_mut().filter(|sv| sv.visible) {
                        sv.on_mouse_down(x, y);
                        stats_dirty = true;
                    }
                }
                UiEvent::StatsClick(x, y) => {
                    let Some(sv) = stats_pop.as_mut().filter(|sv| sv.visible) else {
                        continue;
                    };
                    let Some(act) = sv.on_mouse_up(x, y) else {
                        stats_dirty = true;
                        continue;
                    };
                    match act {
                        StatsAction::OpenTaskManager => {
                            close_stats_popup(&mut stats_pop, stats_hwnd);
                            if !launch_system32_tool("taskmgr.exe") {
                                let mut notif = SystemNotification {
                                    id: -1003,
                                    event_id: 0,
                                    app_name: "ChalzDock".into(),
                                    title: "Could not open tool".into(),
                                    body: "Task Manager could not be launched.".into(),
                                    avatar_bgra: None,
                                    received_unix: now_unix_secs(),
                                };
                                if island_view.record_notification(&gfx, &mut notif)
                                    && !cfg.dnd_enabled
                                {
                                    enqueue_pending_notification(
                                        &mut pending_notifs,
                                        resume_pending_notif,
                                        notif,
                                    );
                                }
                            }
                            continue;
                        }
                        StatsAction::OpenResourceMonitor => {
                            close_stats_popup(&mut stats_pop, stats_hwnd);
                            if !launch_system32_tool("resmon.exe") {
                                let mut notif = SystemNotification {
                                    id: -1004,
                                    event_id: 0,
                                    app_name: "ChalzDock".into(),
                                    title: "Could not open tool".into(),
                                    body: "Resource Monitor could not be launched.".into(),
                                    avatar_bgra: None,
                                    received_unix: now_unix_secs(),
                                };
                                if island_view.record_notification(&gfx, &mut notif)
                                    && !cfg.dnd_enabled
                                {
                                    enqueue_pending_notification(
                                        &mut pending_notifs,
                                        resume_pending_notif,
                                        notif,
                                    );
                                }
                            }
                            continue;
                        }
                        StatsAction::ClearPrintQueue => {
                            let (removed, failed) = crate::sys::print_queue::clear_print_queue();
                            let body = if failed == 0 {
                                "Print queue cleared.".to_string()
                            } else {
                                format!("Print jobs: removed {removed}, {failed} failed.")
                            };
                            let mut notif = SystemNotification {
                                id: -1005,
                                event_id: 0,
                                app_name: "ChalzDock".into(),
                                title: "Print queue".into(),
                                body,
                                avatar_bgra: None,
                                received_unix: now_unix_secs(),
                            };
                            if island_view.record_notification(&gfx, &mut notif)
                                && !cfg.dnd_enabled
                            {
                                enqueue_pending_notification(
                                    &mut pending_notifs,
                                    resume_pending_notif,
                                    notif,
                                );
                            }
                            force_island_render = true;
                            continue;
                        }
                        StatsAction::SelectTab(tab) => {
                            sv.set_tab(tab);
                            if tab == StatsTab::Monitor {
                                sv.set_processes(stats_snap.top_memory_apps.clone());
                                stats_worker.request_sample_with(true, true, true, true);
                            } else if tab == StatsTab::Storage && storage_snap.drives.is_empty() {
                                storage_snap.drives = scan_drives();
                            }
                        }
                        StatsAction::RefreshDrivesIcon | StatsAction::ScanStorageButton => {
                            if pending_storage_scans == 0 && !storage_snap.cleaning {
                                storage_snap.last_freed_bytes = None;
                                storage_snap.scanning = true;
                                storage_svc.request_scan();
                                pending_storage_scans += 1;
                            }
                        }
                        StatsAction::ToggleCacheCategory(cat) => {
                            if let Some(info) = storage_snap
                                .categories
                                .iter_mut()
                                .find(|info| info.category == cat)
                            {
                                info.selected = !info.selected;
                            }
                        }
                        StatsAction::CleanSelectedCaches => {
                            if let Some(selected) =
                                try_begin_storage_clean(sv.current_tab(), &mut storage_snap)
                            {
                                storage_svc.request_clean(selected);
                            }
                        }
                        StatsAction::KillProcess(pids) => {
                            if !pids.is_empty() {
                                let closed = crate::sys::stats::terminate_processes(&pids);
                                sv.clear_pending_kill();
                                stats_worker.request_sample_with(true, true, true, true);
                                let body = if closed > 0 {
                                    tr!("Process ended.").to_string()
                                } else {
                                    tr!("Could not end process (elevated).").to_string()
                                };
                                let mut notif = SystemNotification {
                                    id: -1006,
                                    event_id: 0,
                                    app_name: "ChalzDock".into(),
                                    title: "System Monitor".into(),
                                    body,
                                    avatar_bgra: None,
                                    received_unix: now_unix_secs(),
                                };
                                if island_view.record_notification(&gfx, &mut notif)
                                    && !cfg.dnd_enabled
                                {
                                    enqueue_pending_notification(
                                        &mut pending_notifs,
                                        resume_pending_notif,
                                        notif,
                                    );
                                }
                                force_island_render = true;
                            }
                            continue;
                        }
                        StatsAction::CancelKill => {
                            sv.clear_pending_kill();
                        }
                    }
                    stats_dirty = true;
                }
                UiEvent::StatsWheel(delta) => {
                    if let Some(sv) = stats_pop.as_mut().filter(|v| v.visible) {
                        if sv.on_scroll(delta as f32) {
                            stats_dirty = true;
                        }
                    }
                }
                UiEvent::StatsKey(vk) => {
                    if vk == VK_ESCAPE.0 {
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                    }
                }
                UiEvent::StatsPaint => {
                    if stats_pop.is_visible(|v| v.visible) {
                        stats_dirty = true;
                    }
                }
                UiEvent::StatsDeactivate => {
                    if overlay_opened_at.elapsed() >= Duration::from_millis(260) {
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                    }
                }
                UiEvent::AppMenuMouseMove(x, y) => {
                    if let Some(amv) = app_menu_pop.as_mut() {
                        amv.set_mouse(Some((x, y)));
                        if amv.visible {
                            amv.render(&cfg);
                        }
                    }
                }
                UiEvent::AppMenuMouseLeave => {
                    if let Some(amv) = app_menu_pop.as_mut() {
                        amv.set_mouse(None);
                        if amv.visible {
                            amv.render(&cfg);
                        }
                    }
                }
                UiEvent::AppMenuClick(x, y) => {
                    let active_menu_item = app_menu_pop
                        .view
                        .as_ref()
                        .and_then(|amv| amv.current_item().cloned());
                    let act = app_menu_pop.as_mut().and_then(|amv| amv.on_click(x, y));
                    if let Some(act) = act {
                        app_menu_pending_deactivate = false;
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                        match act {
                            AppMenuAction::FocusWindow(raw) => {
                                let target_hwnd = HWND(raw as *mut std::ffi::c_void);
                                if let Some(item) =
                                    dock_items.iter().find(|it| it.hwnds.contains(&target_hwnd))
                                {
                                    if dock_badges.clear_for_item(item)
                                        && sync_dock_badges(
                                            &mut dock_view,
                                            dock_badges.counts(),
                                            cfg.dock_badges_enabled,
                                        )
                                    {
                                        force_dock_render = true;
                                    }
                                }
                                focus_window(target_hwnd);
                            }
                            AppMenuAction::LaunchNew(target) => {
                                launch_target(&target);
                            }
                            AppMenuAction::RunAsAdmin(path) => {
                                if !run_as_administrator(&path) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    island_view.post_toast(
                                        "Elevation Canceled".into(),
                                        "Could not launch as administrator".into(),
                                        2200,
                                    );
                                    force_island_render = true;
                                }
                            }
                            AppMenuAction::OpenFileLocation(path) => {
                                if !open_file_location(&path) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    island_view.post_toast(
                                        "File Not Found".into(),
                                        "Could not open file location".into(),
                                        2200,
                                    );
                                    force_island_render = true;
                                }
                            }
                            AppMenuAction::ToggleStartPin(id) => {
                                if let Some(item) = resolve_app_menu_item(
                                    &dock_items,
                                    active_menu_item.as_ref(),
                                    &id,
                                ) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    match apply_start_pin_toggle_with_saver(
                                        &mut cfg,
                                        &catalog,
                                        &item,
                                        |c| c.try_save(),
                                    ) {
                                        Ok((_pinned, title, body)) => {
                                            if let Some(sv) = spot_pop.as_mut() {
                                                sv.invalidate_catalog();
                                            }
                                            if let Some(stv) = start_pop.as_mut() {
                                                stv.invalidate_catalog();
                                            }
                                            island_view.post_toast(title, body, 2000);
                                        }
                                        Err(_) => {
                                            island_view.post_toast(
                                                "Could Not Save".into(),
                                                "Failed to save ChalzDock Start pin".into(),
                                                2600,
                                            );
                                        }
                                    }
                                    force_island_render = true;
                                }
                            }
                            AppMenuAction::TogglePin(id) => {
                                if let Some(item) = resolve_app_menu_item(
                                    &dock_items,
                                    active_menu_item.as_ref(),
                                    &id,
                                ) {
                                    requeue_interrupted_notification(
                                        island_view.has_notification_toast(),
                                        &mut active_notif,
                                        &mut pending_notifs,
                                        &mut resume_pending_notif,
                                    );
                                    let pin_count = pinned_apps.len();
                                    match apply_dock_pin_toggle_with_saver(
                                        &mut pinned_apps,
                                        &item,
                                        try_save_pinned_apps,
                                    ) {
                                        Ok(Some((_pinned, title, body))) => {
                                            island_view.post_toast(title, body, 2000);
                                            let running_wins = enumerate_running_windows();
                                            dock_items = merge_dock_items(
                                                &pinned_apps,
                                                &running_wins,
                                                &mut icon_cache,
                                            );
                                            last_dock_sig = dock_items_signature(&dock_items);
                                            if invalidate_scan_undo_after_manual_edit(
                                                pinned_apps.len() != pin_count,
                                                &mut scan_undo_backup,
                                            ) {
                                                refresh_scan_pinned_flags(
                                                    &mut scan_results,
                                                    &pinned_apps,
                                                );
                                                settings_dirty = true;
                                            }
                                            force_dock_render = true;
                                        }
                                        Ok(None) => {}
                                        Err(_) => {
                                            island_view.post_toast(
                                                "Could Not Save".into(),
                                                "Failed to save Dock pin".into(),
                                                2600,
                                            );
                                        }
                                    }
                                    force_island_render = true;
                                }
                            }
                            AppMenuAction::QuitApp(id) => {
                                if let Some(item) = resolve_app_menu_item(
                                    &dock_items,
                                    active_menu_item.as_ref(),
                                    &id,
                                ) {
                                    close_app_windows(&item);
                                }
                            }
                            AppMenuAction::Dismiss => {}
                        }
                    }
                }
                UiEvent::AppMenuKey(vk) => {
                    if vk == VK_ESCAPE.0 {
                        app_menu_pending_deactivate = false;
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                    }
                }
                UiEvent::AppMenuPaint => {
                    if let Some(amv) = app_menu_pop.as_mut() {
                        if amv.visible {
                            amv.render(&cfg);
                        }
                    }
                }
                UiEvent::AppMenuDeactivate => {
                    if app_menu_pop.is_visible(|v| v.visible) {
                        let app_menu_is_foreground =
                            unsafe { GetForegroundWindow() == app_menu_hwnd };
                        match classify_app_menu_deactivate(
                            overlay_opened_at.elapsed(),
                            app_menu_is_foreground,
                        ) {
                            AppMenuDeactivateAction::DeferPending => {
                                app_menu_pending_deactivate = true;
                            }
                            AppMenuDeactivateAction::KeepOpen => {
                                app_menu_pending_deactivate = false;
                            }
                            AppMenuDeactivateAction::CloseNow => {
                                app_menu_pending_deactivate = false;
                                app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                            }
                        }
                    } else {
                        app_menu_pending_deactivate = false;
                    }
                }
                UiEvent::PreviewMouseMove(x, y) => {
                    preview_state.cursor_in_preview = true;
                    preview_state.leave_since = None;
                    if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
                        if pv.view.on_mouse_move(x, y) {
                            pv.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::PreviewMouseLeave => {
                    preview_state.cursor_in_preview = false;
                    if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
                        if pv.view.on_mouse_leave() {
                            pv.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::PreviewMouseDown(x, y) => {
                    preview_state.cursor_in_preview = true;
                    preview_state.leave_since = None;
                    if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
                        if pv.view.on_mouse_down(x, y) {
                            pv.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::PreviewMouseUp(x, y) => {
                    let act = preview_pop
                        .as_mut()
                        .filter(|h| h.visible)
                        .and_then(|pv| pv.view.on_mouse_up(x, y));
                    if let Some(act) = act {
                        let shown_app_id = preview_state.shown_app_id.clone();
                        match act {
                            PreviewAction::FocusWindow(raw_hwnd) => {
                                let valid_target = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                );
                                close_preview_popup(
                                    &mut preview_pop,
                                    preview_hwnd,
                                    &mut preview_state,
                                );
                                if let Some(target) = valid_target {
                                    if let Some(item) = dock_items.iter().find(|it| {
                                        shown_app_id.as_deref() == Some(it.id.as_str())
                                            || it.hwnds.contains(&target)
                                    }) {
                                        if dock_badges.clear_for_item(item)
                                            && sync_dock_badges(
                                                &mut dock_view,
                                                dock_badges.counts(),
                                                cfg.dock_badges_enabled,
                                            )
                                        {
                                            force_dock_render = true;
                                        }
                                    }
                                    focus_window(target);
                                }
                            }
                            PreviewAction::ToggleAlwaysOnTop(raw_hwnd) => {
                                if let Some(target) = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                ) {
                                    if unsafe { IsHungAppWindow(target).as_bool() } {
                                        if island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Window not responding".into(),
                                                "Wait for app to respond".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                        continue;
                                    }
                                    let insert_after = if is_window_topmost(target) {
                                        HWND_NOTOPMOST
                                    } else {
                                        HWND_TOPMOST
                                    };
                                    let set_res = unsafe {
                                        SetWindowPos(
                                            target,
                                            insert_after,
                                            0,
                                            0,
                                            0,
                                            0,
                                            SWP_NOMOVE
                                                | SWP_NOSIZE
                                                | SWP_NOACTIVATE
                                                | SWP_ASYNCWINDOWPOS,
                                        )
                                    };
                                    if let Err(ref err) = set_res {
                                        if is_access_denied_error(err) && island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Elevated window".into(),
                                                "Cannot control admin window".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                    }
                                    if let Some(item) = shown_app_id.as_deref().and_then(|app_id| {
                                        dock_items
                                            .iter()
                                            .find(|it| {
                                                it.id == app_id
                                                    && it.is_running
                                                    && !it.hwnds.is_empty()
                                            })
                                            .cloned()
                                    }) {
                                        let anchor =
                                            preview_state.last_anchor_center.unwrap_or((
                                                mon.bounds.left + 200,
                                                mon.bounds.bottom - 40,
                                            ));
                                        show_or_update_preview_popup(
                                            &mut preview_pop,
                                            preview_hwnd,
                                            &mut preview_state,
                                            &item,
                                            anchor,
                                            mon.work,
                                            mon.bounds,
                                            dpi_scale,
                                            &gfx,
                                            &cfg,
                                            &popup_hwnds,
                                        );
                                    }
                                    last_win_poll = Instant::now() - Duration::from_millis(620);
                                } else {
                                    last_win_poll = Instant::now() - Duration::from_millis(1000);
                                    close_preview_popup(
                                        &mut preview_pop,
                                        preview_hwnd,
                                        &mut preview_state,
                                    );
                                }
                            }
                            PreviewAction::SnapLeft(raw_hwnd)
                            | PreviewAction::SnapRight(raw_hwnd) => {
                                let left = matches!(act, PreviewAction::SnapLeft(_));
                                let valid_target = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                );
                                close_preview_popup(
                                    &mut preview_pop,
                                    preview_hwnd,
                                    &mut preview_state,
                                );
                                if let Some(target) = valid_target {
                                    if unsafe { IsHungAppWindow(target).as_bool() } {
                                        if island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Window not responding".into(),
                                                "Wait for app to respond".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                    } else if let Err(SnapError::AccessDenied) =
                                        snap_window_half(target, left)
                                    {
                                        if island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Elevated window".into(),
                                                "Cannot control admin window".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                    }
                                }
                            }
                            PreviewAction::MinimizeWindow(raw_hwnd) => {
                                if let Some(target) = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                ) {
                                    unsafe {
                                        let _ = ShowWindowAsync(target, SW_MINIMIZE);
                                    }
                                    last_win_poll = Instant::now() - Duration::from_millis(620);
                                    if let Some(item) = shown_app_id.as_deref().and_then(|app_id| {
                                        dock_items
                                            .iter()
                                            .find(|it| {
                                                it.id == app_id
                                                    && it.is_running
                                                    && !it.hwnds.is_empty()
                                            })
                                            .cloned()
                                    }) {
                                        let anchor =
                                            preview_state.last_anchor_center.unwrap_or((
                                                mon.bounds.left + 200,
                                                mon.bounds.bottom - 40,
                                            ));
                                        show_or_update_preview_popup(
                                            &mut preview_pop,
                                            preview_hwnd,
                                            &mut preview_state,
                                            &item,
                                            anchor,
                                            mon.work,
                                            mon.bounds,
                                            dpi_scale,
                                            &gfx,
                                            &cfg,
                                            &popup_hwnds,
                                        );
                                    }
                                } else {
                                    last_win_poll = Instant::now() - Duration::from_millis(1000);
                                    close_preview_popup(
                                        &mut preview_pop,
                                        preview_hwnd,
                                        &mut preview_state,
                                    );
                                }
                            }
                            PreviewAction::CloseWindow(raw_hwnd) => {
                                if let Some(target) = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                ) {
                                    if unsafe { IsHungAppWindow(target).as_bool() } {
                                        if island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Window not responding".into(),
                                                "Wait for app to respond".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                        continue;
                                    }
                                    let post_res = unsafe {
                                        PostMessageW(target, WM_CLOSE, WPARAM(0), LPARAM(0))
                                    };
                                    if let Err(ref err) = post_res {
                                        if is_access_denied_error(err) && island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Elevated window".into(),
                                                "Cannot control admin window".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                    }
                                    // Trigger a fast follow-up window refresh so the preview updates
                                    // or closes immediately once the target window exits.
                                    last_win_poll = Instant::now() - Duration::from_millis(620);
                                    if preview_pop.is_visible(|h| h.visible && h.view.window_count() <= 1)
                                        && !unsafe { IsWindow(target).as_bool() }
                                    {
                                        close_preview_popup(
                                            &mut preview_pop,
                                            preview_hwnd,
                                            &mut preview_state,
                                        );
                                    }
                                } else {
                                    last_win_poll = Instant::now() - Duration::from_millis(1000);
                                    close_preview_popup(
                                        &mut preview_pop,
                                        preview_hwnd,
                                        &mut preview_state,
                                    );
                                }
                            }
                        }
                    } else if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
                        pv.render_now(&gfx, &cfg, 0.0);
                    }
                }
                UiEvent::PreviewPaint => {
                    if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
                        pv.view.sync_thumbnails(preview_hwnd, pv.dpi_scale);
                        pv.render_now(&gfx, &cfg, 0.0);
                    }
                }
                UiEvent::ExposeMouseMove(x, y) => {
                    if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                        if ep.view.on_mouse_move(x, y) {
                            ep.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::ExposeMouseLeave => {
                    if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                        if ep.view.on_mouse_leave() {
                            ep.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::ExposeMouseDown(x, y) => {
                    if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                        if ep.view.on_mouse_down(x, y) {
                            ep.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::ExposeMouseUp(x, y) => {
                    let act = expose_pop
                        .as_mut()
                        .filter(|h| h.visible)
                        .and_then(|ep| ep.view.on_mouse_up(x, y));
                    if let Some(act) = act {
                        let shown_app_id = expose_state.shown_app_id.clone();
                        match act {
                            ExposeAction::Dismiss => {
                                close_expose_popup(
                                    &mut expose_pop,
                                    expose_hwnd,
                                    &mut expose_state,
                                    false,
                                );
                            }
                            ExposeAction::FocusWindow(raw_hwnd) => {
                                let valid_target = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                );
                                close_expose_popup(
                                    &mut expose_pop,
                                    expose_hwnd,
                                    &mut expose_state,
                                    false,
                                );
                                if let Some(target) = valid_target {
                                    if let Some(item) = dock_items.iter().find(|it| {
                                        shown_app_id.as_deref() == Some(it.id.as_str())
                                            || it.hwnds.contains(&target)
                                    }) {
                                        if dock_badges.clear_for_item(item)
                                            && sync_dock_badges(
                                                &mut dock_view,
                                                dock_badges.counts(),
                                                cfg.dock_badges_enabled,
                                            )
                                        {
                                            force_dock_render = true;
                                        }
                                    }
                                    focus_window(target);
                                }
                            }
                            ExposeAction::CloseWindow(raw_hwnd) => {
                                // Revalidate against freshly enumerated running windows so a recycled
                                // HWND belonging to another process/app can never receive WM_CLOSE.
                                let fresh_running = enumerate_running_windows();
                                let fresh_items =
                                    merge_dock_items(&pinned_apps, &fresh_running, &mut icon_cache);
                                let next_sig = dock_items_signature(&fresh_items);
                                dock_items = fresh_items;
                                if next_sig != last_dock_sig {
                                    last_dock_sig = next_sig;
                                    force_dock_render = true;
                                }
                                if let Some(target) = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                ) {
                                    if unsafe { IsHungAppWindow(target).as_bool() } {
                                        if island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Window not responding".into(),
                                                "Wait for app to respond".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                        continue;
                                    }
                                    let post_res = unsafe {
                                        PostMessageW(target, WM_CLOSE, WPARAM(0), LPARAM(0))
                                    };
                                    if let Err(ref err) = post_res {
                                        if is_access_denied_error(err) && island_hud_allowed(&cfg) {
                                            requeue_interrupted_notification(
                                                island_view.has_notification_toast(),
                                                &mut active_notif,
                                                &mut pending_notifs,
                                                &mut resume_pending_notif,
                                            );
                                            island_view.post_toast(
                                                "Elevated window".into(),
                                                "Cannot control admin window".into(),
                                                2600,
                                            );
                                            force_island_render = true;
                                        }
                                    }
                                    // Trigger a fast window poll so Exposé refreshes or closes immediately
                                    last_win_poll = Instant::now() - Duration::from_millis(620);
                                    if expose_pop
                                        .is_visible(|h| h.visible && h.view.window_count() <= 2)
                                        && !unsafe { IsWindow(target).as_bool() }
                                    {
                                        close_expose_popup(
                                            &mut expose_pop,
                                            expose_hwnd,
                                            &mut expose_state,
                                            false,
                                        );
                                    }
                                } else {
                                    last_win_poll = Instant::now() - Duration::from_millis(1000);
                                    close_expose_popup(
                                        &mut expose_pop,
                                        expose_hwnd,
                                        &mut expose_state,
                                        false,
                                    );
                                }
                            }
                        }
                    } else if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                        ep.render_now(&gfx, &cfg, 0.0);
                    }
                }
                UiEvent::ExposeKey { vk, shift } => {
                    let key_res = expose_pop
                        .as_mut()
                        .filter(|h| h.visible)
                        .map(|ep| ep.view.on_key_down(vk, shift));
                    if let Some((needs_redraw, act)) = key_res {
                        match act {
                            Some(ExposeAction::Dismiss) => {
                                close_expose_popup(
                                    &mut expose_pop,
                                    expose_hwnd,
                                    &mut expose_state,
                                    false,
                                );
                            }
                            Some(ExposeAction::FocusWindow(raw_hwnd)) => {
                                let shown_app_id = expose_state.shown_app_id.clone();
                                let valid_target = is_valid_preview_target(
                                    raw_hwnd,
                                    shown_app_id.as_deref(),
                                    &dock_items,
                                    |h| unsafe { IsWindow(h).as_bool() },
                                );
                                close_expose_popup(
                                    &mut expose_pop,
                                    expose_hwnd,
                                    &mut expose_state,
                                    false,
                                );
                                if let Some(target) = valid_target {
                                    if let Some(item) = dock_items.iter().find(|it| {
                                        shown_app_id.as_deref() == Some(it.id.as_str())
                                            || it.hwnds.contains(&target)
                                    }) {
                                        if dock_badges.clear_for_item(item)
                                            && sync_dock_badges(
                                                &mut dock_view,
                                                dock_badges.counts(),
                                                cfg.dock_badges_enabled,
                                            )
                                        {
                                            force_dock_render = true;
                                        }
                                    }
                                    focus_window(target);
                                }
                            }
                            Some(ExposeAction::CloseWindow(_)) => {}
                            None => {
                                if needs_redraw {
                                    if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                                        ep.render_now(&gfx, &cfg, 0.0);
                                    }
                                }
                            }
                        }
                    }
                }
                UiEvent::ExposePaint => {
                    if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                        ep.view.sync_thumbnails(expose_hwnd, ep.dpi_scale);
                        ep.render_now(&gfx, &cfg, 0.0);
                    }
                }
                UiEvent::ExposeDeactivate => {
                    if expose_pop.is_visible(|h| h.visible)
                        && unsafe { GetForegroundWindow() != expose_hwnd }
                    {
                        close_expose_popup(
                            &mut expose_pop,
                            expose_hwnd,
                            &mut expose_state,
                            true,
                        );
                    }
                }
                UiEvent::ExposeClose => {
                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                }
                UiEvent::StackMouseMove(x, y) => {
                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                        if sh.view.on_mouse_move(x, y) {
                            sh.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::StackMouseLeave => {
                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                        if sh.view.on_mouse_leave() {
                            sh.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::StackMouseDown(x, y) => {
                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                        if sh.view.on_mouse_down(x, y) {
                            sh.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::StackMouseUp(x, y) => {
                    let (prev_size, act) = stack_pop
                        .as_mut()
                        .filter(|h| h.visible)
                        .map(|sh| {
                            let prev = sh.view.desired_size();
                            let action = sh.view.on_mouse_up(x, y);
                            (Some(prev), action)
                        })
                        .unwrap_or((None, None));
                    if let Some(act) = act {
                        match act {
                            StackAction::OpenPath(path) | StackAction::OpenFolder(path) => {
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                open_path_shell(&path);
                            }
                            StackAction::UnpinStack(id) => {
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                cfg.dock_stacks.retain(|s| s.id != id);
                                cfg.save();
                                force_dock_render = true;
                                settings_dirty = true;
                            }
                            StackAction::SetStackIcon(id, icon) => {
                                if let Some((new_icon, color)) =
                                    set_stack_icon_by_id(&mut cfg, &id, icon)
                                {
                                    cfg.save();
                                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                                        if sh.view.stack_id() == Some(id.as_str()) {
                                            sh.view.set_stack_appearance(new_icon, color);
                                            sh.render_now(&gfx, &cfg, 0.0);
                                        }
                                    }
                                    force_dock_render = true;
                                    settings_dirty = true;
                                }
                            }
                            StackAction::SetStackColor(id, color) => {
                                if let Some((icon, new_color)) =
                                    set_stack_color_by_id(&mut cfg, &id, color)
                                {
                                    cfg.save();
                                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                                        if sh.view.stack_id() == Some(id.as_str()) {
                                            sh.view.set_stack_appearance(icon, new_color);
                                            sh.render_now(&gfx, &cfg, 0.0);
                                        }
                                    }
                                    force_dock_render = true;
                                    settings_dirty = true;
                                }
                            }
                            StackAction::PickStackCustomIcon(id) => {
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                if folder_picker_rx.is_none() && icon_picker_rx.is_none() {
                                    spawn_stack_icon_picker(
                                        id,
                                        HWND::default(),
                                        None,
                                        &mut icon_picker_rx,
                                    );
                                }
                            }
                        }
                    } else if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                        if prev_size != Some(sh.view.desired_size()) {
                            position_stack_popup(
                                stack_hwnd,
                                sh,
                                mon.work,
                                mon.bounds,
                                (dock_origin_x, dock_origin_y),
                                &dock_view,
                                dpi_scale,
                                &cfg,
                                false,
                            );
                        }
                        sh.render_now(&gfx, &cfg, 0.0);
                    }
                }
                UiEvent::StackRightClick(x, y) => {
                    let act = stack_pop
                        .as_mut()
                        .filter(|h| h.visible)
                        .and_then(|sh| sh.view.on_right_mouse_up(x, y));
                    if let Some(act) = act {
                        match act {
                            StackAction::PickStackCustomIcon(id) => {
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                if folder_picker_rx.is_none() && icon_picker_rx.is_none() {
                                    spawn_stack_icon_picker(
                                        id,
                                        HWND::default(),
                                        None,
                                        &mut icon_picker_rx,
                                    );
                                }
                            }
                            StackAction::SetStackIcon(id, icon) => {
                                if let Some((new_icon, color)) =
                                    set_stack_icon_by_id(&mut cfg, &id, icon)
                                {
                                    cfg.save();
                                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                                        if sh.view.stack_id() == Some(id.as_str()) {
                                            sh.view.set_stack_appearance(new_icon, color);
                                            sh.render_now(&gfx, &cfg, 0.0);
                                        }
                                    }
                                    force_dock_render = true;
                                    settings_dirty = true;
                                }
                            }
                            StackAction::SetStackColor(id, color) => {
                                if let Some((icon, new_color)) =
                                    set_stack_color_by_id(&mut cfg, &id, color)
                                {
                                    cfg.save();
                                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                                        if sh.view.stack_id() == Some(id.as_str()) {
                                            sh.view.set_stack_appearance(icon, new_color);
                                            sh.render_now(&gfx, &cfg, 0.0);
                                        }
                                    }
                                    force_dock_render = true;
                                    settings_dirty = true;
                                }
                            }
                            StackAction::OpenPath(path) | StackAction::OpenFolder(path) => {
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                open_path_shell(&path);
                            }
                            StackAction::UnpinStack(id) => {
                                close_stack_popup(&mut stack_pop, stack_hwnd);
                                cfg.dock_stacks.retain(|s| s.id != id);
                                cfg.save();
                                force_dock_render = true;
                                settings_dirty = true;
                            }
                        }
                    }
                }
                UiEvent::StackWheel(delta) => {
                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                        if sh.view.on_scroll(delta as f32) {
                            sh.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::StackKey(vk) => {
                    if vk == VK_ESCAPE.0 {
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                    }
                }
                UiEvent::StackPaint => {
                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                        sh.render_now(&gfx, &cfg, 0.0);
                    }
                }
                UiEvent::StackDeactivate => {
                    if overlay_opened_at.elapsed() >= Duration::from_millis(260) {
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                    }
                }
                UiEvent::DisplayChanged => {
                    monitors_ctrl.refresh();
                    cached_monitors = enumerate_monitors();
                    primary_mon = primary_monitor();
                    let next_mon = resolve_dock_monitor_after_display_change(
                        mon,
                        &cached_monitors,
                        cfg.dock_follow_cursor,
                        primary_mon,
                    );
                    display_changed = true;
                    switch_dock_monitor!(next_mon);
                    release_settings_capture(settings_hwnd);
                    hide_overlay(settings_hwnd);
                    settings_visible = false;
                    settings_pop = LazyPopup::default();
                    close_alt_tab_overlay(
                        &mut alt_tab_pop,
                        alt_tab_hwnd,
                        &mut alt_tab_open,
                        &mut force_alt_tab_render,
                        &mut alt_tab_gen,
                        &mut alt_tab_capture_cancel,
                        win_key_hook.as_ref(),
                    );
                    alt_tab_pop = LazyPopup::default();
                    taskbar_guard.keep_hidden();
                    gfx.on_display_changed(mon.bounds);
                    last_island_rgn = None;
                    force_dock_render = true;
                    force_island_render = true;
                }
                UiEvent::WallpaperChanged => {
                    if cfg.is_liquid_glass() {
                        force_dock_render = true;
                        force_island_render = true;
                        settings_dirty = true;
                        if let Some(av) = audio_pop.as_mut().filter(|v| v.visible) {
                            let qc_snap = quick_controls.snapshot();
                            let (mon_ver, mon_snap) = monitors_ctrl.snapshot_with_version();
                            last_monitors_version = mon_ver;
                            av.render(
                                &gfx,
                                &cfg,
                                audio_state,
                                last_audio_brightness,
                                &qc_snap,
                                &mon_snap,
                            );
                        }
                        if let Some(sv) = stats_pop.as_mut().filter(|v| v.visible) {
                            sv.render(&cfg, &stats_snap, &battery_health, &storage_snap);
                        }
                        if let Some(cv) = clock_pop.as_mut().filter(|v| v.visible) {
                            cv.render(&cfg);
                        }
                        if let Some(sv) = start_pop.as_mut().filter(|v| v.visible) {
                            let qc_snap = quick_controls.snapshot();
                            sv.render(
                                &gfx,
                                &cfg,
                                &mut catalog,
                                qc_snap.windows_update_pending,
                            );
                        }
                        if let Some(sv) = spot_pop.as_mut().filter(|v| v.visible) {
                            sv.render(&gfx, &cfg, &mut catalog);
                        }
                        if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                            rv.render(&gfx, &cfg);
                        }
                        if let Some(tv) = tray_pop.as_mut().filter(|v| v.visible) {
                            tv.render(&gfx, &cfg);
                        }
                        if let Some(amv) = app_menu_pop.as_mut().filter(|v| v.visible) {
                            amv.render(&cfg);
                        }
                        if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
                            pv.render_now(&gfx, &cfg, 0.0);
                        }
                        if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                            ep.render_now(&gfx, &cfg, 0.0);
                        }
                        if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                            sh.render_now(&gfx, &cfg, 0.0);
                        }
                    }
                }
                UiEvent::PowerStatusChanged => {
                    last_power_poll = Instant::now();
                    if let Some(ev) = power_mon.poll() {
                        apply_power_event_to_battery(&mut battery_health, ev);
                        island_view.set_battery_health(battery_health);
                        if cfg.dock_battery_enabled {
                            force_dock_render = true;
                        }
                        if stats_pop.is_visible(|v| v.visible) {
                            stats_dirty = true;
                        }
                        let monitor_open = stats_pop
                            .as_mut()
                            .is_some_and(|v| v.visible && v.current_tab() == StatsTab::Monitor);
                        let island_battery_or_stats_now =
                            dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
                                && island_view.expanded
                                && matches!(
                                    island_view.current_page(),
                                    IslandPage::Stats | IslandPage::Battery
                                );
                        stats_worker.request_battery_basic();
                        last_battery_history_sync = Instant::now();
                        if monitor_open || island_battery_or_stats_now {
                            stats_worker.request_sample_with(false, false, false, true);
                        }
                        if island_hud_allowed(&cfg) {
                            requeue_interrupted_notification(
                                island_view.has_notification_toast(),
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                            );
                            island_view.post_power_hud(ev);
                            force_island_render = true;
                        }
                    }
                }
                UiEvent::SessionUnlocked => {
                    screen_time.record_unlock();
                }
                UiEvent::BrightnessChanged(pct) => {
                    if audio_pop.is_visible(|v| v.visible) {
                        brightness.request_refresh();
                    }
                    if let Some(next_pct) = brightness_hud.on_power_setting_changed(pct) {
                        if island_hud_allowed(&cfg) {
                            requeue_interrupted_notification(
                                island_view.has_notification_toast(),
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                            );
                            island_view.post_brightness_hud(next_pct);
                            force_island_render = true;
                        }
                    }
                }
                UiEvent::DeviceTopologyChanged => {
                    if island_view.is_output_picker_open() {
                        let outputs = audio.list_devices(false);
                        island_view.set_audio_outputs(outputs);
                        audio_state = audio.poll().0;
                        force_dock_render = true;
                        force_island_render = true;
                    }
                    if audio_pop.is_visible(|v| v.visible) {
                        if let Some(av) = audio_pop.as_mut() {
                            av.refresh(&mut audio);
                        }
                        audio_dirty = true;
                    }
                    let ready = last_bt_device_refresh
                        .map(|t| t.elapsed() >= Duration::from_millis(1500))
                        .unwrap_or(true);
                    if ready {
                        last_bt_device_refresh = Some(Instant::now());
                        pending_bt_device_refresh = false;
                        quick_controls.request_refresh();
                    } else {
                        pending_bt_device_refresh = true;
                    }
                }
                UiEvent::LockKeyPressed(kind) => {
                    let vk = match kind {
                        LockKeyKind::CapsLock => VK_CAPITAL,
                        LockKeyKind::NumLock => VK_NUMLOCK,
                    };
                    let async_down =
                        unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 };
                    let now = is_lock_key_toggled(kind);
                    let last = match kind {
                        LockKeyKind::CapsLock => &mut last_caps_lock,
                        LockKeyKind::NumLock => &mut last_num_lock,
                    };
                    if now != *last {
                        *last = now;
                        lock_recheck_until = None;
                        if island_hud_allowed(&cfg) {
                            requeue_interrupted_notification(
                                island_view.has_notification_toast(),
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                            );
                            island_view.post_lock_key_hud(kind, now);
                            force_island_render = true;
                        }
                    } else if async_down || lock_recheck_until.is_none() {
                        // Foreground app may latch the OS toggle bit a few ms after WM_INPUT arrives.
                        lock_recheck_until = Some(Instant::now() + Duration::from_millis(80));
                    }
                }
                UiEvent::HotkeySpotlight => {
                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                    close_stack_popup(&mut stack_pop, stack_hwnd);
                    close_alt_tab_overlay(
                        &mut alt_tab_pop,
                        alt_tab_hwnd,
                        &mut alt_tab_open,
                        &mut force_alt_tab_render,
                        &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                        win_key_hook.as_ref(),
                    );
                    alt_tab_pop = LazyPopup::default();
                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                    close_audio_popup(&mut audio_pop, audio_hwnd);
                    clock_pop.close(clock_hwnd, |v| v.visible = false);
                    close_stats_popup(&mut stats_pop, stats_hwnd);
                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                    overlay_opened_at = Instant::now();
                    let sx = safe_clamp(
                        mon.bounds.left
                            + (((mon.bounds.right - mon.bounds.left) - spot_w_px) / 2),
                        mon.bounds.left + 8,
                        mon.bounds.right - spot_w_px - 8,
                    );
                    let sy = safe_clamp(
                        mon.bounds.top + (86.0 * dpi_scale) as i32,
                        mon.bounds.top + 8,
                        mon.bounds.bottom - spot_h_px - 8,
                    );
                    toggle_spotlight(
                        &mut spot_pop,
                        &mut start_pop,
                        &mut tray_pop,
                        spot_hwnd,
                        start_hwnd,
                        tray_hwnd,
                        sx,
                        sy,
                        spot_w_px,
                        spot_h_px,
                        spot_scale,
                        &gfx,
                        &cfg,
                        &mut catalog,
                        collect_running_apps_for_spotlight(&dock_items),
                    );
                }
                UiEvent::HotkeyShowDesktop => {
                    let _ = crate::sys::desktop::show_desktop();
                }
                UiEvent::HotkeyClipboard => {
                    if clip_pop.is_visible(|v| v.visible) {
                        clip_pop.close(clip_hwnd, |v| v.visible = false);
                        clip_pending_deactivate = false;
                        clipboard_prev_fg = None;
                    } else {
                        let own_hwnds = collect_own_hwnds(
                            dock_hwnd,
                            island_hwnd,
                            expose_hwnd,
                            &popup_hwnds,
                            alt_tab_hwnd,
                            screen_tool_hwnd,
                        );
                        let fg = unsafe { GetForegroundWindow() };
                        clipboard_prev_fg = capture_clipboard_paste_target(fg, &own_hwnds);
                        clip_pending_deactivate = false;
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                        audio_pop.close(audio_hwnd, |v| v.visible = false);

                        let cx = safe_clamp(
                            mon.bounds.left
                                + (((mon.bounds.right - mon.bounds.left) - clip_w_px) / 2),
                            mon.bounds.left + 8,
                            mon.bounds.right - clip_w_px - 8,
                        );
                        let cy = safe_clamp(
                            mon.bounds.top
                                + (((mon.bounds.bottom - mon.bounds.top) - clip_h_px) / 2),
                            mon.bounds.top + 8,
                            mon.bounds.bottom - clip_h_px - 8,
                        );
                        if let Some(cv) = clip_pop.get_or_init(|| {
                            ClipboardView::new(&gfx, clip_hwnd, clip_scale, cfg.acrylic_backdrop)
                        }) {
                            cv.reset_open();
                            show_overlay(clip_hwnd, cx, cy, clip_w_px, clip_h_px, &cfg);
                            overlay_opened_at = Instant::now();
                            clip_pending_deactivate = false;
                            cv.render(&gfx, &cfg, &shelf_store);
                        }
                    }
                }
                UiEvent::HotkeySnap(zone) => {
                    let fg = unsafe { GetForegroundWindow() };
                    let own_hwnds = collect_own_hwnds(
                        dock_hwnd,
                        island_hwnd,
                        expose_hwnd,
                        &popup_hwnds,
                        alt_tab_hwnd,
                        screen_tool_hwnd,
                    );
                    if let Err(SnapError::AccessDenied) = snap_window(fg, zone, &own_hwnds) {
                        if island_hud_allowed(&cfg) {
                            requeue_interrupted_notification(
                                island_view.has_notification_toast(),
                                &mut active_notif,
                                &mut pending_notifs,
                                &mut resume_pending_notif,
                            );
                            island_view.post_toast(
                                "Cannot snap elevated window".into(),
                                "Run ChalzDock as admin to control".into(),
                                2400,
                            );
                            force_island_render = true;
                        }
                    }
                }
                UiEvent::HotkeyRevealDock => {
                    dock_view.reveal_temporarily();
                    force_dock_render = true;
                }
                UiEvent::HotkeyControlCenter => {
                    if audio_pop.is_visible(|v| v.visible) {
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                    } else {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                        let was_none = audio_pop.view.is_none();
                        if let Some(av) = audio_pop.get_or_init(|| {
                            AudioPopupView::new(&gfx, audio_hwnd, audio_scale, cfg.acrylic_backdrop)
                        }) {
                            if was_none {
                                sync_all_popup_backdrops(&cfg, &popup_hwnds);
                            }
                            av.refresh(&mut audio);
                            av.reset_page();
                            let now_awake = Instant::now();
                            av.set_awake_badge(awake_ctrl.badge_label(now_awake));
                            av.set_mic_usage(mic_usage.clone());
                            av.set_battery_devices(
                                battery_health,
                                cached_connected_batteries.clone(),
                            );
                            av.set_connected_peripherals(cached_connected_peripherals.clone());
                            if av.is_devices_tab() {
                                stats_worker.request_sample_with(false, false, false, true);
                                last_stats_poll = Instant::now();
                                prev_sample_battery_rate = true;
                            }
                            mic_mon.request_refresh();
                            last_awake_badge_sync = now_awake;
                            brightness.request_refresh();
                            quick_controls.request_refresh();
                            audio_state = audio.poll().0;
                            last_audio_brightness = if brightness.supported() {
                                brightness.percent()
                            } else {
                                None
                            };
                            monitors_ctrl.sync_internal_brightness(last_audio_brightness);
                            monitors_ctrl.refresh();
                            let qc_snap = quick_controls.snapshot();
                            let (mon_ver, mon_snap) = monitors_ctrl.snapshot_with_version();
                            last_monitors_version = mon_ver;
                            last_qc_version = qc_snap.version;
                            last_qc_poll = Instant::now();
                            av.visible = true;
                            overlay_opened_at = Instant::now();
                            let fallback = hotkey_dock_fallback_anchor(&dock_view, &cfg);
                            let anchor = dock_action_anchor_screen(
                                (dock_origin_x, dock_origin_y),
                                &dock_view,
                                DockAction::ToggleAudioPopup,
                                fallback,
                                dpi_scale,
                            );
                            let (ax, ay) = anchor_popup_to_dock(
                                mon.work,
                                mon.bounds,
                                cfg.dock_position,
                                cfg.dock_height,
                                cfg.dock_bottom_gap,
                                12.0,
                                anchor,
                                audio_w_px,
                                audio_h_px,
                                dpi_scale,
                            );
                            show_overlay(audio_hwnd, ax, ay, audio_w_px, audio_h_px, &cfg);
                            av.render(
                                &gfx,
                                &cfg,
                                audio_state,
                                last_audio_brightness,
                                &qc_snap,
                                &mon_snap,
                            );
                        }
                    }
                }
                UiEvent::HotkeySystemMonitor => {
                    if stats_pop.is_visible(|v| v.visible) {
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                    } else {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                        let was_none = stats_pop.view.is_none();
                        if let Some(sv) = stats_pop.get_or_init(|| {
                            StatsPopupView::new(&gfx, stats_hwnd, stats_scale, cfg.acrylic_backdrop)
                        }) {
                            if was_none {
                                sync_all_popup_backdrops(&cfg, &popup_hwnds);
                            }
                            let on_monitor = sv.current_tab() == StatsTab::Monitor;
                            sv.set_processes(stats_snap.top_memory_apps.clone());
                            stats_worker.request_sample_with(
                                true,
                                on_monitor,
                                on_monitor,
                                on_monitor,
                            );
                            if sv.current_tab() == StatsTab::Storage
                                && storage_snap.drives.is_empty()
                            {
                                storage_snap.drives = scan_drives();
                            }
                            sv.on_open();
                            sv.visible = true;
                            overlay_opened_at = Instant::now();
                            let fallback = hotkey_dock_fallback_anchor(&dock_view, &cfg);
                            let anchor = dock_action_anchor_screen(
                                (dock_origin_x, dock_origin_y),
                                &dock_view,
                                DockAction::ToggleStatsPopup,
                                fallback,
                                dpi_scale,
                            );
                            let (sx, sy) = anchor_popup_to_dock(
                                mon.work,
                                mon.bounds,
                                cfg.dock_position,
                                cfg.dock_height,
                                cfg.dock_bottom_gap,
                                12.0,
                                anchor,
                                stats_w_px,
                                stats_h_px,
                                dpi_scale,
                            );
                            show_overlay(stats_hwnd, sx, sy, stats_w_px, stats_h_px, &cfg);
                            sv.render(&cfg, &stats_snap, &battery_health, &storage_snap);
                        }
                    }
                }
                UiEvent::HotkeyClockPopup => {
                    if clock_pop.is_visible(|v| v.visible) {
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                    } else {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                        let was_none = clock_pop.view.is_none();
                        if let Some(cv) = clock_pop.get_or_init(|| {
                            ClockPopupView::new(
                                &gfx,
                                clock_hwnd,
                                clock_scale,
                                cfg.acrylic_backdrop,
                            )
                        }) {
                            if was_none {
                                sync_all_popup_backdrops(&cfg, &popup_hwnds);
                            }
                            cv.set_open_editor_on_date(false);
                            cv.reset_to_today();
                            cv.visible = true;
                            overlay_opened_at = Instant::now();
                            let fallback = hotkey_dock_fallback_anchor(&dock_view, &cfg);
                            let anchor = dock_action_anchor_screen(
                                (dock_origin_x, dock_origin_y),
                                &dock_view,
                                DockAction::ToggleClockPopup,
                                fallback,
                                dpi_scale,
                            );
                            let (cx, cy) = anchor_popup_to_dock(
                                mon.work,
                                mon.bounds,
                                cfg.dock_position,
                                cfg.dock_height,
                                cfg.dock_bottom_gap,
                                12.0,
                                anchor,
                                clock_w_px,
                                clock_h_px,
                                dpi_scale,
                            );
                            show_overlay(clock_hwnd, cx, cy, clock_w_px, clock_h_px, &cfg);
                            let is_active = unsafe {
                                GetForegroundWindow() == clock_hwnd || GetFocus() == clock_hwnd
                            };
                            cv.set_window_active(is_active);
                            cv.render(&cfg);
                        }
                    }
                }
                UiEvent::HotkeyToggleIsland => {
                    if let Some(next_expanded) = next_island_expanded_on_hotkey(
                        dynamic_island_effectively_visible(&cfg, suppressed_fullscreen),
                        island_view.expanded,
                        settings_visible,
                    ) {
                        island_view.expanded = next_expanded;
                        if !island_view.expanded {
                            island_view.close_weather_search();
                            island_view.close_web_search();
                            set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
                            HIT_STATE.with(|h| {
                                h.borrow_mut().island_keyboard_input_active = false;
                            });
                            weather_svc.clear_search();
                        }
                        force_island_render = true;
                    }
                }
                UiEvent::HotkeySettings => {
                    if folder_picker_rx.is_some()
                        || icon_picker_rx.is_some()
                        || music_dir_picker_rx.is_some()
                    {
                        continue;
                    }
                    if settings_visible {
                        release_settings_capture(settings_hwnd);
                        settings_pop.close(settings_hwnd, |v| {
                            v.on_mouse_leave();
                            v.surface.release_refract_snap();
                        });
                        settings_visible = false;
                    } else {
                        push_event(UiEvent::OpenSettingsWindow);
                    }
                }
                UiEvent::HotkeyColorPicker => {
                    start_screen_tool(
                        ScreenToolMode::ColorPicker,
                        false,
                        &mut screen_tool_ctx!(),
                    );
                    screen_tool_dirty = false;
                }
                UiEvent::HotkeyRegionSnip => {
                    start_screen_tool(
                        ScreenToolMode::RegionSnip,
                        false,
                        &mut screen_tool_ctx!(),
                    );
                    screen_tool_dirty = false;
                }
                UiEvent::HotkeyTextExtract => {
                    start_screen_tool(
                        ScreenToolMode::TextExtract,
                        false,
                        &mut screen_tool_ctx!(),
                    );
                    screen_tool_dirty = false;
                }
                UiEvent::ScreenToolMouseMove(x, y) => {
                    if let Some(ov) = screen_tool_overlay.as_mut() {
                        ov.on_mouse_move(x, y);
                        screen_tool_dirty = true;
                    }
                }
                UiEvent::ScreenToolMouseDown(x, y) => {
                    let res = screen_tool_overlay
                        .as_mut()
                        .and_then(|ov| ov.on_mouse_down(x, y));
                    if let Some(result) = res {
                        finish_screen_tool(result, &mut screen_tool_ctx!());
                        screen_tool_dirty = false;
                    } else if screen_tool_overlay.is_some() {
                        screen_tool_dirty = true;
                    }
                }
                UiEvent::ScreenToolMouseUp(x, y) => {
                    let res = screen_tool_overlay
                        .as_mut()
                        .and_then(|ov| ov.on_mouse_up(x, y));
                    if let Some(result) = res {
                        finish_screen_tool(result, &mut screen_tool_ctx!());
                        screen_tool_dirty = false;
                    } else if screen_tool_overlay.is_some() {
                        screen_tool_dirty = true;
                    }
                }
                UiEvent::ScreenToolWheel(delta) => {
                    if let Some(ov) = screen_tool_overlay.as_mut() {
                        let clamped = delta.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                        ov.on_scroll(clamped);
                        screen_tool_dirty = true;
                    }
                }
                UiEvent::ScreenToolKeyDown(vk) => {
                    let res = screen_tool_overlay
                        .as_mut()
                        .and_then(|ov| ov.on_key_down(vk));
                    if let Some(result) = res {
                        finish_screen_tool(result, &mut screen_tool_ctx!());
                        screen_tool_dirty = false;
                    }
                }
                UiEvent::ScreenToolCancel => {
                    if screen_tool_overlay.is_some() || screen_tool_hwnd.is_some() {
                        finish_screen_tool(ScreenToolResult::Cancelled, &mut screen_tool_ctx!());
                        screen_tool_dirty = false;
                    }
                }
                UiEvent::WinKeyPressed => {
                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                    close_stack_popup(&mut stack_pop, stack_hwnd);
                    close_alt_tab_overlay(
                        &mut alt_tab_pop,
                        alt_tab_hwnd,
                        &mut alt_tab_open,
                        &mut force_alt_tab_render,
                        &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                        win_key_hook.as_ref(),
                    );
                    alt_tab_pop = LazyPopup::default();
                    close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                    toggle_start_menu(
                        &mut start_pop,
                        &mut spot_pop,
                        &mut tray_pop,
                        &mut audio_pop,
                        &mut clock_pop,
                        &mut stats_pop,
                        &mut app_menu_pop,
                        start_hwnd,
                        spot_hwnd,
                        tray_hwnd,
                        audio_hwnd,
                        clock_hwnd,
                        stats_hwnd,
                        app_menu_hwnd,
                        mon.work,
                        mon.bounds,
                        (dock_origin_x, dock_origin_y),
                        &dock_view,
                        start_w_px,
                        start_h_px,
                        start_scale,
                        dpi_scale,
                        &gfx,
                        &cfg,
                        &mut catalog,
                        &quick_controls,
                        &mut last_qc_version,
                        &mut last_start_update_pending,
                        &mut last_start_update_poll,
                        &mut overlay_opened_at,
                    );
                }
                UiEvent::WinRunPressed => {
                    if browse_in_progress {
                        continue;
                    }
                    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                    close_stack_popup(&mut stack_pop, stack_hwnd);
                    close_alt_tab_overlay(
                        &mut alt_tab_pop,
                        alt_tab_hwnd,
                        &mut alt_tab_open,
                        &mut force_alt_tab_render,
                        &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                        win_key_hook.as_ref(),
                    );
                    alt_tab_pop = LazyPopup::default();
                    start_pop.close(start_hwnd, |v| v.visible = false);
                    spot_pop.close(spot_hwnd, |v| v.visible = false);
                    close_tray_popup(&mut tray_pop, tray_hwnd);
                    close_audio_popup(&mut audio_pop, audio_hwnd);
                    clock_pop.close(clock_hwnd, |v| v.visible = false);
                    close_stats_popup(&mut stats_pop, stats_hwnd);
                    app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                    overlay_opened_at = Instant::now();
                    let mon_w = mon.bounds.right - mon.bounds.left;
                    let mon_h = mon.bounds.bottom - mon.bounds.top;
                    let rx = safe_clamp(
                        mon.bounds.left + ((mon_w - run_w_px) / 2),
                        mon.bounds.left + 8,
                        mon.bounds.right - run_w_px - 8,
                    );
                    let ry = safe_clamp(
                        mon.bounds.top + ((mon_h as f32 * 0.24).round() as i32),
                        mon.bounds.top + 8,
                        mon.bounds.bottom - run_h_px - 8,
                    );
                    let was_none = run_pop.view.is_none();
                    if let Some(rv) = run_pop.get_or_init(|| {
                        RunPopupView::new(&gfx, run_hwnd, run_scale, cfg.acrylic_backdrop)
                    }) {
                        if was_none {
                            sync_all_popup_backdrops(&cfg, &popup_hwnds);
                        }
                        RUN_HIGH_SURROGATE.store(0, Ordering::Relaxed);
                        browse_generation = browse_generation.wrapping_add(1);
                        let mru = load_run_mru();
                        rv.reset_open(mru);
                        show_overlay(run_hwnd, rx, ry, run_w_px, run_h_px, &cfg);
                        rv.render(&gfx, &cfg);
                    }
                }
                UiEvent::AltTabStep { reverse } => {
                    if !cfg.alt_tab_3d_enabled || suppressed_fullscreen {
                        if let Some(hook) = win_key_hook.as_ref() {
                            hook.set_alt_tab_active(false);
                        }
                        continue;
                    }
                    if !alt_tab_open {
                        let mut running_windows = enumerate_running_windows();
                        if running_windows.is_empty() {
                            if let Some(hook) = win_key_hook.as_ref() {
                                hook.set_alt_tab_active(false);
                            }
                            continue;
                        }
                        move_active_window_to_front(&mut running_windows);

                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                        close_stack_popup(&mut stack_pop, stack_hwnd);
                        start_pop.close(start_hwnd, |v| v.visible = false);
                        spot_pop.close(spot_hwnd, |v| v.visible = false);
                        close_run_popup(&mut run_pop, run_hwnd, &mut browse_generation);
                        close_audio_popup(&mut audio_pop, audio_hwnd);
                        clock_pop.close(clock_hwnd, |v| v.visible = false);
                        close_stats_popup(&mut stats_pop, stats_hwnd);
                        close_tray_popup(&mut tray_pop, tray_hwnd);
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);

                        let entries: Vec<AltTabWindowEntry> = running_windows
                            .into_iter()
                            .map(|w| {
                                let app_name = Path::new(&w.exe_path)
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .filter(|s| !s.is_empty())
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| w.title.clone());
                                let icon = extract_icon(&w.exe_path, 48);
                                let is_iconic = unsafe { IsIconic(w.hwnd).as_bool() };
                                AltTabWindowEntry {
                                    hwnd: w.hwnd,
                                    title: w.title,
                                    app_name,
                                    exe_path: w.exe_path,
                                    icon,
                                    is_iconic,
                                }
                            })
                            .collect();

                        let (work, mon_dpi) = active_monitor_work_and_dpi();
                        let mon_w = (work.right - work.left).max(1) as u32;
                        let mon_h = (work.bottom - work.top).max(1) as u32;
                        ALT_TAB_DPI.store(mon_dpi.to_bits(), Ordering::Relaxed);

                        let hwnd = match alt_tab_hwnd {
                            Some(h) if unsafe { IsWindow(h).as_bool() } => h,
                            _ => {
                                let Ok(h) = (unsafe {
                                    CreateWindowExW(
                                        WS_EX_TOPMOST
                                            | WS_EX_TOOLWINDOW
                                            | WS_EX_NOREDIRECTIONBITMAP,
                                        w!("ChalzDockAltTab3D"),
                                        w!("ChalzDock Alt-Tab"),
                                        WS_POPUP,
                                        work.left,
                                        work.top,
                                        mon_w as i32,
                                        mon_h as i32,
                                        None,
                                        None,
                                        hinst,
                                        None,
                                    )
                                }) else {
                                    if let Some(hook) = win_key_hook.as_ref() {
                                        hook.set_alt_tab_active(false);
                                    }
                                    continue;
                                };
                                alt_tab_hwnd = Some(h);
                                h
                            }
                        };

                        let count = entries.len().min(MAX_ALT_TAB_CARDS);
                        let initial_select = initial_alt_tab_selection(count, reverse);
                        let mut capture_targets: Vec<(usize, isize)> = entries
                            .iter()
                            .take(MAX_ALT_TAB_CARDS)
                            .enumerate()
                            .filter(|(_, e)| {
                                !e.is_iconic && !unsafe { IsHungAppWindow(e.hwnd).as_bool() }
                            })
                            .map(|(idx, e)| (idx, e.hwnd.0 as isize))
                            .collect();
                        capture_targets.sort_by_key(|(idx, _)| {
                            let d = idx.abs_diff(initial_select);
                            let wrap_d = count.saturating_sub(d);
                            (d.min(wrap_d), *idx)
                        });
                        if let Some(view) = alt_tab_pop.get_or_init(|| {
                            AltTab3DView::new(&gfx, hwnd, mon_w, mon_h, mon_dpi)
                        }) {
                            let _ = view.resize(&gfx, mon_w, mon_h, mon_dpi);
                            view.open_session(&gfx, entries, initial_select, cfg.is_liquid_glass());
                            if view.is_empty() {
                                close_alt_tab_overlay(
                                    &mut alt_tab_pop,
                                    alt_tab_hwnd,
                                    &mut alt_tab_open,
                                    &mut force_alt_tab_render,
                                    &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                                    win_key_hook.as_ref(),
                                );
                            } else {
                                live_capture_ok = sync_all_capture_affinities(
                                    &cfg,
                                    dock_hwnd,
                                    island_hwnd,
                                    expose_hwnd,
                                    &popup_hwnds,
                                    Some(hwnd),
                                );
                                gfx.set_live_capture_allowed(
                                    live_capture_ok
                                        && cfg.is_liquid_glass()
                                        && cfg.glass_live_refraction,
                                );
                                unsafe {
                                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                                    let _ = SetWindowPos(
                                        hwnd,
                                        HWND_TOPMOST,
                                        work.left,
                                        work.top,
                                        mon_w as i32,
                                        mon_h as i32,
                                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                                    );
                                }
                                view.render(&gfx, &cfg);
                                alt_tab_open = true;
                                force_alt_tab_render = false;
                                alt_tab_gen = alt_tab_gen.wrapping_add(1);
                                if let Some(prev) = alt_tab_capture_cancel.take() {
                                    prev.store(true, Ordering::Release);
                                }
                                if !capture_targets.is_empty() {
                                    let cap_gen = alt_tab_gen;
                                    let cap_tx = alt_tab_cap_tx.clone();
                                    let dock_hwnd_raw = dock_hwnd.0 as isize;
                                    let cancel = std::sync::Arc::new(AtomicBool::new(false));
                                    alt_tab_capture_cancel = Some(cancel.clone());
                                    let _ = std::thread::Builder::new()
                                        .name("alt-tab-capture".into())
                                        .spawn(move || {
                                            for (idx, hwnd_raw) in capture_targets {
                                                if cancel.load(Ordering::Acquire) {
                                                    break;
                                                }
                                                if let Some((w, h, bgra)) =
                                                    capture_window_bgra(hwnd_raw, &cancel)
                                                {
                                                    if cancel.load(Ordering::Acquire) {
                                                        break;
                                                    }
                                                    if cap_tx
                                                        .send((cap_gen, idx, w, h, bgra))
                                                        .is_err()
                                                    {
                                                        break;
                                                    }
                                                    unsafe {
                                                        let _ = PostMessageW(
                                                            HWND(dock_hwnd_raw as *mut _),
                                                            WM_NULL,
                                                            WPARAM(0),
                                                            LPARAM(0),
                                                        );
                                                    }
                                                }
                                            }
                                        });
                                }
                            }
                        } else if let Some(hook) = win_key_hook.as_ref() {
                            hook.set_alt_tab_active(false);
                        }
                    } else if let Some(view) = alt_tab_pop.as_mut() {
                        view.step_selection(if reverse { -1 } else { 1 });
                        view.render(&gfx, &cfg);
                        force_alt_tab_render = false;
                    }
                }
                UiEvent::AltTabMouseMove(x, y) => {
                    if alt_tab_open {
                        if let Some(view) = alt_tab_pop.as_mut() {
                            if view.handle_mouse_move(x, y) {
                                force_alt_tab_render = true;
                            }
                        }
                    }
                }
                UiEvent::AltTabWheel(delta) => {
                    if alt_tab_open && delta != 0 {
                        if let Some(view) = alt_tab_pop.as_mut() {
                            view.step_selection(if delta < 0 { 1 } else { -1 });
                            force_alt_tab_render = true;
                        }
                    }
                }
                UiEvent::AltTabClick(x, y) => {
                    if alt_tab_open {
                        let hit = alt_tab_pop.as_mut().and_then(|v| v.hit_test(x, y));
                        if let Some(idx) = hit {
                            if let Some(view) = alt_tab_pop.as_mut() {
                                view.select_index(idx);
                            }
                            commit_alt_tab_selection(
                                &mut alt_tab_pop,
                                alt_tab_hwnd,
                                &mut alt_tab_open,
                                &mut force_alt_tab_render,
                                &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                                win_key_hook.as_ref(),
                            );
                        } else {
                            close_alt_tab_overlay(
                                &mut alt_tab_pop,
                                alt_tab_hwnd,
                                &mut alt_tab_open,
                                &mut force_alt_tab_render,
                                &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                                win_key_hook.as_ref(),
                            );
                        }
                    }
                }
                UiEvent::AltTabCommit => {
                    if alt_tab_open {
                        commit_alt_tab_selection(
                            &mut alt_tab_pop,
                            alt_tab_hwnd,
                            &mut alt_tab_open,
                            &mut force_alt_tab_render,
                            &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                            win_key_hook.as_ref(),
                        );
                    } else if let Some(hook) = win_key_hook.as_ref() {
                        hook.set_alt_tab_active(false);
                    }
                }
                UiEvent::AltTabCancel => {
                    close_alt_tab_overlay(
                        &mut alt_tab_pop,
                        alt_tab_hwnd,
                        &mut alt_tab_open,
                        &mut force_alt_tab_render,
                        &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                        win_key_hook.as_ref(),
                    );
                }
            }
        }
        while let Ok((cap_gen, idx, w, h, bgra)) = alt_tab_cap_rx.try_recv() {
            if alt_tab_open && cap_gen == alt_tab_gen {
                if let Some(view) = alt_tab_pop.as_mut() {
                    if view.upload_card_bgra(&gfx, idx, w, h, &bgra) {
                        force_alt_tab_render = true;
                    }
                }
            }
        }
        if screen_tool_dirty {
            if let Some(ov) = screen_tool_overlay.as_mut() {
                ov.render(&gfx, &cfg);
            }
        }
        if screen_tool_overlay.is_some()
            && (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0
        {
            finish_screen_tool(ScreenToolResult::Cancelled, &mut screen_tool_ctx!());
        }
        if alt_tab_open
            && (unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000) == 0
        {
            if unsafe { GetForegroundWindow().0.is_null() } {
                close_alt_tab_overlay(
                    &mut alt_tab_pop,
                    alt_tab_hwnd,
                    &mut alt_tab_open,
                    &mut force_alt_tab_render,
                    &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                    win_key_hook.as_ref(),
                );
            } else {
                commit_alt_tab_selection(
                    &mut alt_tab_pop,
                    alt_tab_hwnd,
                    &mut alt_tab_open,
                    &mut force_alt_tab_render,
                    &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
                    win_key_hook.as_ref(),
                );
            }
        }

        if !running {
            break;
        }
        if display_changed || cfg.dynamic_island_scale != previous_island_scale {
            let primary_dpi = primary_dpi_scale();
            let (scale, next_w_px, next_h_px, next_x, next_y) = island_work_area_geometry(
                primary_mon.work,
                primary_dpi,
                cfg.dynamic_island_scale,
            );
            let resize = island_view.set_scale(&gfx, island_hwnd, scale);
            if resize.is_ok() {
                island_scale = scale;
                HIT_STATE.with(|h| h.borrow_mut().island_scale = island_scale);
            }
            island_w_px = next_w_px;
            island_h_px = next_h_px;
            island_x = cfg
                .island_offset_x
                .unwrap_or(next_x)
                .clamp(mon.bounds.left + 4, mon.bounds.right - island_w_px as i32 - 4);
            island_y = cfg
                .island_offset_y
                .unwrap_or(next_y)
                .clamp(mon.bounds.top + 4, mon.bounds.bottom - island_h_px as i32 - 4);
            let (target_ix, target_iy) =
                if dynamic_island_effectively_visible(&cfg, suppressed_fullscreen) {
                    (island_x, island_y)
                } else {
                    current_hidden_overlay_pos(island_w_px as i32, island_h_px as i32)
                };
            unsafe {
                let _ = SetWindowPos(
                    island_hwnd,
                    HWND_TOPMOST,
                    target_ix,
                    target_iy,
                    island_w_px as i32,
                    island_h_px as i32,
                    SWP_NOACTIVATE,
                );
            }
            last_island_rgn = None;
            force_island_render = true;
        }
        if !scan_requested {
            let was_scanning = app_scanner.is_scanning();
            if let Some(batch) = app_scanner.poll_result() {
                scan_version = batch.version;
                scan_results = batch.apps;
                scan_results.truncate(MAX_SCAN_RESULTS);
                scan_checked = scan_results.iter().map(|app| app.id.clone()).collect();
                if scan_results.is_empty() {
                    scan_status_note = Some("No matching apps found".into());
                } else if batch.quick_pin {
                    scan_pins_changed |= apply_scan_selection(
                        &scan_results,
                        false,
                        &mut pinned_apps,
                        &mut scan_undo_backup,
                        &mut scan_status_note,
                        try_save_pinned_apps,
                    );
                } else {
                    let count = scan_results.len();
                    scan_status_note = Some(format!(
                        "Found {} app{}",
                        count,
                        if count == 1 { "" } else { "s" }
                    ));
                }
                if !scan_pins_changed {
                    refresh_scan_pinned_flags(&mut scan_results, &pinned_apps);
                }
                settings_dirty = true;
            } else if was_scanning && !app_scanner.is_scanning() {
                scan_status_note = Some("App scanner unavailable".into());
                settings_dirty = true;
            }
        }
        if scan_pins_changed {
            let running_wins = enumerate_running_windows();
            dock_items = merge_dock_items(&pinned_apps, &running_wins, &mut icon_cache);
            last_dock_sig = dock_items_signature(&dock_items);
            catalog = AppCatalog::start_with_pins(
                &pinned_apps,
                &cfg.start_pinned_apps,
                &cfg.start_unpinned_apps,
            );
            last_catalog_entries_ver = catalog.entries_version();
            last_catalog_icons_ver = catalog.icons_version();
            if let Some(sv) = spot_pop.as_mut() {
                sv.invalidate_catalog();
                if sv.visible {
                    sv.render(&gfx, &cfg, &mut catalog);
                }
            }
            if let Some(stv) = start_pop.as_mut() {
                stv.invalidate_catalog();
                if stv.visible {
                    let qc_snap = quick_controls.snapshot();
                    stv.render(
                        &gfx,
                        &cfg,
                        &mut catalog,
                        qc_snap.windows_update_pending,
                    );
                }
            }
            refresh_scan_pinned_flags(&mut scan_results, &pinned_apps);
            force_dock_render = true;
        }
        if startup_gpu_trim_pending && startup_time.elapsed() >= Duration::from_secs(5) {
            startup_gpu_trim_pending = false;
            gfx.trim_gpu_memory();
        }
        if startup_update_pending && startup_time.elapsed() >= Duration::from_secs(6) {
            startup_update_pending = false;
            if cfg.auto_check_updates {
                spawn_update_check(&update_tx, &mut update_status);
                if sync_update_indicators(&update_status, &mut island_view, &mut dock_view) {
                    force_dock_render = true;
                }
                settings_dirty = true;
            }
        }
        let mut pending_update_notif: Option<SystemNotification> = None;
        while let Ok(res) = update_rx.try_recv() {
            let is_manual = std::mem::take(&mut manual_update_toast);
            match res {
                Ok(Some(info)) => {
                    update_status = UpdateStatus::Available(info.clone());
                    let mut notif = SystemNotification {
                        id: -1001,
                        event_id: 0,
                        app_name: "ChalzDock".into(),
                        title: format!("Update {} available", info.tag),
                        body: "Click to download & install".into(),
                        avatar_bgra: None,
                        received_unix: now_unix_secs(),
                    };
                    if is_manual {
                        if island_notifications_visible(&cfg, false)
                            && island_view.record_notification(&gfx, &mut notif)
                            && !cfg.dnd_enabled
                        {
                            pending_manual_update_toast = Some(notif);
                        }
                    } else {
                        pending_update_notif = Some(notif);
                    }
                }
                Ok(None) => {
                    update_status = UpdateStatus::UpToDate;
                    if is_manual {
                        let mut notif = SystemNotification {
                            id: -1001,
                            event_id: 0,
                            app_name: "ChalzDock".into(),
                            title: "ChalzDock is up to date".into(),
                            body: format!("Running v{}", env!("CARGO_PKG_VERSION")),
                            avatar_bgra: None,
                            received_unix: now_unix_secs(),
                        };
                        if island_notifications_visible(&cfg, false)
                            && island_view.record_notification(&gfx, &mut notif)
                            && !cfg.dnd_enabled
                        {
                            pending_manual_update_toast = Some(notif);
                        }
                    }
                }
                Err(err) => {
                    update_status = UpdateStatus::Error(err.clone());
                    if is_manual {
                        let mut notif = SystemNotification {
                            id: -1001,
                            event_id: 0,
                            app_name: "ChalzDock".into(),
                            title: "Update check failed".into(),
                            body: err,
                            avatar_bgra: None,
                            received_unix: now_unix_secs(),
                        };
                        if island_notifications_visible(&cfg, false)
                            && island_view.record_notification(&gfx, &mut notif)
                            && !cfg.dnd_enabled
                        {
                            pending_manual_update_toast = Some(notif);
                        }
                    }
                }
            }
            if sync_update_indicators(&update_status, &mut island_view, &mut dock_view) {
                force_dock_render = true;
            }
            settings_dirty = true;
            force_island_render = true;
        }
        while let Ok(res) = install_rx.try_recv() {
            match res {
                Ok(staged) => match spawn_apply_update_helper(&staged) {
                    Ok(()) => {
                        update_status = UpdateStatus::Installing(staged.tag);
                        if sync_update_indicators(&update_status, &mut island_view, &mut dock_view) {
                            force_dock_render = true;
                        }
                        settings_dirty = true;
                        force_island_render = true;
                        running = false;
                        break;
                    }
                    Err(err) => {
                        update_status = UpdateStatus::Error(err.clone());
                        let mut notif = SystemNotification {
                            id: -1001,
                            event_id: 0,
                            app_name: "ChalzDock".into(),
                            title: "Update failed".into(),
                            body: err,
                            avatar_bgra: None,
                            received_unix: now_unix_secs(),
                        };
                        if island_notifications_visible(&cfg, false)
                            && island_view.record_notification(&gfx, &mut notif)
                            && !cfg.dnd_enabled
                        {
                            pending_manual_update_toast = Some(notif);
                        }
                    }
                },
                Err(err) => {
                    update_status = UpdateStatus::Error(err.clone());
                    let mut notif = SystemNotification {
                        id: -1001,
                        event_id: 0,
                        app_name: "ChalzDock".into(),
                        title: "Update failed".into(),
                        body: err,
                        avatar_bgra: None,
                        received_unix: now_unix_secs(),
                    };
                    if island_notifications_visible(&cfg, false)
                        && island_view.record_notification(&gfx, &mut notif)
                        && !cfg.dnd_enabled
                    {
                        pending_manual_update_toast = Some(notif);
                    }
                }
            }
            if sync_update_indicators(&update_status, &mut island_view, &mut dock_view) {
                force_dock_render = true;
            }
            settings_dirty = true;
            force_island_render = true;
        }
        if !running {
            break;
        }
        if let Some(av) = audio_pop.as_mut() {
            if av.visible {
                if last_qc_poll.elapsed() >= Duration::from_millis(2500) {
                    last_qc_poll = Instant::now();
                    quick_controls.request_refresh();
                }
                let current_brightness = if brightness.supported() {
                    brightness.percent()
                } else {
                    None
                };
                let qc_ver = quick_controls.version();
                let mon_ver = monitors_ctrl.version();
                if current_brightness != last_audio_brightness {
                    monitors_ctrl.sync_internal_brightness(current_brightness);
                }
                if current_brightness != last_audio_brightness
                    || qc_ver != last_qc_version
                    || mon_ver != last_monitors_version
                {
                    last_audio_brightness = current_brightness;
                    last_qc_version = qc_ver;
                    last_monitors_version = mon_ver;
                    audio_dirty = true;
                }
                if awake_ctrl.is_active()
                    && last_awake_badge_sync.elapsed() >= Duration::from_secs(30)
                {
                    let now_awake = Instant::now();
                    last_awake_badge_sync = now_awake;
                    av.set_awake_badge(awake_ctrl.badge_label(now_awake));
                    audio_dirty = true;
                }
            }
        }
        if awake_ctrl.mode().is_active() && last_awake_poll.elapsed() >= Duration::from_secs(1) {
            let now_awake = Instant::now();
            last_awake_poll = now_awake;
            if awake_ctrl.poll_expiry(now_awake) {
                island_view.set_awake_active(false);
                if let Some(av) = audio_pop.as_mut() {
                    av.set_awake_badge(None);
                    if av.visible {
                        audio_dirty = true;
                    }
                }
                if island_hud_allowed(&cfg) {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    island_view.post_awake_hud("Off", false);
                }
                force_island_render = true;
                if cfg.widget_awake.on_dock() {
                    force_dock_render = true;
                }
            }
        }
        if awake_ctrl.is_active()
            && cfg.widget_awake.on_dock()
            && last_dock_awake_sync.elapsed() >= Duration::from_secs(30)
        {
            last_dock_awake_sync = Instant::now();
            force_dock_render = true;
        }
        if let Some(sv) = start_pop.as_mut().filter(|v| v.visible) {
            if last_start_update_poll.elapsed() >= Duration::from_secs(5) {
                last_start_update_poll = Instant::now();
                quick_controls.request_windows_update_refresh();
            }
            let qc_ver = quick_controls.version();
            if qc_ver != last_qc_version {
                last_qc_version = qc_ver;
                let qc_snap = quick_controls.snapshot();
                if qc_snap.windows_update_pending != last_start_update_pending {
                    last_start_update_pending = qc_snap.windows_update_pending;
                    sv.render(
                        &gfx,
                        &cfg,
                        &mut catalog,
                        qc_snap.windows_update_pending,
                    );
                }
            }
        }
        let cat_entries_ver = catalog.entries_version();
        let cat_icons_ver = catalog.icons_version();
        if cat_entries_ver != last_catalog_entries_ver || cat_icons_ver != last_catalog_icons_ver {
            last_catalog_entries_ver = cat_entries_ver;
            last_catalog_icons_ver = cat_icons_ver;
            if let Some(sv) = spot_pop.as_mut().filter(|v| v.visible) {
                sv.render(&gfx, &cfg, &mut catalog);
            }
            if let Some(sv) = start_pop.as_mut().filter(|v| v.visible) {
                let qc_snap = quick_controls.snapshot();
                last_start_update_pending = qc_snap.windows_update_pending;
                sv.render(
                    &gfx,
                    &cfg,
                    &mut catalog,
                    qc_snap.windows_update_pending,
                );
            }
        }

        // Periodic background polls — diff before redrawing & skip heavy work while hidden
        let win_poll_fast = preview_pop.is_visible(|h| h.visible)
            || expose_pop.is_visible(|h| h.visible)
            || start_pop.is_visible(|v| v.visible)
            || spot_pop.is_visible(|v| v.visible);
        let win_poll_interval = if win_poll_fast {
            Duration::from_millis(700)
        } else {
            Duration::from_millis(1000)
        };
        if last_win_poll.elapsed() >= win_poll_interval && !dock_view.is_fully_hidden() {
            last_win_poll = Instant::now();
            let running_wins = enumerate_running_windows();
            let next_items = merge_dock_items(&pinned_apps, &running_wins, &mut icon_cache);
            let next_sig = dock_items_signature(&next_items);
            dock_items = next_items;
            if next_sig != last_dock_sig {
                last_dock_sig = next_sig;
                force_dock_render = true;
            }
            if preview_pop.is_visible(|h| h.visible) {
                if let Some(app_id) = preview_state.shown_app_id.clone() {
                    if let Some(item) = dock_items
                        .iter()
                        .find(|it| it.id == app_id && it.is_running && !it.hwnds.is_empty())
                        .cloned()
                    {
                        let next_windows = build_preview_windows(&item);
                        if next_windows.is_empty() {
                            close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                        } else if preview_windows_snapshot(&next_windows)
                            != preview_state.shown_windows_sig
                        {
                            let anchor = preview_state
                                .last_anchor_center
                                .unwrap_or((mon.bounds.left + 200, mon.bounds.bottom - 40));
                            show_or_update_preview_popup(
                                &mut preview_pop,
                                preview_hwnd,
                                &mut preview_state,
                                &item,
                                anchor,
                                mon.work,
                                mon.bounds,
                                dpi_scale,
                                &gfx,
                                &cfg,
                                &popup_hwnds,
                            );
                        }
                    } else {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    }
                }
            }
            if expose_pop.is_visible(|h| h.visible) {
                if let Some(app_id) = expose_state.shown_app_id.clone() {
                    if let Some(item) = dock_items
                        .iter()
                        .find(|it| it.id == app_id && it.is_running && !it.hwnds.is_empty())
                        .cloned()
                    {
                        let next_windows = build_preview_windows(&item);
                        if next_windows.len() <= 1 {
                            close_expose_popup(
                                &mut expose_pop,
                                expose_hwnd,
                                &mut expose_state,
                                false,
                            );
                        } else if preview_windows_snapshot(&next_windows)
                            != expose_state.shown_windows_sig
                        {
                            let anchor = expose_state
                                .last_anchor_center
                                .unwrap_or((mon.bounds.left + 200, mon.bounds.bottom - 40));
                            show_or_update_expose_popup(
                                &mut expose_pop,
                                expose_hwnd,
                                &mut expose_state,
                                &item,
                                next_windows,
                                anchor,
                                mon.work,
                                mon.bounds,
                                dpi_scale,
                                &gfx,
                                &cfg,
                                false,
                            );
                        }
                    } else {
                        close_expose_popup(
                            &mut expose_pop,
                            expose_hwnd,
                            &mut expose_state,
                            false,
                        );
                    }
                }
            }
        }

        if last_audio_poll.elapsed() >= Duration::from_millis(160) {
            last_audio_poll = Instant::now();
            let (next, changed) = audio.poll();
            if changed {
                audio_state = next;
                requeue_interrupted_notification(
                    island_view.has_notification_toast(),
                    &mut active_notif,
                    &mut pending_notifs,
                    &mut resume_pending_notif,
                );
                island_view.post_volume_hud(audio_state);
                if !dock_view.is_fully_hidden() {
                    force_dock_render = true;
                }
                force_island_render = true;
            }
        }
        let mic_ver = mic_mon.version();
        if mic_ver != last_mic_version {
            last_mic_version = mic_ver;
            let next_mic = mic_mon.snapshot();
            if next_mic != mic_usage {
                let notify_island = next_mic.active
                    && (!mic_usage.active
                        || (next_mic.app_name.is_some()
                            && next_mic.app_name != mic_usage.app_name));
                mic_usage = next_mic;
                island_view.set_mic_usage(mic_usage.clone());
                if notify_island && !cfg.dnd_enabled {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    island_view.post_mic_hud(
                        mic_usage.app_name.as_deref(),
                        mic_usage.muted,
                        false,
                    );
                }
                if let Some(av) = audio_pop.as_mut() {
                    av.set_mic_usage(mic_usage.clone());
                    if av.visible {
                        audio_dirty = true;
                    }
                }
                force_island_render = true;
            }
        }

        while let Some(ev) = storage_svc.poll() {
            let freed_bytes = match &ev {
                StorageEvent::Scanned { .. } => {
                    pending_storage_scans = pending_storage_scans.saturating_sub(1);
                    storage_snap.last_freed_bytes = None;
                    None
                }
                StorageEvent::Cleaned { freed_bytes, .. } => Some(*freed_bytes),
            };
            storage_snap.apply_event(ev);
            // A completed scan must not clear the busy state of a queued scan.
            storage_snap.scanning = pending_storage_scans > 0;
            if let Some(freed_bytes) = freed_bytes {
                requeue_interrupted_notification(
                    island_view.has_notification_toast(),
                    &mut active_notif,
                    &mut pending_notifs,
                    &mut resume_pending_notif,
                );
                island_view.show_shelf_toast(
                    "Storage Cleaned",
                    &format!("Freed {}", format_bytes(freed_bytes)),
                );
                force_island_render = true;
            }
            if stats_pop.is_visible(|sv| sv.visible) {
                stats_dirty = true;
            }
        }

        let stats_visible = stats_pop.is_visible(|v| v.visible);
        let stats_pop_tab = stats_pop
            .as_mut()
            .filter(|v| v.visible)
            .map(|v| v.current_tab());
        let stats_monitor_visible = stats_visible && stats_pop_tab == Some(StatsTab::Monitor);
        let island_stats_open = dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
            && island_view.expanded
            && island_view.current_page() == IslandPage::Stats;
        let island_battery_open = dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
            && island_view.expanded
            && island_view.current_page() == IslandPage::Battery;
        let island_hub_open = dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
            && island_view.expanded
            && island_view.current_page() == IslandPage::Hub;
        let sample_heavy_stats =
            should_sample_heavy_stats(island_stats_open, stats_visible, stats_pop_tab);
        let sample_top_mem = stats_monitor_visible;
        let audio_devices_tab_visible =
            audio_pop.is_visible(|v| v.visible && v.is_devices_tab());
        let sample_battery_rate = island_stats_open
            || island_battery_open
            || stats_monitor_visible
            || audio_devices_tab_visible;
        if prev_sample_battery_rate && !sample_battery_rate {
            stats_worker.cancel_battery_rate_request();
        }
        prev_sample_battery_rate = sample_battery_rate;
        let clock_visible = clock_pop.is_visible(|v| v.visible);
        let stats_interval = if sample_heavy_stats
            || sample_battery_rate
            || stats_visible
            || clock_visible
            || island_hub_open
        {
            Duration::from_millis(1000)
        } else {
            Duration::from_millis(2500)
        };
        if last_stats_poll.elapsed() >= stats_interval {
            last_stats_poll = Instant::now();
            stats_tick_count = stats_tick_count.wrapping_add(1);
            if sample_heavy_stats
                || sample_battery_rate
                || !dock_view.is_fully_hidden()
                || clock_visible
                || island_hub_open
            {
                let poll_gpu = sample_heavy_stats || stats_tick_count.is_multiple_of(2);
                stats_worker.request_sample_with(
                    poll_gpu,
                    sample_heavy_stats,
                    sample_top_mem,
                    sample_battery_rate,
                );
            }
            if let Some(cv) = clock_pop.as_mut() {
                if cv.visible {
                    cv.render(&cfg);
                }
            }
            if stats_visible {
                stats_dirty = true;
            }
        }
        let stats_ver = stats_worker.version();
        if stats_ver != last_stats_version {
            let (next_snap, next_ver) = stats_worker.snapshot_with_version();
            if let Some(bh) = next_snap.battery_health {
                let is_detailed =
                    next_snap.battery_details.is_some() || next_snap.battery_history.is_some();
                let mut audio_battery_changed = false;
                if bh != battery_health {
                    battery_health = bh;
                    audio_battery_changed = true;
                    if cfg.dock_battery_enabled {
                        force_dock_render = true;
                    }
                }
                if is_detailed && cached_connected_batteries != next_snap.connected_batteries {
                    cached_connected_batteries = next_snap.connected_batteries.clone();
                    audio_battery_changed = true;
                }
                if let Some(ref peripherals) = next_snap.connected_peripherals {
                    if cached_connected_peripherals != *peripherals {
                        cached_connected_peripherals = peripherals.clone();
                        audio_battery_changed = true;
                    }
                }
                island_view.set_battery_telemetry(
                    bh,
                    next_snap.battery_details.clone(),
                    next_snap.battery_history.clone(),
                    next_snap.connected_batteries.clone(),
                );
                if let Some(av) = audio_pop.as_mut() {
                    av.set_battery_devices(battery_health, cached_connected_batteries.clone());
                    av.set_connected_peripherals(cached_connected_peripherals.clone());
                    if av.visible && audio_battery_changed {
                        audio_dirty = true;
                    }
                }
            }
            if let Some(sv) = stats_pop.as_mut() {
                sv.set_processes(next_snap.top_memory_apps.clone());
            }
            stats_snap = next_snap;
            last_stats_version = next_ver;
            let cur_dock_stats = (
                stats_snap.cpu_pct,
                stats_snap.ram_pct,
                stats_snap.gpu_pct,
                stats_snap.clock_text.clone(),
            );
            if !dock_view.is_fully_hidden() && cur_dock_stats != last_dock_stats {
                last_dock_stats = cur_dock_stats;
                force_dock_render = true;
            }
            if island_stats_open || island_battery_open || island_hub_open {
                force_island_render = true;
            }
            if stats_visible {
                stats_dirty = true;
            }
        }

        if let Some(cv) = clock_pop
            .as_mut()
            .filter(|cv| cv.visible && cv.is_input_focused())
        {
            let caret_vis = cv.caret_blink_visible();
            if caret_vis != last_clock_caret_vis {
                last_clock_caret_vis = caret_vis;
                cv.render(&cfg);
            }
        } else {
            last_clock_caret_vis = false;
        }

        if clip_pending_deactivate {
            if !clip_pop.is_visible(|v| v.visible) {
                clip_pending_deactivate = false;
            } else {
                let elapsed = overlay_opened_at.elapsed();
                if elapsed >= Duration::from_millis(260) {
                    clip_pending_deactivate = false;
                    let clip_is_foreground = unsafe { GetForegroundWindow() == clip_hwnd };
                    if should_close_pending_clip_deactivate(elapsed, clip_is_foreground) {
                        clip_pop.close(clip_hwnd, |v| v.visible = false);
                        clipboard_prev_fg = None;
                    }
                }
            }
        }

        if app_menu_pending_deactivate {
            if !app_menu_pop.is_visible(|v| v.visible) {
                app_menu_pending_deactivate = false;
            } else {
                let elapsed = overlay_opened_at.elapsed();
                if elapsed >= Duration::from_millis(260) {
                    app_menu_pending_deactivate = false;
                    let app_menu_is_foreground = unsafe { GetForegroundWindow() == app_menu_hwnd };
                    if should_close_pending_app_menu_deactivate(elapsed, app_menu_is_foreground) {
                        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
                    }
                }
            }
        }

        // Release idle popup swapchains after 10s closed & trim DXGI staging buffers
        if last_reap_poll.elapsed() >= Duration::from_secs(2) {
            last_reap_poll = Instant::now();
            let idle_limit = Duration::from_secs(10);
            let mut freed = false;
            freed |= settings_pop.reap_if_idle(idle_limit);
            freed |= start_pop.reap_if_idle(idle_limit);
            freed |= spot_pop.reap_if_idle(idle_limit);
            freed |= clip_pop.reap_if_idle(idle_limit);
            freed |= run_pop.reap_if_idle(idle_limit);
            freed |= tray_pop.reap_if_idle(idle_limit);
            freed |= audio_pop.reap_if_idle(idle_limit);
            freed |= clock_pop.reap_if_idle(idle_limit);
            freed |= stats_pop.reap_if_idle(idle_limit);
            freed |= app_menu_pop.reap_if_idle(idle_limit);
            if preview_pop
                .closed_at
                .is_some_and(|at| at.elapsed() >= idle_limit)
            {
                if let Some(pv) = preview_pop.as_mut() {
                    pv.view.clear();
                }
            }
            freed |= preview_pop.reap_if_idle(idle_limit);
            if expose_pop
                .closed_at
                .is_some_and(|at| at.elapsed() >= idle_limit)
            {
                if let Some(ep) = expose_pop.as_mut() {
                    ep.view.clear();
                }
            }
            freed |= expose_pop.reap_if_idle(idle_limit);
            freed |= stack_pop.reap_if_idle(idle_limit);
            freed |= alt_tab_pop.reap_if_idle(idle_limit);
            if freed {
                gfx.trim_gpu_memory();
            }
        }

        if pending_bt_device_refresh
            && last_bt_device_refresh
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(1500))
        {
            pending_bt_device_refresh = false;
            last_bt_device_refresh = Some(Instant::now());
            quick_controls.request_refresh();
        }
        let qc_ver_now = quick_controls.version();
        if qc_ver_now != bt_hud.last_version && qc_ver_now > 0 {
            let qc_snap = quick_controls.snapshot();
            let transitions = bt_hud.update_from_snapshot(&qc_snap);
            if !transitions.is_empty() && island_hud_allowed(&cfg) {
                for transition in transitions {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    match transition {
                        BluetoothHudTransition::Connected(name) => {
                            island_view.post_bluetooth_hud(&name, true);
                        }
                        BluetoothHudTransition::Disconnected(prev) => {
                            island_view.post_bluetooth_hud(&prev, false);
                        }
                    }
                }
                force_island_render = true;
            }
        }
        let caps_now = is_lock_key_toggled(LockKeyKind::CapsLock);
        if caps_now != last_caps_lock {
            last_caps_lock = caps_now;
            lock_recheck_until = None;
            if island_hud_allowed(&cfg) {
                requeue_interrupted_notification(
                    island_view.has_notification_toast(),
                    &mut active_notif,
                    &mut pending_notifs,
                    &mut resume_pending_notif,
                );
                island_view.post_lock_key_hud(LockKeyKind::CapsLock, caps_now);
                force_island_render = true;
            }
        }
        let num_now = is_lock_key_toggled(LockKeyKind::NumLock);
        if num_now != last_num_lock {
            last_num_lock = num_now;
            lock_recheck_until = None;
            if island_hud_allowed(&cfg) {
                requeue_interrupted_notification(
                    island_view.has_notification_toast(),
                    &mut active_notif,
                    &mut pending_notifs,
                    &mut resume_pending_notif,
                );
                island_view.post_lock_key_hud(LockKeyKind::NumLock, num_now);
                force_island_render = true;
            }
        }
        if lock_recheck_until.is_some_and(|until| Instant::now() >= until) {
            lock_recheck_until = None;
        }

        if last_power_poll.elapsed() >= Duration::from_millis(1500) {
            last_power_poll = Instant::now();
            if let Some(ev) = power_mon.poll() {
                apply_power_event_to_battery(&mut battery_health, ev);
                island_view.set_battery_health(battery_health);
                if let Some(av) = audio_pop.as_mut() {
                    av.set_battery_devices(battery_health, cached_connected_batteries.clone());
                    if av.visible {
                        audio_dirty = true;
                    }
                }
                if cfg.dock_battery_enabled {
                    force_dock_render = true;
                }
                if stats_visible {
                    stats_dirty = true;
                }
                stats_worker.request_battery_basic();
                last_battery_history_sync = Instant::now();
                if sample_battery_rate {
                    stats_worker.request_sample_with(false, false, false, true);
                }
                if island_hud_allowed(&cfg) {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    island_view.post_power_hud(ev);
                    force_island_render = true;
                }
            }
        }

        if last_stock_sync.elapsed() >= Duration::from_secs(30) {
            last_stock_sync = Instant::now();
            let stocks = crate::sys::stock::WatchlistStore::load();
            if !stocks.is_empty() {
                let quotes = crate::sys::stock::fetch_quotes(&stocks);
                let alerts = crate::sys::stock::evaluate_alerts(&stocks, &quotes.map);
                for (_code, title, body, _level) in alerts {
                    island_view.post_toast(title, body, 5200);
                }
                stock_quotes_cache = quotes.map.clone();
                force_dock_render = true;
                island_view.sync_custom_stocks(
                    stocks,
                    quotes.map,
                    quotes.updated_label,
                    quotes.source,
                );
                force_island_render = true;
            }
            island_view.refresh_custom_memos();
            island_view.sync_custom_api_balances(&api_key_mgr);
            force_island_render = true;
        }

        if cfg.dock_battery_enabled && last_dock_battery_sync.elapsed() >= Duration::from_secs(30) {
            last_dock_battery_sync = Instant::now();
            last_battery_history_sync = Instant::now();
            stats_worker.request_battery_basic();
        } else if last_battery_history_sync.elapsed() >= Duration::from_secs(300) {
            last_battery_history_sync = Instant::now();
            stats_worker.request_battery_basic();
        }

        if last_fs_poll.elapsed() >= Duration::from_millis(400) {
            last_fs_poll = Instant::now();
            taskbar_guard.keep_hidden();
            let fs_now = is_any_true_fullscreen_on_primary();
            if fs_now != suppressed_fullscreen {
                suppressed_fullscreen = fs_now;
                WinKeyHook::set_suppressed(suppressed_fullscreen);
                set_island_window_visible(
                    island_hwnd,
                    dynamic_island_effectively_visible(&cfg, suppressed_fullscreen),
                    island_x,
                    island_y,
                );
                last_island_rgn = None;
                force_dock_render = true;
            }
            let dock_fs_now = is_any_true_fullscreen_on_monitor(mon.bounds, &[]);
            if dock_fs_now != dock_suppressed_fullscreen {
                dock_suppressed_fullscreen = dock_fs_now;
                if dock_suppressed_fullscreen && expose_pop.is_visible(|h| h.visible) {
                    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
                }
                force_dock_render = true;
            }
            if suppressed_fullscreen && expose_pop.is_visible(|h| h.visible) {
                close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
            }
        }

        let notifications_visible = island_notifications_visible(&cfg, suppressed_fullscreen);
        let island_effectively_visible =
            dynamic_island_effectively_visible(&cfg, suppressed_fullscreen);

        // Keep Dock & Dynamic Island cleanly above borderless maximized apps (Spotify, Chrome, Zeron)
        if screen_tool_overlay.is_none()
            && !alt_tab_open
            && last_topmost_pulse.elapsed() >= Duration::from_millis(1800)
        {
            last_topmost_pulse = Instant::now();
            unsafe {
                let _ = SetWindowPos(
                    dock_hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                if island_effectively_visible {
                    let _ = SetWindowPos(
                        island_hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }

        // Cursor edge checks for synchronized Smart Auto-Hide reveal & multi-monitor Dock follow
        let mut cursor_at_edge = false;
        let mut cursor_at_top_center = false;
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                let dock_or_launcher_popup_open = audio_pop.is_visible(|v| v.visible)
                    || stats_pop.is_visible(|v| v.visible)
                    || tray_pop.is_visible(|v| v.visible)
                    || clock_pop.is_visible(|v| v.visible)
                    || stack_pop.is_visible(|v| v.visible)
                    || app_menu_pop.is_visible(|v| v.visible)
                    || expose_pop.is_visible(|h| h.visible)
                    || start_pop.is_visible(|v| v.visible)
                    || spot_pop.is_visible(|v| v.visible)
                    || clip_pop.is_visible(|v| v.visible)
                    || run_pop.is_visible(|v| v.visible);
                if cfg.dock_follow_cursor
                    && cached_monitors.len() >= 2
                    && !dock_view.is_dragging()
                    && !dock_or_launcher_popup_open
                {
                    let edge_px = (7.0 * dpi_scale).round().clamp(4.0, 18.0) as i32;
                    if let Some(next_mon) =
                        monitor_at_dock_edge(pt, cfg.dock_position, &cached_monitors, edge_px)
                    {
                        if next_mon.bounds != mon.bounds {
                            switch_dock_monitor!(next_mon);
                            force_dock_render = true;
                        }
                    }
                }
                cursor_at_edge = cursor_at_dock_edge(pt, mon.bounds, cfg.dock_position);
                let cursor_dip = if island_effectively_visible && island_scale > 0.0 {
                    Some((
                        (pt.x - island_x) as f32 / island_scale,
                        (pt.y - island_y) as f32 / island_scale,
                    ))
                } else {
                    None
                };
                let primary_dpi_scale = dpi_to_scale(monitor_dpi_for_rect(primary_mon.bounds));
                cursor_at_top_center = island_effectively_visible
                    && (cursor_at_island_top_edge(
                        pt,
                        primary_mon.work,
                        cfg.dock_position,
                        island_x,
                        island_w_px,
                        primary_dpi_scale,
                    ) || island_view.cursor_in_reveal_corridor(cursor_dip));
                if island_view.reconcile_live_cursor(cursor_dip) {
                    force_island_render = true;
                }
            }
        }

        while let Ok((gen_id, browsed)) = browse_rx.try_recv() {
            browse_in_progress = false;
            unsafe {
                let _ = EnableWindow(run_hwnd, true);
            }
            if gen_id == browse_generation && run_pop.is_visible(|v| v.visible) {
                if let Some(rv) = run_pop.as_mut() {
                    if let Some(path) = browsed {
                        rv.set_browsed_path(path);
                    }
                    unsafe {
                        let _ = AllowSetForegroundWindow(std::process::id());
                        let _ = SetForegroundWindow(run_hwnd);
                    }
                    rv.render(&gfx, &cfg);
                }
            }
        }

        if let Some(paths) = poll_convert_files_picker_rx(&mut convert_picker_rx) {
            if !paths.is_empty() {
                if !file_converter.snapshot_batch().working {
                    file_converter.clear_batch();
                    last_converter_version = file_converter.version();
                    island_view.set_converter_batch(file_converter.snapshot_batch());
                }
                island_view.add_converter_files(&paths);
                force_island_render = true;
            }
        }

        if let Some(Some(folder)) = poll_convert_output_dir_picker_rx(&mut convert_dir_picker_rx) {
            match validate_local_output_dir(&folder) {
                Ok(valid) => {
                    cfg.converter_output_dir = Some(valid.to_string_lossy().into_owned());
                    cfg.save();
                    island_view.set_converter_output_dir(Some(valid));
                }
                Err(err) => {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    island_view.post_toast("Invalid Save Folder".into(), err, 3000);
                }
            }
            force_island_render = true;
        }

        let conv_ver = file_converter.version();
        if conv_ver != last_converter_version {
            last_converter_version = conv_ver;
            island_view.set_converter_batch(file_converter.snapshot_batch());
            force_island_render = true;
        }

        if let Some(paths) = poll_convert_files_picker_rx(&mut qr_files_picker_rx) {
            if !paths.is_empty() {
                if qr_transfer.is_active() && qr_transfer.snapshot().mode == QrMode::Send {
                    qr_transfer.add_send_files(paths);
                } else {
                    island_view.add_qr_staged_files(&paths);
                }
                force_island_render = true;
            }
        }

        if let Some(Some(folder_res)) = poll_qr_output_dir_picker_rx(&mut qr_dir_picker_rx) {
            match folder_res {
                Ok(valid_dir) => {
                    qr_transfer.set_validated_output_dir(valid_dir);
                    last_qr_version = qr_transfer.version();
                    island_view.set_qr_snapshot(qr_transfer.snapshot());
                }
                Err(err) => {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    island_view.post_toast("Invalid Save Folder".into(), err, 3000);
                }
            }
            force_island_render = true;
        }

        while let Ok((item_id, icon)) = qr_shelf_icon_rx.try_recv() {
            if shelf_store.update_file_icon(item_id, icon) {
                force_island_render = true;
            }
        }

        let qr_ver = qr_transfer.version();
        let qr_active = qr_transfer.is_active();
        if qr_ver != last_qr_version
            || (qr_active && last_qr_countdown_tick.elapsed() >= Duration::from_secs(1))
        {
            last_qr_version = qr_ver;
            last_qr_countdown_tick = Instant::now();
            island_view.set_qr_snapshot(qr_transfer.snapshot());
            force_island_render = true;
        }

        if let Some(picked) = poll_folder_picker_rx(&mut folder_picker_rx) {
            unsafe {
                let _ = EnableWindow(settings_hwnd, true);
            }
            if let Some(folder) = picked {
                if cfg.dock_stacks.len() < MAX_DOCK_STACKS {
                    if let Some(stack_cfg) = make_unique_stack_config(&cfg.dock_stacks, &folder) {
                        cfg.dock_stacks.push(stack_cfg);
                        cfg.clamp_in_place();
                        cfg.save();
                        force_dock_render = true;
                        settings_dirty = true;
                    }
                }
            }
            if settings_visible {
                unsafe {
                    let _ = AllowSetForegroundWindow(std::process::id());
                    let _ = SetForegroundWindow(settings_hwnd);
                }
                settings_dirty = true;
            }
        }

        if let Some(picked) = poll_folder_picker_rx(&mut music_dir_picker_rx) {
            unsafe {
                let _ = EnableWindow(settings_hwnd, true);
            }
            if let Some(folder) = picked {
                cfg.music_library_dir = Some(folder.to_string_lossy().to_string());
                folder_player.set_library_dir(cfg.music_library_dir.clone());
                cfg.save();
            }
            if settings_visible {
                unsafe {
                    let _ = AllowSetForegroundWindow(std::process::id());
                    let _ = SetForegroundWindow(settings_hwnd);
                }
                settings_dirty = true;
            }
        }

        if let Some((stack_id, disabled_settings, outcome)) = poll_icon_picker_rx(&mut icon_picker_rx)
        {
            if disabled_settings {
                unsafe {
                    let _ = EnableWindow(settings_hwnd, true);
                }
            }
            match outcome {
                IconPickerOutcome::Decoded { path, icon } => {
                    let path_str = path.to_string_lossy().trim().to_string();
                    if !path_str.is_empty() {
                        if let Some(stack) = cfg.dock_stacks.iter_mut().find(|s| s.id == stack_id) {
                            dock_view.invalidate_stack_custom_icon(&path_str);
                            dock_view.set_stack_custom_icon_pixels(&gfx, &path_str, Some(icon));
                            stack.custom_icon_path = Some(path_str);
                            cfg.clamp_in_place();
                            cfg.save();
                            force_dock_render = true;
                            settings_dirty = true;
                        }
                    }
                }
                IconPickerOutcome::Invalid => {
                    requeue_interrupted_notification(
                        island_view.has_notification_toast(),
                        &mut active_notif,
                        &mut pending_notifs,
                        &mut resume_pending_notif,
                    );
                    island_view.post_toast(
                        "Stack Icon".into(),
                        "Unsupported or oversized icon".into(),
                        3200,
                    );
                    force_island_render = true;
                }
                IconPickerOutcome::Cancelled => {}
            }
            if disabled_settings && settings_visible {
                unsafe {
                    let _ = AllowSetForegroundWindow(std::process::id());
                    let _ = SetForegroundWindow(settings_hwnd);
                }
                settings_dirty = true;
            }
        }

        if let Some(rx) = stack_icons_rx.as_ref() {
            let mut disconnected = false;
            let mut updated = false;
            loop {
                match rx.try_recv() {
                    Ok((path_str, decoded)) => {
                        let still_referenced = cfg.dock_stacks.iter().any(|s| {
                            s.custom_icon_path.as_deref().map(str::trim) == Some(path_str.as_str())
                        });
                        if still_referenced && !dock_view.has_stack_custom_icon(&path_str) {
                            dock_view.set_stack_custom_icon_pixels(&gfx, &path_str, decoded);
                            updated = true;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                stack_icons_rx = None;
            }
            if updated {
                force_dock_render = true;
            }
        }

        prune_dead_win_key_hook(&mut win_key_hook);
        if !should_keep_win_key_hook(&cfg)
            && win_key_hook
                .as_ref()
                .is_some_and(|hook| !hook.has_active_capture())
        {
            win_key_hook = None;
        }

        if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
            if sh.view.poll_scan() {
                position_stack_popup(
                    stack_hwnd,
                    sh,
                    mon.work,
                    mon.bounds,
                    (dock_origin_x, dock_origin_y),
                    &dock_view,
                    dpi_scale,
                    &cfg,
                    false,
                );
                sh.render_now(&gfx, &cfg, 0.0);
            }
        }

        let now = Instant::now();
        let dt = now.duration_since(last_frame).as_secs_f32().clamp(0.001, 0.05);
        last_frame = now;

        let popup_open = start_pop.is_visible(|v| v.visible)
            || spot_pop.is_visible(|v| v.visible)
            || clip_pop.is_visible(|v| v.visible)
            || run_pop.is_visible(|v| v.visible)
            || tray_pop.is_visible(|v| v.visible)
            || audio_pop.is_visible(|v| v.visible)
            || clock_pop.is_visible(|v| v.visible)
            || stats_pop.is_visible(|v| v.visible)
            || app_menu_pop.is_visible(|v| v.visible)
            || expose_pop.is_visible(|h| h.visible)
            || stack_pop.is_visible(|h| h.visible);

        // Live Window Preview Peek hover dwell / instant swap / graceful dismiss state machine
        let preview_blocked = !cfg.window_preview_enabled
            || popup_open
            || settings_visible
            || screen_tool_overlay.is_some()
            || alt_tab_open
            || dock_view.is_hidden
            || dock_view.is_fully_hidden()
            || dock_view.is_dragging();
        if preview_blocked {
            preview_state.pending_app_id = None;
            preview_state.pending_since = None;
            preview_state.leave_since = None;
            if preview_pop.is_visible(|h| h.visible) {
                close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
            }
        } else if let Some(anchor) = dock_view.hovered_running_app(&dock_items) {
            preview_state.leave_since = None;
            if let Some(item) = dock_items
                .get(anchor.item_idx)
                .filter(|it| it.is_running && !it.hwnds.is_empty())
                .cloned()
            {
                let anchor_center = (
                    dock_origin_x
                        + (((anchor.rect.left + anchor.rect.right) * 0.5) * dpi_scale).round()
                            as i32,
                    dock_origin_y
                        + (((anchor.rect.top + anchor.rect.bottom) * 0.5) * dpi_scale).round()
                            as i32,
                );
                let preview_currently_visible = preview_pop.is_visible(|h| h.visible);
                if preview_currently_visible {
                    let shown_id = preview_pop
                        .as_mut()
                        .and_then(|h| h.view.app_id())
                        .or(preview_state.shown_app_id.as_deref());
                    if shown_id != Some(item.id.as_str()) {
                        // Instant swap (0ms) when sliding across running dock icons
                        show_or_update_preview_popup(
                            &mut preview_pop,
                            preview_hwnd,
                            &mut preview_state,
                            &item,
                            anchor_center,
                            mon.work,
                            mon.bounds,
                            dpi_scale,
                            &gfx,
                            &cfg,
                            &popup_hwnds,
                        );
                    }
                } else if preview_state.pending_app_id.as_deref() != Some(item.id.as_str()) {
                    preview_state.pending_app_id = Some(item.id);
                    preview_state.pending_since = Some(Instant::now());
                } else if preview_state
                    .pending_since
                    .is_some_and(|t| t.elapsed() >= Duration::from_millis(200))
                {
                    show_or_update_preview_popup(
                        &mut preview_pop,
                        preview_hwnd,
                        &mut preview_state,
                        &item,
                        anchor_center,
                        mon.work,
                        mon.bounds,
                        dpi_scale,
                        &gfx,
                        &cfg,
                        &popup_hwnds,
                    );
                }
            }
        } else {
            preview_state.pending_app_id = None;
            preview_state.pending_since = None;
            if preview_pop.is_visible(|h| h.visible) {
                let inside_preview =
                    preview_state.cursor_in_preview || cursor_inside_hwnd(preview_hwnd);
                if inside_preview {
                    preview_state.leave_since = None;
                } else {
                    let leave_at = *preview_state.leave_since.get_or_insert_with(Instant::now);
                    if leave_at.elapsed() >= Duration::from_millis(220) {
                        close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
                    }
                }
            }
        }
        let preview_visible = preview_pop.is_visible(|h| h.visible);

        // Non-blocking DXGI live desktop refraction poll (~30–60 Hz only when Liquid Glass + Live is on).
        // Triggers surface repaints ONLY when a fresh desktop frame actually arrived (idle GPU ~0%).
        let live_glass_active = cfg.is_liquid_glass()
            && cfg.glass_live_refraction
            && live_capture_ok
            && (!dock_view.is_fully_hidden()
                || (island_effectively_visible && !island_view.is_fully_hidden())
                || settings_visible
                || popup_open
                || preview_visible);
        if live_glass_active {
            if last_backdrop_poll.elapsed() >= Duration::from_millis(24) {
                last_backdrop_poll = Instant::now();
                if gfx.poll_live_backdrop() {
                    if !dock_view.is_fully_hidden() {
                        force_dock_render = true;
                    }
                    if island_effectively_visible && !island_view.is_fully_hidden() {
                        force_island_render = true;
                    }
                    if settings_visible {
                        settings_dirty = true;
                    }
                    if audio_pop.is_visible(|v| v.visible) {
                        audio_dirty = true;
                    }
                    if stats_pop.is_visible(|v| v.visible) {
                        stats_dirty = true;
                    }
                    if let Some(cv) = clock_pop.as_mut().filter(|v| v.visible) {
                        cv.render(&cfg);
                    }
                    if let Some(sv) = start_pop.as_mut().filter(|v| v.visible) {
                        let qc_snap = quick_controls.snapshot();
                        sv.render(
                            &gfx,
                            &cfg,
                            &mut catalog,
                            qc_snap.windows_update_pending,
                        );
                    }
                    if let Some(sv) = spot_pop.as_mut().filter(|v| v.visible) {
                        sv.render(&gfx, &cfg, &mut catalog);
                    }
                    if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
                        rv.render(&gfx, &cfg);
                    }
                    if let Some(tv) = tray_pop.as_mut().filter(|v| v.visible) {
                        tv.render(&gfx, &cfg);
                    }
                    if let Some(amv) = app_menu_pop.as_mut().filter(|v| v.visible) {
                        amv.render(&cfg);
                    }
                    if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
                        pv.render_now(&gfx, &cfg, 0.0);
                    }
                    if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
                        ep.render_now(&gfx, &cfg, 0.0);
                    }
                    if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
                        sh.render_now(&gfx, &cfg, 0.0);
                    }
                }
            }
        } else if (!cfg.is_liquid_glass() || !cfg.glass_live_refraction)
            && gfx.release_live_backdrop()
        {
            gfx.trim_gpu_memory();
        }
        let dock_dragging = dock_view.is_dragging();
        let dock_anim = dock_view.tick(
            dt,
            &cfg,
            &dock_items,
            cursor_at_edge,
            popup_open || dock_dragging || preview_visible,
            dock_suppressed_fullscreen,
            mon.bounds,
        );
        let mut media_snap = media_svc.snapshot();
        light_online = media_snap.art_key.starts_with("light|");
        folder_player.tick();
        let folder_snap = folder_player.snapshot();
        folder_ready = folder_snap.loaded || folder_snap.queue_count > 0;
        let folder_sig = (
            folder_snap.has_session,
            folder_snap.title.clone(),
            folder_snap.is_playing,
            folder_snap.queue_count,
            folder_snap.current_index,
            folder_snap.repeat_mode,
            folder_snap.track_list.len(),
        );
        let folder_changed = folder_sig != last_folder_sig;
        if folder_changed {
            last_folder_sig = folder_sig;
        }
        let folder_progress_due = folder_snap.is_playing
            && last_folder_render.elapsed() >= Duration::from_millis(250);
        if folder_ready && !light_online {
            let live_pos = if folder_snap.is_playing {
                folder_snap.paused_secs
                    + folder_snap
                        .started_at
                        .map(|t| t.elapsed().as_secs_f64())
                        .unwrap_or(0.0)
            } else {
                folder_snap.paused_secs
            };
            media_snap.has_session = folder_snap.has_session;
            media_snap.title = folder_snap.title.clone();
            media_snap.artist = folder_snap.artist.clone();
            media_snap.is_playing = folder_snap.is_playing;
            media_snap.position_secs = live_pos;
            media_snap.duration_secs = folder_snap.duration_secs;
            media_snap.track_list = folder_snap.track_list.clone();
            media_snap.current_index = folder_snap.current_index;
            media_snap.repeat_mode = folder_snap.repeat_mode;
            if folder_changed || folder_progress_due {
                last_folder_render = Instant::now();
                media_snap.version = media_snap.version.wrapping_add(1);
            }
        }
        if media_snap.version != last_media_version {
            last_media_version = media_snap.version;
            if !island_view.is_fully_hidden() {
                force_island_render = true;
            }
            if cfg.widget_media.on_dock() {
                force_dock_render = true;
            }
        }
        let ai_ver = ai_mgr.version();
        if ai_ver != last_ai_version {
            last_ai_version = ai_ver;
            island_view.refresh_ai_accounts_cache();
            if !island_view.is_fully_hidden() {
                force_island_render = true;
            }
            if cfg.widget_ai.on_dock() {
                force_dock_render = true;
            }
        }
        let chat_snap = chat_mgr.snapshot();
        if chat_snap.version != last_chat_version {
            last_chat_version = chat_snap.version;
            island_view.sync_ai_chat(&chat_snap);
            if !island_view.is_fully_hidden() {
                force_island_render = true;
            }
        }
        // Drain confirmed Screen Time reset completions (announces success only after disk rename).
        while let Some(reset_res) = screen_time.take_reset_result() {
            last_screentime_version = 0;
            last_screentime_query = None;
            let st_query = island_view.screentime_query_key();
            let view_data = screen_time.query(st_query.0, st_query.1);
            let today_total = if st_query == (ScreenTimeRange::Day, 0) {
                view_data.total_secs
            } else {
                screen_time.query(ScreenTimeRange::Day, 0).total_secs
            };
            island_view.set_screentime_data(view_data, today_total);
            if island_hud_allowed(&cfg) {
                requeue_interrupted_notification(
                    island_view.has_notification_toast(),
                    &mut active_notif,
                    &mut pending_notifs,
                    &mut resume_pending_notif,
                );
                match reset_res {
                    Ok(()) => {
                        island_view.post_toast(
                            "Screen Time Cleared".into(),
                            "Local history reset".into(),
                            2200,
                        );
                    }
                    Err(err_msg) => {
                        island_view.post_toast(
                            "Screen Time Reset Failed".into(),
                            err_msg,
                            3200,
                        );
                    }
                }
            }
            force_island_render = true;
        }
        // Poll Screen Time only when the expanded Hub or Screen Time view is visible (zero idle work).
        let island_effectively_vis =
            dynamic_island_effectively_visible(&cfg, suppressed_fullscreen)
                && !island_view.is_fully_hidden();
        if island_effectively_vis
            && island_view.expanded
            && matches!(
                island_view.current_page(),
                IslandPage::Hub | IslandPage::ScreenTime
            )
        {
            let st_ver = screen_time.version();
            let st_query = island_view.screentime_query_key();
            if st_ver != last_screentime_version || last_screentime_query != Some(st_query) {
                let view_data = screen_time.query(st_query.0, st_query.1);
                let today_total = if st_query == (ScreenTimeRange::Day, 0) {
                    view_data.total_secs
                } else {
                    screen_time.query(ScreenTimeRange::Day, 0).total_secs
                };
                island_view.set_screentime_data(view_data, today_total);
                last_screentime_version = st_ver;
                last_screentime_query = Some(st_query);
                force_island_render = true;
            }
        }
        // Refresh AI local CLI analytics only when AI Analytics page is open (max every 30s),
        // and cancel any queued or in-flight scan immediately on collapse or navigating away.
        let ai_page_open = island_effectively_vis
            && island_view.expanded
            && island_view.current_page() == IslandPage::Ai;
        if was_ai_page_open && !ai_page_open {
            ai_analytics.cancel_pending();
            last_ai_analytics_poll = None;
        }
        was_ai_page_open = ai_page_open;
        let ai_hub_open = island_effectively_vis
            && island_view.expanded
            && island_view.current_page() == IslandPage::Hub;
        if ai_page_open
            && last_ai_analytics_poll
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            ai_analytics.request_refresh();
            last_ai_analytics_poll = Some(Instant::now());
        }
        if ai_page_open || ai_hub_open {
            let ana_ver = ai_analytics.version();
            let ana_query = island_view.ai_analytics_query_key();
            if ana_ver != last_ai_analytics_version || last_ai_analytics_query != Some(ana_query) {
                let snap = ai_analytics.snapshot(ana_query.0, ana_query.1);
                island_view.set_ai_analytics_snapshot(snap);
                island_view.set_ai_usage_windows(ai_analytics.usage_by_days(ana_query.0));
                last_ai_analytics_version = ana_ver;
                last_ai_analytics_query = Some(ana_query);
                force_island_render = true;
            }
        }
        let shelf_ver = shelf_store.version();
        if shelf_ver != last_shelf_version {
            last_shelf_version = shelf_ver;
            if cfg.widget_shelf.on_dock() {
                force_dock_render = true;
            }
        }
        if should_poll_island_clock(
            cfg.dynamic_island_enabled,
            cfg.dock_position.is_top(),
            island_view.is_fully_hidden(),
            last_island_clock_check.elapsed(),
        ) {
            last_island_clock_check = Instant::now();
            let cur_island_clock_min = unsafe {
                let st = windows::Win32::System::SystemInformation::GetLocalTime();
                (st.wHour, st.wMinute)
            };
            if cur_island_clock_min != last_island_clock_min {
                last_island_clock_min = cur_island_clock_min;
                force_island_render = true;
            }
        }
        let weather_ver = weather_svc.version();
        if weather_ver != last_weather_version {
            last_weather_version = weather_ver;
            weather_snap = weather_svc.snapshot();
            if !island_view.is_fully_hidden() {
                force_island_render = true;
            }
            if cfg.widget_weather.on_dock() {
                force_dock_render = true;
            }
        }
        if island_view.is_weather_search_open() {
            let search_state = weather_svc.search_snapshot();
            if search_state.version != last_weather_search_version {
                last_weather_search_version = search_state.version;
                island_view.sync_weather_search(&search_state);
                force_island_render = true;
            }
        }
        let notifications = notif_svc.drain();
        if !notifications.is_empty() {
            let mut badges_changed = false;
            for notif in &notifications {
                badges_changed |= dock_badges.on_notification(notif.id, &notif.app_name);
            }
            if badges_changed
                && sync_dock_badges(
                    &mut dock_view,
                    dock_badges.counts(),
                    cfg.dock_badges_enabled,
                )
            {
                force_dock_render = true;
            }
        }
        let record_notif_history = island_notifications_visible(&cfg, false);
        let allow_notif_banner = should_display_notification_banner(cfg.dnd_enabled, notifications_visible);
        if record_notif_history {
            if let Some(mut notif) = pending_update_notif.take() {
                if island_view.record_notification(&gfx, &mut notif) {
                    if allow_notif_banner {
                        enqueue_pending_notification(&mut pending_notifs, resume_pending_notif, notif);
                    }
                    force_island_render = true;
                }
            }
            while let Ok((title, body)) = sleep_fail_rx.try_recv() {
                let mut notif = SystemNotification {
                    id: -1002,
                    event_id: 0,
                    app_name: "ChalzDock".into(),
                    title: title.into(),
                    body: body.into(),
                    avatar_bgra: None,
                    received_unix: now_unix_secs(),
                };
                if island_view.record_notification(&gfx, &mut notif) {
                    if allow_notif_banner {
                        enqueue_pending_notification(&mut pending_notifs, resume_pending_notif, notif);
                    }
                    force_island_render = true;
                }
            }
            for mut notif in notifications {
                if island_view.record_notification(&gfx, &mut notif) {
                    if allow_notif_banner {
                        enqueue_pending_notification(&mut pending_notifs, resume_pending_notif, notif);
                    }
                    force_island_render = true;
                }
            }
        }
        if allow_notif_banner {
            if !island_view.has_any_toast() && !island_view.is_drag_active() {
                if let Some(notif) = pending_manual_update_toast.take() {
                    island_view.expanded = false;
                    island_view.post_notification(&gfx, &notif);
                    active_notif = Some(notif);
                    force_island_render = true;
                } else if !island_view.expanded {
                    if let Some(notif) = pending_notifs.pop_front() {
                        resume_pending_notif = false;
                        island_view.post_notification(&gfx, &notif);
                        active_notif = Some(notif);
                        force_island_render = true;
                    }
                }
            }
        } else {
            if !record_notif_history || cfg.dnd_enabled {
                pending_manual_update_toast = None;
            }
            pending_notifs.clear();
            resume_pending_notif = false;
            active_notif = None;
            if island_view.has_notification_toast() {
                island_view.dismiss_notification_toast();
                force_island_render = true;
            }
            if !record_notif_history {
                while let Ok((title, body)) = sleep_fail_rx.try_recv() {
                    show_warning_alert(title, body);
                }
            }
        }
        island_view.set_visibility_mode(cfg.island_visibility_mode);
        island_view.set_hover_hide_delay_ms(cfg.island_hover_hide_delay_ms);
        island_view.set_effectively_visible(island_effectively_visible);
        if island_view.poll_memo_reminders() {
            force_island_render = true;
        }
        let (island_spring, island_wave, island_timer_tick) = island_view.tick(
            dt,
            &media_snap,
            &weather_snap,
            dock_view.is_hidden,
            cursor_at_top_center,
        );
        sync_island_slider_capture(island_hwnd, island_view.is_slider_dragging());
        if island_timer_tick && cfg.widget_timer.on_dock() {
            force_dock_render = true;
        }
        let kb_open_now = island_view.is_keyboard_input_active();
        let modal_open_now = island_view.is_custom_modal_open();
        if modal_open_now && !ISLAND_MODAL_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
            ISLAND_MODAL_ORIGIN_FG.store(
                unsafe { GetForegroundWindow().0 as isize },
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        ISLAND_MODAL_ACTIVE.store(modal_open_now, std::sync::atomic::Ordering::Relaxed);
        ISLAND_DOCK_HWND.store(dock_hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        ISLAND_ISLAND_HWND.store(island_hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        if !was_island_kb_open && kb_open_now {
            set_island_keyboard_focus(island_hwnd, true, &mut weather_prev_fg);
        } else if was_island_kb_open && !kb_open_now {
            set_island_keyboard_focus(island_hwnd, false, &mut weather_prev_fg);
            if !island_view.is_weather_search_open() {
                weather_svc.clear_search();
                last_weather_search_version = u64::MAX;
            }
        }
        was_island_kb_open = kb_open_now;
        if island_view.has_any_toast() {
            requeue_interrupted_notification(
                !island_view.has_notification_toast(),
                &mut active_notif,
                &mut pending_notifs,
                &mut resume_pending_notif,
            );
        } else {
            active_notif = None;
        }

        let want_notif_suppress = should_suppress_native_toasts(
            &cfg,
            suppressed_fullscreen,
            island_view.expanded,
            pending_notifs.len(),
        );
        if want_notif_suppress != last_notif_suppress {
            notif_svc.set_suppress_native(want_notif_suppress);
            last_notif_suppress = want_notif_suppress;
        }

        if dock_anim || force_dock_render {
            let (ai_provider, ai_label, ai_pct, ai_tooltip) = if cfg.widget_ai.on_dock() {
                summarize_dock_ai_widget(&ai_mgr, |p| island_view.cached_active_slot_id(p))
            } else {
                (None, "AI", None, String::new())
            };
            let (timer_running, timer_text, timer_progress) = if cfg.widget_timer.on_dock() {
                island_view.timer_status_snapshot()
            } else {
                (false, String::new(), 0.0)
            };
            let (shelf_count, shelf_preview) = if cfg.widget_shelf.on_dock() {
                summarize_dock_shelf_widget(&shelf_store)
            } else {
                (0, String::new())
            };
            let awake_badge = if cfg.widget_awake.on_dock() {
                awake_ctrl.badge_label(Instant::now())
            } else {
                None
            };
            let (stock_name, stock_price, stock_pct, stock_up, stock_tooltip) =
                if cfg.widget_stock.on_dock() {
                    summarize_dock_stock_widget(
                        &crate::sys::stock::WatchlistStore::load(),
                        &stock_quotes_cache,
                    )
                } else {
                    (String::new(), String::new(), String::new(), true, String::new())
                };
            let dock_widgets_data = DockWidgetsData {
                media: &media_snap,
                weather: &weather_snap,
                stock_name: &stock_name,
                stock_price: &stock_price,
                stock_pct: &stock_pct,
                stock_up,
                stock_tooltip: &stock_tooltip,
                ai_provider,
                ai_label,
                ai_pct,
                ai_tooltip: &ai_tooltip,
                timer_running,
                timer_text: &timer_text,
                timer_progress,
                shelf_count,
                shelf_preview: &shelf_preview,
                awake_badge: awake_badge.as_deref(),
                battery_has_battery: battery_health.has_battery,
                battery_pct: battery_health.percent,
                battery_charging: battery_health.charging,
                battery_ac_online: battery_health.ac_online,
                dnd_enabled: cfg.dnd_enabled,
            };
            dock_view.render(
                &gfx,
                &cfg,
                &dock_items,
                audio_state,
                &stats_snap,
                &dock_widgets_data,
                popup_open || dock_dragging || preview_visible,
            );
            force_dock_render = false;
        }
        if island_effectively_visible
            && (island_spring || island_wave || island_timer_tick || force_island_render)
        {
            island_view.render(
                &gfx,
                &cfg,
                &media_snap,
                audio_state,
                &ai_mgr,
                &weather_snap,
                &shelf_store,
                &stats_snap,
                &battery_health,
                &update_status,
            );
            force_island_render = false;
        }

        HIT_STATE.with(|h| {
            let mut st = h.borrow_mut();
            st.dock_pos = cfg.dock_position;
            st.dock_host_w = dock_view.host_width;
            st.dock_host_h = dock_view.host_height;
            st.dock_hit_rect = (
                dock_view.dock_rect.left,
                dock_view.dock_rect.top,
                dock_view.dock_rect.right,
                dock_view.dock_rect.bottom,
            );
            st.dock_hidden = dock_view.is_hidden;
            let island_hit_top = if island_view.drag_hover_active() {
                0.0
            } else {
                island_view.pill_rect.top
            };
            st.island_hit_rect = (
                island_view.pill_rect.left,
                island_hit_top,
                island_view.pill_rect.right,
                island_view.pill_rect.bottom,
            );
            st.island_hidden = island_view.is_hidden || !island_effectively_visible;
            st.island_keyboard_input_active = kb_open_now;
        });

        // Update Win32 kernel hit-test regions so transparent margins pass clicks natively
        // through to foreign/elevated processes (Task Manager, browsers, etc.) without clipping
        // slide-out animations, tooltips, or active controls across all 4 Dock edges.
        let want_dock_rgn = if dock_view.is_fully_hidden()
            || dock_view.dock_rect.right <= dock_view.dock_rect.left + 1.0
            || dock_view.dock_rect.bottom <= dock_view.dock_rect.top + 1.0
            || dock_view.dock_rect.right <= 0.0
            || dock_view.dock_rect.bottom <= 0.0
            || dock_view.dock_rect.left >= dock_view.host_width
            || dock_view.dock_rect.top >= dock_view.host_height
        {
            ((0, 0, 0, 0, 0), None)
        } else {
            let (x1, y1, x2, y2) = match cfg.dock_position {
                DockPosition::Bottom => (
                    ((dock_view.dock_rect.left - 8.0).max(0.0) * dpi_scale).floor() as i32,
                    ((dock_view.dock_rect.top - 20.0).max(0.0) * dpi_scale).floor() as i32,
                    ((dock_view.dock_rect.right + 8.0) * dpi_scale)
                        .ceil()
                        .min(dock_w_px as f32) as i32,
                    dock_h_px as i32,
                ),
                DockPosition::Top => (
                    ((dock_view.dock_rect.left - 8.0).max(0.0) * dpi_scale).floor() as i32,
                    0,
                    ((dock_view.dock_rect.right + 8.0) * dpi_scale)
                        .ceil()
                        .min(dock_w_px as f32) as i32,
                    ((dock_view.dock_rect.bottom + 20.0) * dpi_scale)
                        .ceil()
                        .min(dock_h_px as f32) as i32,
                ),
                DockPosition::Left => (
                    0,
                    ((dock_view.dock_rect.top - 8.0).max(0.0) * dpi_scale).floor() as i32,
                    ((dock_view.dock_rect.right + 20.0) * dpi_scale)
                        .ceil()
                        .min(dock_w_px as f32) as i32,
                    ((dock_view.dock_rect.bottom + 8.0) * dpi_scale)
                        .ceil()
                        .min(dock_h_px as f32) as i32,
                ),
                DockPosition::Right => (
                    ((dock_view.dock_rect.left - 20.0).max(0.0) * dpi_scale).floor() as i32,
                    ((dock_view.dock_rect.top - 8.0).max(0.0) * dpi_scale).floor() as i32,
                    dock_w_px as i32,
                    ((dock_view.dock_rect.bottom + 8.0) * dpi_scale)
                        .ceil()
                        .min(dock_h_px as f32) as i32,
                ),
            };
            let tip_rgn = dock_view.tooltip_rect.map(|tr| {
                let tx1 = ((tr.left - 3.0).max(0.0) * dpi_scale).floor() as i32;
                let ty1 = ((tr.top - 3.0).max(0.0) * dpi_scale).floor() as i32;
                let tx2 = ((tr.right + 3.0) * dpi_scale)
                    .ceil()
                    .min(dock_w_px as f32) as i32;
                let ty2 = ((tr.bottom + 3.0) * dpi_scale)
                    .ceil()
                    .min(dock_h_px as f32) as i32;
                let td = (16.0 * dpi_scale).round() as i32;
                (tx1, ty1, tx2, ty2, td)
            });
            ((x1, y1, x2, y2, 0), tip_rgn)
        };
        if last_dock_rgn != Some(want_dock_rgn) {
            apply_window_hit_rgn(dock_hwnd, want_dock_rgn.0, want_dock_rgn.1);
            last_dock_rgn = Some(want_dock_rgn);
        }

        let want_island_rgn = if !island_effectively_visible
            || island_view.is_fully_hidden()
            || island_view.pill_rect.bottom <= 0.0
            || island_view.pill_rect.bottom <= island_view.pill_rect.top + 1.0
        {
            (0, 0, 0, 0, 0)
        } else {
            island_hit_region_bounds(
                island_view.pill_rect.left,
                island_view.pill_rect.top,
                island_view.pill_rect.right,
                island_view.pill_rect.bottom,
                island_scale,
                island_w_px,
                island_h_px,
                island_view.drag_hover_active(),
            )
        };
        if last_island_rgn != Some(want_island_rgn) {
            apply_window_hit_rgn(island_hwnd, want_island_rgn, None);
            last_island_rgn = Some(want_island_rgn);
        }

        let start_anim = if let Some(sv) = start_pop.as_mut().filter(|v| v.visible) {
            if sv.tick(dt) {
                let qc_snap = quick_controls.snapshot();
                sv.render(
                    &gfx,
                    &cfg,
                    &mut catalog,
                    qc_snap.windows_update_pending,
                );
                true
            } else {
                false
            }
        } else {
            false
        };
        let spot_anim = if let Some(sv) = spot_pop.as_mut().filter(|v| v.visible) {
            if sv.tick(dt) {
                sv.render(&gfx, &cfg, &mut catalog);
                true
            } else {
                false
            }
        } else {
            false
        };
        let run_anim = if let Some(rv) = run_pop.as_mut().filter(|v| v.visible) {
            if rv.tick(dt) {
                rv.render(&gfx, &cfg);
                true
            } else {
                false
            }
        } else {
            false
        };
        let settings_anim = if settings_visible {
            if let Some(sv) = settings_pop.as_mut() {
                let stepped = sv.step_animations(dt);
                if settings_dirty || stepped {
                    if sv.surface.dpi_scale != settings_scale {
                        let _ = sv.resize_scale(settings_scale);
                    }
                    let scan_state = ScanUiState {
                        version: scan_version,
                        scanning: app_scanner.is_scanning(),
                        results: &scan_results,
                        checked_ids: &scan_checked,
                        can_undo: scan_undo_backup.is_some(),
                        status_note: scan_status_note.as_deref(),
                    };
                    sv.render(
                        &gfx,
                        &cfg,
                        startup_enabled,
                        ai_blur_enabled,
                        &update_status,
                        &scan_state,
                    );
                }
                stepped || sv.has_active_animations()
            } else {
                false
            }
        } else {
            false
        };
        let audio_anim = if let Some(av) = audio_pop.as_mut().filter(|v| v.visible) {
            let stepped = av.step_animations(dt);
            if audio_dirty || stepped {
                let qc_snap = quick_controls.snapshot();
                last_qc_version = qc_snap.version;
                let (mon_ver, mon_snap) = monitors_ctrl.snapshot_with_version();
                last_monitors_version = mon_ver;
                av.render(
                    &gfx,
                    &cfg,
                    audio_state,
                    last_audio_brightness,
                    &qc_snap,
                    &mon_snap,
                );
            }
            stepped || av.has_active_animations()
        } else {
            false
        };
        let stats_anim = if let Some(sv) = stats_pop.as_mut().filter(|v| v.visible) {
            let stepped = sv.step_animations(dt);
            if stats_dirty || stepped {
                sv.render(&cfg, &stats_snap, &battery_health, &storage_snap);
            }
            stepped || sv.has_active_animations()
        } else {
            false
        };
        let preview_anim = if let Some(pv) = preview_pop.as_mut().filter(|h| h.visible) {
            if pv.view.tick(dt) {
                pv.view.sync_thumbnails(preview_hwnd, pv.dpi_scale);
                pv.render_now(&gfx, &cfg, dt);
                true
            } else {
                false
            }
        } else {
            false
        };
        let expose_anim = if let Some(ep) = expose_pop.as_mut().filter(|h| h.visible) {
            if ep.view.tick(dt) {
                ep.view.sync_thumbnails(expose_hwnd, ep.dpi_scale);
                ep.render_now(&gfx, &cfg, dt);
                true
            } else {
                false
            }
        } else {
            false
        };
        let stack_anim = if let Some(sh) = stack_pop.as_mut().filter(|h| h.visible) {
            if sh.view.tick(dt) {
                sh.render_now(&gfx, &cfg, dt);
                true
            } else {
                false
            }
        } else {
            false
        };
        let alt_tab_anim = if alt_tab_open {
            if let Some(av) = alt_tab_pop.as_mut() {
                let stepped = av.step_animations(dt);
                if stepped || force_alt_tab_render {
                    av.render(&gfx, &cfg);
                    force_alt_tab_render = false;
                }
                stepped
            } else {
                false
            }
        } else {
            false
        };
        let preview_timer_pending =
            preview_state.pending_since.is_some() || preview_state.leave_since.is_some();

        // Adaptive pacing: 60/120Hz VSync for springs/drag/smooth scroll, ~18fps for media equalizer, 150ms deep idle sleep
        if EVENTS.with(|q| !q.borrow().is_empty()) {
            continue;
        }
        if dock_anim
            || dock_view.is_animating()
            || dock_dragging
            || (island_effectively_visible && island_spring)
            || start_anim
            || spot_anim
            || run_anim
            || settings_anim
            || audio_anim
            || stats_anim
            || preview_anim
            || expose_anim
            || stack_anim
            || alt_tab_anim
            || force_alt_tab_render
        {
            unsafe {
                let _ = DwmFlush();
            }
        } else if lock_recheck_until.is_some() || screen_tool_overlay.is_some() {
            unsafe {
                let _ = MsgWaitForMultipleObjects(None, false, 15, QS_ALLINPUT);
            }
        } else if live_glass_active
            || preview_timer_pending
            || clip_pending_deactivate
            || app_menu_pending_deactivate
            || (island_effectively_visible && island_view.has_pending_hide_grace())
            || island_view.is_drag_active()
        {
            unsafe {
                let _ = MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
            }
        } else if island_effectively_visible && island_wave {
            unsafe {
                let _ = MsgWaitForMultipleObjects(None, false, 55, QS_ALLINPUT);
            }
        } else {
            unsafe {
                let _ = MsgWaitForMultipleObjects(None, false, 150, QS_ALLINPUT);
            }
        }
    }

    SCREEN_TOOL_ACTIVE.store(false, Ordering::Release);
    SCREEN_TOOL_DRAGGING.store(false, Ordering::Release);
    drop(screen_tool_overlay);
    if let Some(hwnd) = screen_tool_hwnd.take() {
        unsafe {
            if GetCapture() == hwnd {
                SCREEN_TOOL_RELEASING_CAPTURE.store(true, Ordering::Release);
                let _ = ReleaseCapture();
                SCREEN_TOOL_RELEASING_CAPTURE.store(false, Ordering::Release);
            }
            let _ = DestroyWindow(hwnd);
        }
    }
    release_settings_capture(settings_hwnd);
    close_preview_popup(&mut preview_pop, preview_hwnd, &mut preview_state);
    close_expose_popup(&mut expose_pop, expose_hwnd, &mut expose_state, false);
    close_stack_popup(&mut stack_pop, stack_hwnd);
    close_alt_tab_overlay(
        &mut alt_tab_pop,
        alt_tab_hwnd,
        &mut alt_tab_open,
        &mut force_alt_tab_render,
        &mut alt_tab_gen,
                                    &mut alt_tab_capture_cancel,
        win_key_hook.as_ref(),
    );
    drop(alt_tab_pop);
    if let Some(hwnd) = alt_tab_hwnd.take() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    qr_transfer.shutdown();
    stats_worker.shutdown_and_flush(Duration::from_millis(250));
    screen_time.shutdown_and_flush(Duration::from_millis(250));
    if wts_session_registered {
        unsafe {
            let _ = WTSUnRegisterSessionNotification(dock_hwnd);
        }
    }
    drop(preview_pop);
    drop(expose_pop);
    drop(stack_pop);
    drop(settings_pop);
    drop(shelf_drop_guard);
    drop(raw_keyboard_guard);
    drop(power_brightness_notify);
    unsafe {
        let _ = UnregisterHotKey(dock_hwnd, HOTKEY_SPOTLIGHT_ALT);
        let _ = UnregisterHotKey(dock_hwnd, HOTKEY_SPOTLIGHT_CTRL);
        let _ = UnregisterHotKey(dock_hwnd, HOTKEY_REVEAL_DOCK);
        let _ = sync_global_shortcuts(dock_hwnd, false, &mut global_shortcuts_state);
        let _ = DestroyWindow(preview_hwnd);
        let _ = DestroyWindow(expose_hwnd);
        let _ = DestroyWindow(stack_hwnd);
        let _ = DestroyWindow(run_hwnd);
        let _ = DestroyWindow(settings_hwnd);
        let _ = DestroyWindow(app_menu_hwnd);
        let _ = DestroyWindow(stats_hwnd);
        let _ = DestroyWindow(clock_hwnd);
        let _ = DestroyWindow(audio_hwnd);
        let _ = DestroyWindow(tray_hwnd);
        let _ = DestroyWindow(spot_hwnd);
        let _ = DestroyWindow(clip_hwnd);
        let _ = DestroyWindow(start_hwnd);
        let _ = RemoveClipboardFormatListener(island_hwnd);
        let _ = DestroyWindow(island_hwnd);
        let _ = DestroyWindow(dock_hwnd);
    }
}

const GLOBAL_SHORTCUT_SPECS: [(i32, u32, &str); 20] = [
    (HOTKEY_CONTROL_CENTER, VK_C.0 as u32, "Ctrl+Alt+C"),
    (HOTKEY_SYSTEM_MONITOR, VK_M.0 as u32, "Ctrl+Alt+M"),
    (HOTKEY_CLOCK_POPUP, VK_T.0 as u32, "Ctrl+Alt+T"),
    (HOTKEY_TOGGLE_ISLAND, VK_I.0 as u32, "Ctrl+Alt+I"),
    (HOTKEY_SETTINGS, VK_OEM_COMMA.0 as u32, "Ctrl+Alt+,"),
    (HOTKEY_COLOR_PICKER, VK_P.0 as u32, "Ctrl+Alt+P"),
    (HOTKEY_REGION_SNIP, VK_S.0 as u32, "Ctrl+Alt+S"),
    (HOTKEY_TEXT_EXTRACT, VK_O.0 as u32, "Ctrl+Alt+O"),
    (HOTKEY_CLIPBOARD, VK_V.0 as u32, "Ctrl+Alt+V"),
    (HOTKEY_SHOW_DESKTOP, VK_D.0 as u32, "Ctrl+Alt+D"),
    (HOTKEY_SNAP_LEFT, VK_LEFT.0 as u32, "Ctrl+Alt+Left"),
    (HOTKEY_SNAP_RIGHT, VK_RIGHT.0 as u32, "Ctrl+Alt+Right"),
    (HOTKEY_SNAP_TOP, VK_UP.0 as u32, "Ctrl+Alt+Up"),
    (HOTKEY_SNAP_BOTTOM, VK_DOWN.0 as u32, "Ctrl+Alt+Down"),
    (HOTKEY_SNAP_TL, VK_1.0 as u32, "Ctrl+Alt+1"),
    (HOTKEY_SNAP_TR, VK_2.0 as u32, "Ctrl+Alt+2"),
    (HOTKEY_SNAP_BL, VK_3.0 as u32, "Ctrl+Alt+3"),
    (HOTKEY_SNAP_BR, VK_4.0 as u32, "Ctrl+Alt+4"),
    (HOTKEY_SNAP_CENTER, VK_0.0 as u32, "Ctrl+Alt+0"),
    (HOTKEY_SNAP_MAXIMIZE, VK_RETURN.0 as u32, "Ctrl+Alt+Enter"),
];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct GlobalShortcutState {
    registered: [bool; GLOBAL_SHORTCUT_SPECS.len()],
}

impl GlobalShortcutState {
    fn sync_with<R, U>(
        &mut self,
        enabled: bool,
        mut register_fn: R,
        mut unregister_fn: U,
    ) -> Vec<&'static str>
    where
        R: FnMut(i32, u32) -> bool,
        U: FnMut(i32),
    {
        let mut conflicts = Vec::new();
        for (idx, &(id, vk, label)) in GLOBAL_SHORTCUT_SPECS.iter().enumerate() {
            if enabled {
                if !self.registered[idx] {
                    if register_fn(id, vk) {
                        self.registered[idx] = true;
                    } else {
                        conflicts.push(label);
                    }
                }
            } else if self.registered[idx] {
                unregister_fn(id);
                self.registered[idx] = false;
            }
        }
        conflicts
    }
}

fn format_shortcut_conflict_notice(conflicts: &[&str]) -> String {
    match conflicts {
        [] => String::new(),
        [single] => format!("Shortcut in use: {single}"),
        [first, rest @ ..] => format!("Shortcut in use: {first} (+{} more)", rest.len()),
    }
}

fn sync_global_shortcuts(
    dock_hwnd: HWND,
    enabled: bool,
    state: &mut GlobalShortcutState,
) -> Vec<&'static str> {
    state.sync_with(
        enabled,
        |id, vk| unsafe {
            RegisterHotKey(dock_hwnd, id, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, vk).is_ok()
        },
        |id| unsafe {
            let _ = UnregisterHotKey(dock_hwnd, id);
        },
    )
}

fn prune_dead_win_key_hook(win_key_hook: &mut Option<WinKeyHook>) {
    if win_key_hook.as_ref().is_some_and(|hook| !hook.is_alive()) {
        *win_key_hook = None;
    }
}

fn should_keep_win_key_hook(cfg: &AppConfig) -> bool {
    WinKeyHook::should_keep_win_key_hook_alive(cfg)
}

fn sync_win_key_hook_options(cfg: &AppConfig, win_key_hook: &mut Option<WinKeyHook>) {
    prune_dead_win_key_hook(win_key_hook);
    WinKeyHook::set_options(cfg.intercept_win_key, cfg.intercept_win_r);
    WinKeyHook::set_win_a_enabled(cfg.intercept_win_a);
    WinKeyHook::set_block_in_fullscreen(cfg.block_win_key_in_fullscreen);
    if let Some(hook) = win_key_hook.as_ref() {
        hook.set_alt_tab_enabled(cfg.alt_tab_3d_enabled);
    }
    if !should_keep_win_key_hook(cfg)
        && win_key_hook
            .as_ref()
            .is_some_and(|hook| !hook.has_active_capture())
    {
        *win_key_hook = None;
    }
}

fn initial_alt_tab_selection(len: usize, reverse: bool) -> usize {
    if len <= 1 {
        0
    } else if reverse {
        len - 1
    } else {
        1
    }
}

fn active_monitor_work_and_dpi() -> (RECT, f32) {
    unsafe {
        let mut pt = POINT::default();
        let hmon = if GetCursorPos(&mut pt).is_ok() {
            windows::Win32::Graphics::Gdi::MonitorFromPoint(
                pt,
                windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
            )
        } else {
            let fg = GetForegroundWindow();
            if !fg.0.is_null() {
                MonitorFromWindow(
                    fg,
                    windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
                )
            } else {
                windows::Win32::Graphics::Gdi::MonitorFromPoint(
                    POINT { x: 0, y: 0 },
                    windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY,
                )
            }
        };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcMonitor
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        };
        let mut dx = 96u32;
        let mut dy = 96u32;
        let dpi = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0
        {
            (dx as f32 / 96.0).clamp(1.0, 3.0)
        } else {
            1.0
        };
        (work, dpi)
    }
}

fn close_alt_tab_overlay(
    alt_tab_pop: &mut LazyPopup<AltTab3DView>,
    alt_tab_hwnd: Option<HWND>,
    alt_tab_open: &mut bool,
    force_alt_tab_render: &mut bool,
    alt_tab_gen: &mut u64,
    alt_tab_capture_cancel: &mut Option<std::sync::Arc<AtomicBool>>,
    win_key_hook: Option<&WinKeyHook>,
) {
    *alt_tab_gen = alt_tab_gen.wrapping_add(1);
    if let Some(prev) = alt_tab_capture_cancel.take() {
        prev.store(true, Ordering::Release);
    }
    if let Some(view) = alt_tab_pop.as_mut() {
        view.release_session();
    }
    alt_tab_pop.mark_closed();
    if let Some(hwnd) = alt_tab_hwnd {
        hide_overlay(hwnd);
    }
    *alt_tab_open = false;
    *force_alt_tab_render = false;
    if let Some(hook) = win_key_hook {
        hook.set_alt_tab_active(false);
    }
}

fn move_active_window_to_front(windows: &mut Vec<crate::shell::windows::RunningWindow>) {
    if let Some(pos) = windows.iter().position(|w| w.is_active) {
        if pos > 0 {
            let active = windows.remove(pos);
            windows.insert(0, active);
        }
    }
}

fn activate_alt_tab_target(target: HWND) {
    unsafe {
        if target.0.is_null() || !IsWindow(target).as_bool() || IsHungAppWindow(target).as_bool() {
            return;
        }
        let mut activate_hwnd = target;
        let popup = GetLastActivePopup(target);
        if !popup.0.is_null()
            && popup != target
            && IsWindow(popup).as_bool()
            && IsWindowVisible(popup).as_bool()
            && IsWindowEnabled(popup).as_bool()
            && !IsHungAppWindow(popup).as_bool()
        {
            activate_hwnd = popup;
        }
        if IsIconic(target).as_bool() {
            let _ = ShowWindowAsync(target, SW_RESTORE);
        }

        // Avoid AttachThreadInput to foreign threads (which can hang ChalzDock if a target
        // app stops responding mid-switch). SwitchToThisWindow(fAltTab = true) + BringWindowToTop
        // + SetForegroundWindow performs the native Alt-Tab handoff without coupling queues.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        SwitchToThisWindow(activate_hwnd, true);
        let _ = BringWindowToTop(activate_hwnd);
        let _ = SetForegroundWindow(activate_hwnd);
    }
}

fn commit_alt_tab_selection(
    alt_tab_pop: &mut LazyPopup<AltTab3DView>,
    alt_tab_hwnd: Option<HWND>,
    alt_tab_open: &mut bool,
    force_alt_tab_render: &mut bool,
    alt_tab_gen: &mut u64,
    alt_tab_capture_cancel: &mut Option<std::sync::Arc<AtomicBool>>,
    win_key_hook: Option<&WinKeyHook>,
) {
    let target = alt_tab_pop.as_mut().and_then(|v| v.selected_hwnd());
    // Activate the chosen app BEFORE hiding alt_tab_hwnd so Windows hands foreground
    // directly to the target instead of bouncing focus back to the previous window.
    if let Some(target) = target {
        activate_alt_tab_target(target);
    }
    close_alt_tab_overlay(
        alt_tab_pop,
        alt_tab_hwnd,
        alt_tab_open,
        force_alt_tab_render,
        alt_tab_gen,
        alt_tab_capture_cancel,
        win_key_hook,
    );
}

fn next_island_expanded_on_hotkey(
    island_visible: bool,
    currently_expanded: bool,
    settings_visible: bool,
) -> Option<bool> {
    if !island_visible {
        return None;
    }
    if settings_visible && !currently_expanded {
        return None;
    }
    Some(!currently_expanded)
}

fn hotkey_dock_fallback_anchor(dock_view: &DockView, cfg: &AppConfig) -> (f32, f32) {
    let dr = dock_view.dock_rect;
    if cfg.dock_position.is_vertical() {
        ((dr.left + dr.right) * 0.5, (dr.bottom - 56.0).max(dr.top + 24.0))
    } else {
        ((dr.right - 56.0).max(dr.left + 24.0), (dr.top + dr.bottom) * 0.5)
    }
}

fn spotlight_hotkey_id(hotkey: SpotlightHotkey) -> i32 {
    match hotkey {
        SpotlightHotkey::AltSpace => HOTKEY_SPOTLIGHT_ALT,
        SpotlightHotkey::CtrlSpace => HOTKEY_SPOTLIGHT_CTRL,
    }
}

fn register_spotlight_hotkey(hwnd: HWND, hotkey: SpotlightHotkey) -> bool {
    let id = spotlight_hotkey_id(hotkey);
    let mods = match hotkey {
        SpotlightHotkey::AltSpace => MOD_ALT | MOD_NOREPEAT,
        SpotlightHotkey::CtrlSpace => MOD_CONTROL | MOD_NOREPEAT,
    };
    unsafe { RegisterHotKey(hwnd, id, mods, VK_SPACE.0 as u32).is_ok() }
}

fn unregister_spotlight_hotkey(hwnd: HWND, hotkey: SpotlightHotkey) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, spotlight_hotkey_id(hotkey));
    }
}

fn spotlight_hotkey_unavailable_body(hotkey: SpotlightHotkey) -> &'static str {
    match hotkey {
        SpotlightHotkey::AltSpace => "Another app is already using Alt+Space",
        SpotlightHotkey::CtrlSpace => "Another app is already using Ctrl+Space",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastActionEffect {
    Ignored,
    Dismissed { badges_changed: bool },
    OpenedAlerts { badges_changed: bool },
}

fn apply_island_toast_effect(
    action: &IslandAction,
    alerts_visible: bool,
    pending_notifs: &mut VecDeque<SystemNotification>,
    resume_pending_notif: &mut bool,
    active_notif: &mut Option<SystemNotification>,
    dock_badges: &mut DockBadgeTracker,
) -> ToastActionEffect {
    match action {
        IslandAction::OpenNotificationsFromToast => {
            if !alerts_visible {
                return ToastActionEffect::Ignored;
            }
            pending_notifs.clear();
            *resume_pending_notif = false;
            let badges_changed = active_notif
                .take()
                .is_some_and(|n| dock_badges.on_dismiss_notification(n.id, &n.app_name));
            ToastActionEffect::OpenedAlerts { badges_changed }
        }
        IslandAction::DismissToast => {
            let badges_changed = active_notif
                .take()
                .is_some_and(|n| dock_badges.on_dismiss_notification(n.id, &n.app_name));
            ToastActionEffect::Dismissed { badges_changed }
        }
        _ => ToastActionEffect::Ignored,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsFeedback {
    ShortcutUnavailable(SpotlightHotkey),
    WinKeyHookFailed,
    SaveFailed,
}

fn settings_feedback_message(feedback: SettingsFeedback) -> (&'static str, &'static str) {
    match feedback {
        SettingsFeedback::ShortcutUnavailable(hk) => (
            "Shortcut unavailable",
            spotlight_hotkey_unavailable_body(hk),
        ),
        SettingsFeedback::WinKeyHookFailed => (
            "Windows Key Hook Failed",
            "Could not install the low-level Windows key hook.",
        ),
        SettingsFeedback::SaveFailed => (
            "Could Not Save Settings",
            "Settings could not be written to disk.",
        ),
    }
}

#[derive(Debug)]
enum SettingsTxOutcome {
    NoOp,
    Aborted {
        #[allow(dead_code)]
        feedback: SettingsFeedback,
    },
    Committed {
        prev_cfg: Box<AppConfig>,
        warnings: Vec<SettingsFeedback>,
    },
}

trait SettingsTxBackend {
    fn is_win_key_hook_alive(&mut self) -> bool;
    fn start_win_key_hook(&mut self, next_cfg: &AppConfig) -> bool;
    fn sync_win_key_hook(&mut self, active_cfg: &AppConfig);
    fn register_spotlight_hotkey(&mut self, hk: SpotlightHotkey) -> bool;
    fn unregister_spotlight_hotkey(&mut self, hk: SpotlightHotkey);
    fn save_config(&mut self, next_cfg: &AppConfig) -> std::io::Result<()>;
    #[allow(dead_code)]
    fn apply_committed_effects(
        &mut self,
        action: &SettingsAction,
        prev_cfg: &AppConfig,
        cfg: &AppConfig,
    );
    fn emit_feedback(&mut self, feedback: SettingsFeedback, active_cfg: &AppConfig);
    fn reconcile_ui_after_abort(&mut self, active_cfg: &AppConfig);
}

fn summarize_dock_stock_widget(
    watchlist: &[crate::sys::stock::WatchStock],
    quotes: &std::collections::HashMap<String, crate::sys::stock::StockQuote>,
) -> (String, String, String, bool, String) {
    let Some(first) = watchlist.first() else {
        return (
            String::new(),
            "—".to_string(),
            "—".to_string(),
            true,
            "Stocks · Empty".to_string(),
        );
    };
    let name = quotes
        .get(&first.code)
        .map(|q| q.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&first.code)
        .to_string();
    if let Some(q) = quotes.get(&first.code) {
        let up = q.change_pct >= 0.0;
        let price = format!("{:.2}", q.price);
        let pct = format!("{}{:.2}%", if up { "+" } else { "" }, q.change_pct);
        let tooltip = format!("{} {}  {}  {}", name, first.code, price, pct);
        (name, price, pct, up, tooltip)
    } else {
        (
            name.clone(),
            "—".to_string(),
            "—".to_string(),
            true,
            format!("{} {}  —", name, first.code),
        )
    }
}

/// 本地音乐库播放器接入：当内置目录播放器已有曲目且清音播放器管道离线时，
/// 由 FolderPlayer 接管 Dock/灵动岛的播放控制；否则回退到 LightPlayer / GSMTC。
fn route_media_command(
    folder_player: &crate::sys::folder_player::FolderPlayer,
    media_svc: &MediaService,
    folder_ready: bool,
    light_online: bool,
    cmd: MediaCommand,
) {
    if folder_ready && !light_online {
        match cmd {
            MediaCommand::TogglePlayPause => folder_player.play_pause(),
            MediaCommand::Next => folder_player.next(),
            MediaCommand::Previous => folder_player.previous(),
            MediaCommand::SeekSeconds(sec) => folder_player.seek(sec),
            MediaCommand::LaunchPlayer => media_svc.send(cmd),
        }
    } else {
        media_svc.send(cmd);
    }
}

fn apply_settings_config_edit(action: &SettingsAction, cfg: &mut AppConfig) -> bool {
    match action {
        SettingsAction::SetDockPosition(pos) => cfg.dock_position = *pos,
        SettingsAction::SetDockHeight(v) => cfg.dock_height = *v,
        SettingsAction::SetDockRadius(v) => cfg.dock_corner_radius = *v,
        SettingsAction::SetDockBottomGap(v) => cfg.dock_bottom_gap = *v,
        SettingsAction::SetDockOpacity(v) => cfg.dock_opacity = *v,
        SettingsAction::ToggleMagnification => {
            cfg.magnification_enabled = !cfg.magnification_enabled;
        }
        SettingsAction::SetMagnificationScale(v) => cfg.magnification_max_scale = *v,
        SettingsAction::ToggleSmartAutoHide => cfg.smart_auto_hide = !cfg.smart_auto_hide,
        SettingsAction::ToggleDockFollowCursor => {
            cfg.dock_follow_cursor = !cfg.dock_follow_cursor;
        }
        SettingsAction::ToggleDockBadges => cfg.dock_badges_enabled = !cfg.dock_badges_enabled,
        SettingsAction::ToggleLiquidLens => cfg.liquid_lens_enabled = !cfg.liquid_lens_enabled,
        SettingsAction::SetLaunchAnimation(v) => cfg.launch_animation_enabled = *v,
        SettingsAction::SetWindowPreview(v) => cfg.window_preview_enabled = *v,
        SettingsAction::SetDockClickExpose(v) => cfg.dock_click_expose_enabled = *v,
        SettingsAction::RemoveDockStack(id) => cfg.dock_stacks.retain(|s| s.id != *id),
        SettingsAction::ToggleAcrylic => cfg.acrylic_backdrop = !cfg.acrylic_backdrop,
        SettingsAction::SetTheme(preset) => cfg.select_theme(*preset),
        SettingsAction::ToggleGlassLiveRefraction => {
            cfg.glass_live_refraction = !cfg.glass_live_refraction;
        }
        SettingsAction::SetGlassRefraction(v) => cfg.glass_refraction = *v,
        SettingsAction::SetGlassDispersion(v) => cfg.glass_dispersion = *v,
        SettingsAction::SetGlassFrost(v) => cfg.glass_frost = *v,
        SettingsAction::SetGlassTint(v) => cfg.glass_tint = *v,
        SettingsAction::ResetThemeGlass => cfg.reset_theme_glass(),
        SettingsAction::ToggleIslandEnabled => {
            cfg.dynamic_island_enabled = !cfg.dynamic_island_enabled;
        }
        SettingsAction::ToggleIslandHideFullscreen => {
            cfg.dynamic_island_hide_in_fullscreen = !cfg.dynamic_island_hide_in_fullscreen;
        }
        SettingsAction::ToggleIslandNotifications => {
            cfg.island_notifications_enabled = !cfg.island_notifications_enabled;
        }
        SettingsAction::ToggleSuppressNativeToasts => {
            cfg.island_suppress_native_toasts = !cfg.island_suppress_native_toasts;
        }
        SettingsAction::SetIslandScale(v) => cfg.dynamic_island_scale = *v,
        SettingsAction::SetIslandOpacity(v) => cfg.dynamic_island_opacity = *v,
        SettingsAction::SetIslandVisibilityMode(mode) => cfg.island_visibility_mode = *mode,
        SettingsAction::SetIslandHoverHideDelayMs(ms) => {
            let _ = apply_island_hover_hide_delay(cfg, *ms);
        }
        SettingsAction::ToggleScreenTime => cfg.screen_time_enabled = !cfg.screen_time_enabled,
        SettingsAction::ToggleInterceptWinKey => cfg.intercept_win_key = !cfg.intercept_win_key,
        SettingsAction::ToggleInterceptWinR => cfg.intercept_win_r = !cfg.intercept_win_r,
        SettingsAction::SetInterceptWinA(v) => cfg.intercept_win_a = *v,
        SettingsAction::ToggleAltTab3D => cfg.alt_tab_3d_enabled = !cfg.alt_tab_3d_enabled,
        SettingsAction::ToggleAltTab3DReflections => {
            cfg.alt_tab_3d_reflections = !cfg.alt_tab_3d_reflections;
        }
        SettingsAction::SetAltTab3DCardScale(v) => cfg.alt_tab_3d_card_scale = *v,
        SettingsAction::SetAltTab3DTiltDeg(v) => cfg.alt_tab_3d_tilt_deg = *v,
        SettingsAction::SetAltTab3DBackdropDim(v) => cfg.alt_tab_3d_backdrop_dim = *v,
        SettingsAction::SetWidgetMedia(placement) => cfg.widget_media = *placement,
        SettingsAction::SetWidgetWeather(placement) => cfg.widget_weather = *placement,
        SettingsAction::ToggleDockStats => cfg.dock_stats_enabled = !cfg.dock_stats_enabled,
        SettingsAction::ToggleDockStart => cfg.dock_start_enabled = !cfg.dock_start_enabled,
        SettingsAction::ToggleDockSearch => cfg.dock_search_enabled = !cfg.dock_search_enabled,
        SettingsAction::ToggleDockAudio => cfg.dock_audio_enabled = !cfg.dock_audio_enabled,
        SettingsAction::ToggleDockClock => cfg.dock_clock_enabled = !cfg.dock_clock_enabled,
        SettingsAction::ToggleDockTray => cfg.dock_tray_enabled = !cfg.dock_tray_enabled,
        SettingsAction::ToggleDockRecycleBin => {
            cfg.dock_recycle_bin_enabled = !cfg.dock_recycle_bin_enabled;
        }
        SettingsAction::SetWidgetAi(placement) => cfg.widget_ai = *placement,
        SettingsAction::SetWidgetTimer(placement) => cfg.widget_timer = *placement,
        SettingsAction::SetWidgetShelf(placement) => cfg.widget_shelf = *placement,
        SettingsAction::SetWidgetAwake(placement) => cfg.widget_awake = *placement,
        SettingsAction::SetWidgetMemo(placement) => cfg.widget_memo = *placement,
        SettingsAction::SetWidgetStock(placement) => cfg.widget_stock = *placement,
        SettingsAction::SetAppLanguage(lang) => cfg.language = *lang,
        SettingsAction::SetHourFormat(fmt) => cfg.hour_format = *fmt,
        SettingsAction::ToggleTimerAlarmEnabled => {
            cfg.timer_alarm_enabled = !cfg.timer_alarm_enabled;
        }
        SettingsAction::ToggleTimerAlarmFlash => {
            cfg.timer_alarm_flash = !cfg.timer_alarm_flash;
        }
        SettingsAction::SetTimerAlarmSound(sound) => cfg.timer_alarm_sound = sound.clone(),
        SettingsAction::ClearMusicLibraryDir => cfg.music_library_dir = None,
        SettingsAction::ToggleDockBattery => {
            cfg.dock_battery_enabled = !cfg.dock_battery_enabled;
        }
        SettingsAction::ToggleDockQuickTools => {
            cfg.dock_quick_tools_enabled = !cfg.dock_quick_tools_enabled;
        }
        SettingsAction::ToggleDockDnd => cfg.dock_dnd_enabled = !cfg.dock_dnd_enabled,
        SettingsAction::ToggleIslandModStats => cfg.island_mod_stats = !cfg.island_mod_stats,
        SettingsAction::ToggleIslandModScreenTime => {
            cfg.island_mod_screentime = !cfg.island_mod_screentime;
        }
        SettingsAction::ToggleIslandModConverter => {
            cfg.island_mod_converter = !cfg.island_mod_converter;
        }
        SettingsAction::ToggleIslandModAlerts => cfg.island_mod_alerts = !cfg.island_mod_alerts,
        SettingsAction::ToggleIslandModSearch => cfg.island_mod_search = !cfg.island_mod_search,
        SettingsAction::ToggleIslandModTicker => cfg.island_mod_ticker = !cfg.island_mod_ticker,
        SettingsAction::ToggleIslandModBattery => {
            cfg.island_mod_battery = !cfg.island_mod_battery;
        }
        SettingsAction::SetGlobalShortcuts(v) => cfg.global_shortcuts_enabled = *v,
        SettingsAction::SetSpotlightHotkey(hk) => cfg.spotlight_hotkey = *hk,
        SettingsAction::ToggleAutoCheckUpdates => {
            cfg.auto_check_updates = !cfg.auto_check_updates;
        }
        SettingsAction::ResetDefaults => *cfg = AppConfig::default(),
        _ => return false,
    }
    true
}

fn begin_and_save_settings_tx<B: SettingsTxBackend>(
    action: &SettingsAction,
    cfg: &mut AppConfig,
    registered_spotlight_hotkey: &mut Option<SpotlightHotkey>,
    backend: &mut B,
) -> SettingsTxOutcome {
    if let SettingsAction::SetSpotlightHotkey(hk) = action {
        if *registered_spotlight_hotkey == Some(*hk) && cfg.spotlight_hotkey == *hk {
            return SettingsTxOutcome::NoOp;
        }
    }

    let mut next_cfg = cfg.clone();
    if !apply_settings_config_edit(action, &mut next_cfg) {
        return SettingsTxOutcome::NoOp;
    }
    next_cfg.clamp_in_place();

    let hook_action = matches!(
        action,
        SettingsAction::ToggleInterceptWinKey
            | SettingsAction::ToggleInterceptWinR
            | SettingsAction::SetInterceptWinA(_)
            | SettingsAction::ToggleAltTab3D
            | SettingsAction::ResetDefaults
    );
    let mut started_win_key_hook = false;
    let mut warnings: Vec<SettingsFeedback> = Vec::new();
    if hook_action && should_keep_win_key_hook(&next_cfg) && !backend.is_win_key_hook_alive() {
        if backend.start_win_key_hook(&next_cfg) {
            started_win_key_hook = true;
        } else if matches!(action, SettingsAction::ResetDefaults) {
            next_cfg.intercept_win_key = false;
            next_cfg.intercept_win_r = false;
            next_cfg.intercept_win_a = false;
            next_cfg.block_win_key_in_fullscreen = false;
            next_cfg.alt_tab_3d_enabled = false;
            warnings.push(SettingsFeedback::WinKeyHookFailed);
        } else {
            backend.emit_feedback(SettingsFeedback::WinKeyHookFailed, cfg);
            backend.reconcile_ui_after_abort(cfg);
            return SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::WinKeyHookFailed,
            };
        }
    }

    let mut reserved_new_hotkey: Option<SpotlightHotkey> = None;
    let mut old_hotkey_to_release: Option<SpotlightHotkey> = None;
    if matches!(
        action,
        SettingsAction::SetSpotlightHotkey(_) | SettingsAction::ResetDefaults
    ) {
        let target_hk = next_cfg.spotlight_hotkey;
        if *registered_spotlight_hotkey != Some(target_hk) {
            if backend.register_spotlight_hotkey(target_hk) {
                reserved_new_hotkey = Some(target_hk);
                old_hotkey_to_release = *registered_spotlight_hotkey;
            } else if matches!(action, SettingsAction::SetSpotlightHotkey(_)) {
                if started_win_key_hook {
                    backend.sync_win_key_hook(cfg);
                }
                let fb = SettingsFeedback::ShortcutUnavailable(target_hk);
                backend.emit_feedback(fb, cfg);
                backend.reconcile_ui_after_abort(cfg);
                return SettingsTxOutcome::Aborted { feedback: fb };
            } else {
                // ResetDefaults: preserve active registered hotkey (or prior config if unregistered)
                next_cfg.spotlight_hotkey =
                    (*registered_spotlight_hotkey).unwrap_or(cfg.spotlight_hotkey);
                warnings.push(SettingsFeedback::ShortcutUnavailable(target_hk));
            }
        }
    }

    if backend.save_config(&next_cfg).is_err() {
        if let Some(new_hk) = reserved_new_hotkey {
            backend.unregister_spotlight_hotkey(new_hk);
        }
        if started_win_key_hook {
            backend.sync_win_key_hook(cfg);
        }
        backend.emit_feedback(SettingsFeedback::SaveFailed, cfg);
        backend.reconcile_ui_after_abort(cfg);
        return SettingsTxOutcome::Aborted {
            feedback: SettingsFeedback::SaveFailed,
        };
    }

    let prev_cfg = std::mem::replace(cfg, next_cfg);
    if let Some(old_hk) = old_hotkey_to_release {
        backend.unregister_spotlight_hotkey(old_hk);
    }
    if let Some(new_hk) = reserved_new_hotkey {
        *registered_spotlight_hotkey = Some(new_hk);
    }
    if hook_action {
        backend.sync_win_key_hook(cfg);
    }
    SettingsTxOutcome::Committed {
        prev_cfg: Box::new(prev_cfg),
        warnings,
    }
}

#[cfg(test)]
fn execute_settings_transaction<B: SettingsTxBackend>(
    action: &SettingsAction,
    cfg: &mut AppConfig,
    registered_spotlight_hotkey: &mut Option<SpotlightHotkey>,
    backend: &mut B,
) -> SettingsTxOutcome {
    let outcome = begin_and_save_settings_tx(action, cfg, registered_spotlight_hotkey, backend);
    if let SettingsTxOutcome::Committed {
        ref prev_cfg,
        ref warnings,
    } = outcome
    {
        backend.apply_committed_effects(action, prev_cfg, cfg);
        for &w in warnings {
            backend.emit_feedback(w, cfg);
        }
    }
    outcome
}

fn surface_settings_feedback(
    notifications_visible: bool,
    island_view: &mut DynamicIslandView,
    gfx: &GfxContext,
    pending_notifs: &mut VecDeque<SystemNotification>,
    resume_pending_notif: bool,
    title: &'static str,
    body: &'static str,
) {
    if notifications_visible {
        let mut notif = SystemNotification {
            id: -1002,
            event_id: 0,
            app_name: "ChalzDock".into(),
            title: title.into(),
            body: body.into(),
            avatar_bgra: None,
            received_unix: now_unix_secs(),
        };
        if island_view.record_notification(gfx, &mut notif) {
            enqueue_pending_notification(pending_notifs, resume_pending_notif, notif);
        }
    } else {
        show_warning_alert(title, body);
    }
}

#[allow(clippy::too_many_arguments)]
fn toggle_start_menu(
    start_pop: &mut LazyPopup<StartMenuView>,
    spot_pop: &mut LazyPopup<SpotlightView>,
    tray_pop: &mut LazyPopup<TrayPopupView>,
    audio_pop: &mut LazyPopup<AudioPopupView>,
    clock_pop: &mut LazyPopup<ClockPopupView>,
    stats_pop: &mut LazyPopup<StatsPopupView>,
    app_menu_pop: &mut LazyPopup<AppMenuPopupView>,
    start_hwnd: HWND,
    spot_hwnd: HWND,
    tray_hwnd: HWND,
    audio_hwnd: HWND,
    clock_hwnd: HWND,
    stats_hwnd: HWND,
    app_menu_hwnd: HWND,
    mon_work: RECT,
    mon_bounds: RECT,
    dock_origin: (i32, i32),
    dock_view: &DockView,
    start_w_px: i32,
    start_h_px: i32,
    start_scale: f32,
    dpi_scale: f32,
    gfx: &GfxContext,
    cfg: &AppConfig,
    catalog: &mut AppCatalog,
    quick_controls: &crate::sys::quick_controls::QuickControlsController,
    last_qc_version: &mut u64,
    last_start_update_pending: &mut bool,
    last_start_update_poll: &mut Instant,
    overlay_opened_at: &mut Instant,
) {
    if start_pop.is_visible(|v| v.visible) {
        start_pop.close(start_hwnd, |v| v.visible = false);
    } else {
        spot_pop.close(spot_hwnd, |v| v.visible = false);
        close_tray_popup(tray_pop, tray_hwnd);
        close_audio_popup(audio_pop, audio_hwnd);
        clock_pop.close(clock_hwnd, |v| v.visible = false);
        close_stats_popup(stats_pop, stats_hwnd);
        app_menu_pop.close(app_menu_hwnd, |v| v.visible = false);
        if let Some(sv) = start_pop.get_or_init(|| {
            StartMenuView::new(gfx, start_hwnd, start_scale, cfg.acrylic_backdrop)
        }) {
            sv.reset_open();
            let qc_snap = quick_controls.snapshot();
            *last_qc_version = qc_snap.version;
            *last_start_update_pending = qc_snap.windows_update_pending;
            *last_start_update_poll = Instant::now();
            quick_controls.request_windows_update_refresh();
            *overlay_opened_at = Instant::now();
            let anchor = if cfg.dock_position.is_vertical() {
                let fallback = (
                    dock_view.dock_rect.left + cfg.dock_height * 0.5,
                    dock_view.dock_rect.top + 28.0,
                );
                dock_action_anchor_screen(
                    dock_origin,
                    dock_view,
                    DockAction::ToggleStartMenu,
                    fallback,
                    dpi_scale,
                )
            } else {
                (
                    mon_bounds.left + (mon_bounds.right - mon_bounds.left) / 2,
                    mon_bounds.top + (mon_bounds.bottom - mon_bounds.top) / 2,
                )
            };
            let (sx, sy) = anchor_popup_to_dock(
                mon_work,
                mon_bounds,
                cfg.dock_position,
                cfg.dock_height,
                cfg.dock_bottom_gap,
                14.0,
                anchor,
                start_w_px,
                start_h_px,
                dpi_scale,
            );
            show_overlay(
                start_hwnd,
                sx,
                sy,
                start_w_px,
                start_h_px,
                cfg,
            );
            sv.render(gfx, cfg, catalog, qc_snap.windows_update_pending);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn toggle_spotlight(
    spot_pop: &mut LazyPopup<SpotlightView>,
    start_pop: &mut LazyPopup<StartMenuView>,
    tray_pop: &mut LazyPopup<TrayPopupView>,
    spot_hwnd: HWND,
    start_hwnd: HWND,
    tray_hwnd: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dpi_scale: f32,
    gfx: &GfxContext,
    cfg: &AppConfig,
    catalog: &mut AppCatalog,
    running_apps: Vec<(u32, u64, String, String)>,
) {
    if spot_pop.is_visible(|v| v.visible) {
        spot_pop.close(spot_hwnd, |v| v.visible = false);
    } else {
        start_pop.close(start_hwnd, |v| v.visible = false);
        close_tray_popup(tray_pop, tray_hwnd);
        if let Some(sv) = spot_pop.get_or_init(|| {
            SpotlightView::new(gfx, spot_hwnd, dpi_scale, cfg.acrylic_backdrop)
        }) {
            sv.set_running_apps(running_apps);
            sv.reset_open();
            show_overlay(spot_hwnd, x, y, w, h, cfg);
            sv.render(gfx, cfg, catalog);
        }
    }
}

fn collect_own_hwnds(
    dock_hwnd: HWND,
    island_hwnd: HWND,
    expose_hwnd: HWND,
    popup_hwnds: &[HWND],
    alt_tab_hwnd: Option<HWND>,
    screen_tool_hwnd: Option<HWND>,
) -> Vec<HWND> {
    let mut own = Vec::with_capacity(popup_hwnds.len() + 5);
    own.push(dock_hwnd);
    own.push(island_hwnd);
    own.push(expose_hwnd);
    own.extend_from_slice(popup_hwnds);
    if let Some(h) = alt_tab_hwnd {
        own.push(h);
    }
    if let Some(h) = screen_tool_hwnd {
        own.push(h);
    }
    own
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClipboardPasteTarget {
    hwnd: HWND,
    pid: u32,
    creation_time: u64,
}

fn window_process_identity(hwnd: HWND) -> Option<(u32, u64)> {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    let creation_time = query_process_creation_time(pid)?;
    (creation_time != 0).then_some((pid, creation_time))
}

fn capture_clipboard_paste_target(hwnd: HWND, own_hwnds: &[HWND]) -> Option<ClipboardPasteTarget> {
    if hwnd.0.is_null() || own_hwnds.contains(&hwnd) || is_window_elevated_above_self(hwnd) {
        return None;
    }
    let (pid, creation_time) = window_process_identity(hwnd)?;
    if pid == std::process::id() {
        return None;
    }
    Some(ClipboardPasteTarget {
        hwnd,
        pid,
        creation_time,
    })
}

fn kbd_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                ..Default::default()
            },
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_clipboard_action(
    act: ClipboardAction,
    clip_pop: &mut LazyPopup<ClipboardView>,
    clip_hwnd: HWND,
    clip_pending_deactivate: &mut bool,
    clipboard_prev_fg: &mut Option<ClipboardPasteTarget>,
    shelf_store: &mut ShelfStore,
    island_view: &mut DynamicIslandView,
    cfg: &AppConfig,
    gfx: &GfxContext,
    force_island_render: &mut bool,
) {
    match act {
        ClipboardAction::PasteItem(id) => {
            let expected_seq = shelf_store.copy_item_to_clipboard_seq(id);
            clip_pop.close(clip_hwnd, |v| v.visible = false);
            *clip_pending_deactivate = false;
            let target = clipboard_prev_fg.take();
            if let (Some(expected_seq), Some(target)) = (expected_seq, target) {
                send_ctrl_v_paste(target, expected_seq);
            }
        }
        ClipboardAction::CopyItem(id) => {
            let copied = shelf_store.copy_item_to_clipboard(id);
            clip_pop.close(clip_hwnd, |v| v.visible = false);
            *clip_pending_deactivate = false;
            *clipboard_prev_fg = None;
            if copied && island_hud_allowed(cfg) {
                island_view.post_toast("Copied".into(), "Ready to paste".into(), 1800);
                *force_island_render = true;
            }
        }
        ClipboardAction::TogglePin(id) => {
            if shelf_store.toggle_pin(id) {
                if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                    cv.render(gfx, cfg, shelf_store);
                }
                *force_island_render = true;
            }
        }
        ClipboardAction::RemoveItem(id) => {
            if shelf_store.remove(id) {
                if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                    cv.render(gfx, cfg, shelf_store);
                }
                *force_island_render = true;
            }
        }
        ClipboardAction::ClearUnpinned => {
            if shelf_store.clear_unpinned() {
                if let Some(cv) = clip_pop.as_mut().filter(|v| v.visible) {
                    cv.render(gfx, cfg, shelf_store);
                }
                *force_island_render = true;
            }
        }
    }
}

fn send_ctrl_v_paste(target: ClipboardPasteTarget, expected_seq: u32) {
    let raw_hwnd = target.hwnd.0 as usize;
    let expected_pid = target.pid;
    let expected_creation = target.creation_time;
    let _ = std::thread::Builder::new()
        .name("clipboard-paste".into())
        .spawn(move || {
            let target_hwnd = HWND(raw_hwnd as *mut std::ffi::c_void);
            let target_matches = || unsafe {
                IsWindow(target_hwnd).as_bool()
                    && IsWindowVisible(target_hwnd).as_bool()
                    && window_process_identity(target_hwnd)
                        == Some((expected_pid, expected_creation))
                    && !is_window_elevated_above_self(target_hwnd)
                    && GetClipboardSequenceNumber() == expected_seq
            };
            if !target_matches() {
                return;
            }
            unsafe {
                let _ = SetForegroundWindow(target_hwnd);
            }
            std::thread::sleep(Duration::from_millis(45));
            unsafe {
                if GetForegroundWindow() != target_hwnd || !target_matches() {
                    return;
                }
                let mut release_inputs = Vec::with_capacity(11);
                for vk in [
                    VK_CONTROL,
                    VK_LCONTROL,
                    VK_RCONTROL,
                    VK_MENU,
                    VK_LMENU,
                    VK_RMENU,
                    VK_SHIFT,
                    VK_LSHIFT,
                    VK_RSHIFT,
                    VK_LWIN,
                    VK_RWIN,
                ] {
                    if GetAsyncKeyState(vk.0 as i32) < 0 {
                        release_inputs.push(kbd_input(vk, true));
                    }
                }
                if !release_inputs.is_empty() {
                    let sent = SendInput(&release_inputs, std::mem::size_of::<INPUT>() as i32);
                    if sent as usize != release_inputs.len() {
                        return;
                    }
                    // Revalidate foreground focus, process identity, and clipboard sequence immediately before paste.
                    if GetForegroundWindow() != target_hwnd || !target_matches() {
                        return;
                    }
                }
                let paste_inputs = [
                    kbd_input(VK_CONTROL, false),
                    kbd_input(VK_V, false),
                    kbd_input(VK_V, true),
                    kbd_input(VK_CONTROL, true),
                ];
                let sent = SendInput(&paste_inputs, std::mem::size_of::<INPUT>() as i32);
                if sent != paste_inputs.len() as u32 {
                    let fallback_up = [kbd_input(VK_V, true), kbd_input(VK_CONTROL, true)];
                    let _ = SendInput(&fallback_up, std::mem::size_of::<INPUT>() as i32);
                }
            }
        });
}

fn query_process_creation_time(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let res = query_handle_creation_time(raw);
        let _ = CloseHandle(raw);
        res
    }
}

fn query_handle_creation_time(handle: HANDLE) -> Option<u64> {
    let mut creation = windows::Win32::Foundation::FILETIME::default();
    let mut exit = windows::Win32::Foundation::FILETIME::default();
    let mut kernel = windows::Win32::Foundation::FILETIME::default();
    let mut user = windows::Win32::Foundation::FILETIME::default();
    unsafe {
        GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user).ok()?;
    }
    let packed = ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64);
    (packed != 0).then_some(packed)
}

fn collect_running_apps_for_spotlight(
    dock_items: &[DockAppItem],
) -> Vec<(u32, u64, String, String)> {
    let self_pid = std::process::id();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in dock_items.iter().filter(|it| it.is_running) {
        let path_hint = if !item.exe_path.is_empty() {
            item.exe_path.as_str()
        } else {
            item.launch_target.as_str()
        };
        let exe_stem = Path::new(path_hint)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(normalize_badge_app_key)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| normalize_badge_app_key(&item.name));
        for hwnd in &item.hwnds {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(*hwnd, Some(&mut pid));
            }
            if pid != 0 && pid != self_pid && seen.insert(pid) {
                if let Some(creation_time) = query_process_creation_time(pid) {
                    out.push((pid, creation_time, item.name.clone(), exe_stem.clone()));
                }
                break;
            }
        }
    }
    out
}

fn resolve_dock_monitor_after_display_change(
    current: MonitorMetrics,
    cached: &[MonitorMetrics],
    follow_cursor: bool,
    primary: MonitorMetrics,
) -> MonitorMetrics {
    if follow_cursor {
        if let Some(found) = cached.iter().copied().find(|m| m.bounds == current.bounds) {
            return found;
        }
    }
    primary
}

#[derive(Default)]
struct DockBadgeTracker {
    counts: HashMap<String, u32>,
    active_notif_ids: HashMap<i64, String>,
}

impl DockBadgeTracker {
    fn counts(&self) -> &HashMap<String, u32> {
        &self.counts
    }

    fn decrement_key(&mut self, key: &str) -> bool {
        match self.counts.get_mut(key) {
            Some(v) if *v > 1 => {
                *v -= 1;
                true
            }
            Some(_) => {
                self.counts.remove(key);
                true
            }
            None => false,
        }
    }

    fn on_notification(&mut self, notif_id: i64, app_name: &str) -> bool {
        let key = normalize_badge_app_key(app_name);
        if key.is_empty() {
            return false;
        }
        let mut evicted_changed = false;
        if notif_id > 0 {
            if self.active_notif_ids.contains_key(&notif_id) {
                return false;
            }
            if self.active_notif_ids.len() >= 1024 {
                if let Some(&oldest_id) = self.active_notif_ids.keys().min() {
                    if let Some(evicted_key) = self.active_notif_ids.remove(&oldest_id) {
                        evicted_changed |= self.decrement_key(&evicted_key);
                    }
                }
            }
            self.active_notif_ids.insert(notif_id, key.clone());
        }
        let entry = self.counts.entry(key).or_insert(0);
        let next = entry.saturating_add(1);
        if *entry != next {
            *entry = next;
            true
        } else {
            evicted_changed
        }
    }

    fn on_dismiss_notification(&mut self, notif_id: i64, app_name: &str) -> bool {
        if notif_id <= 0 {
            return false;
        }
        let Some(key) = self.active_notif_ids.remove(&notif_id) else {
            return false;
        };
        let fallback_key = if key.is_empty() {
            normalize_badge_app_key(app_name)
        } else {
            key
        };
        self.decrement_key(&fallback_key)
    }

    fn clear_for_item(&mut self, item: &DockAppItem) -> bool {
        let keys = badge_keys_for_app_item(item);
        let mut removed = false;
        for key in &keys {
            removed |= self.counts.remove(key).is_some();
        }
        if !keys.is_empty() {
            self.active_notif_ids.retain(|_, k| !keys.contains(k));
        }
        removed
    }

    fn clear_all(&mut self) -> bool {
        let had = !self.counts.is_empty();
        self.counts.clear();
        self.active_notif_ids.clear();
        had
    }
}

fn notif_matches_history_dismissal(
    notif: &SystemNotification,
    seq_id: u64,
    notif_id: i64,
) -> bool {
    if seq_id > 0 && notif.event_id > 0 {
        notif.event_id == seq_id
    } else {
        notif_id > 0 && notif.id == notif_id
    }
}

fn dismiss_queued_notification_match(
    pending_notifs: &mut VecDeque<SystemNotification>,
    pending_manual_update_toast: &mut Option<SystemNotification>,
    active_notif: &mut Option<SystemNotification>,
    seq_id: u64,
    notif_id: i64,
) -> bool {
    pending_notifs.retain(|n| !notif_matches_history_dismissal(n, seq_id, notif_id));
    if pending_manual_update_toast
        .as_ref()
        .is_some_and(|n| notif_matches_history_dismissal(n, seq_id, notif_id))
    {
        *pending_manual_update_toast = None;
    }
    if active_notif
        .as_ref()
        .is_some_and(|n| notif_matches_history_dismissal(n, seq_id, notif_id))
    {
        *active_notif = None;
        true
    } else {
        false
    }
}

fn clear_all_notification_state(
    dock_badges: &mut DockBadgeTracker,
    pending_notifs: &mut VecDeque<SystemNotification>,
    pending_manual_update_toast: &mut Option<SystemNotification>,
    resume_pending_notif: &mut bool,
    active_notif: &mut Option<SystemNotification>,
) -> bool {
    pending_notifs.clear();
    *pending_manual_update_toast = None;
    *resume_pending_notif = false;
    *active_notif = None;
    dock_badges.clear_all()
}

fn sync_dock_badges(
    dock_view: &mut DockView,
    counts: &HashMap<String, u32>,
    enabled: bool,
) -> bool {
    dock_view.set_app_badges(if enabled {
        counts.clone()
    } else {
        HashMap::new()
    })
}

fn request_sleep_pc(sleep_fail_tx: &std::sync::mpsc::Sender<(&'static str, &'static str)>) {
    let tx = sleep_fail_tx.clone();
    if std::thread::Builder::new()
        .name("sleep-pc".into())
        .spawn(move || {
            if !sleep_pc() {
                let _ = tx.send((
                    "Sleep unavailable",
                    "Windows could not enter sleep mode",
                ));
            }
        })
        .is_err()
    {
        let _ = sleep_fail_tx.send(("Sleep failed", "Could not start sleep request"));
    }
}

fn empty_recycle_bin_async() {
    let _ = std::thread::Builder::new()
        .name("empty-recycle-bin".into())
        .spawn(|| unsafe {
            let _ = SHEmptyRecycleBinW(
                None,
                PCWSTR::null(),
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            );
        });
}

fn process_exe_matches_kill_target(
    live_image_path: &str,
    expected_exe_stem: &str,
    expected_name: &str,
) -> bool {
    let Some(live_stem_raw) = Path::new(live_image_path)
        .file_stem()
        .and_then(|s| s.to_str())
    else {
        return false;
    };
    let live_stem = normalize_badge_app_key(live_stem_raw);
    if live_stem.is_empty() {
        return false;
    }
    let exp_stem = normalize_badge_app_key(expected_exe_stem);
    let exp_name = normalize_badge_app_key(expected_name);
    (!exp_stem.is_empty() && live_stem == exp_stem)
        || (!exp_name.is_empty() && live_stem == exp_name)
}

fn process_identity_matches_kill_target(
    live_creation_time: u64,
    expected_creation_time: u64,
    live_image_path: &str,
    expected_exe_stem: &str,
    expected_name: &str,
) -> bool {
    expected_creation_time != 0
        && live_creation_time == expected_creation_time
        && process_exe_matches_kill_target(live_image_path, expected_exe_stem, expected_name)
}

fn kill_process_by_pid(
    pid: u32,
    expected_creation_time: u64,
    expected_exe_stem: &str,
    expected_name: &str,
) -> bool {
    if pid == 0 || pid == std::process::id() || expected_creation_time == 0 {
        return false;
    }
    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    unsafe {
        let Ok(raw) = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        ) else {
            return false;
        };
        let owned = OwnedHandle(raw);
        let Some(live_creation_time) = query_handle_creation_time(owned.0) else {
            return false;
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        if QueryFullProcessImageNameW(
            owned.0,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_err()
        {
            return false;
        }
        let live_path = String::from_utf16_lossy(&buf[..len as usize]);
        if !process_identity_matches_kill_target(
            live_creation_time,
            expected_creation_time,
            &live_path,
            expected_exe_stem,
            expected_name,
        ) {
            return false;
        }
        TerminateProcess(owned.0, 1).is_ok()
    }
}

enum QuickToolAction {
    StartColorPicker,
    StartRegionSnip,
    StartTextExtract,
    ToggleDnd,
    CycleAwake,
    CheckUpdates,
}

struct ScreenToolCtx<'a> {
    gfx: &'a GfxContext,
    cfg: &'a mut AppConfig,
    hinst: windows::Win32::Foundation::HMODULE,
    dock_hwnd: HWND,
    screen_tool_hwnd: &'a mut Option<HWND>,
    screen_tool_overlay: &'a mut Option<ScreenToolOverlay>,
    ocr_tx: &'a mpsc::Sender<(u64, Result<String, String>)>,
    ocr_gen: &'a mut u64,
    awake_ctrl: &'a mut AwakeController,
    shelf_store: &'a mut ShelfStore,
    island_view: &'a mut DynamicIslandView,
    active_notif: &'a mut Option<SystemNotification>,
    pending_notifs: &'a mut VecDeque<SystemNotification>,
    resume_pending_notif: &'a mut bool,
    force_island_render: &'a mut bool,
    audio_pop: &'a mut LazyPopup<AudioPopupView>,
    audio_hwnd: HWND,
    audio_dirty: &'a mut bool,
    pending_manual_update_toast: &'a mut Option<SystemNotification>,
    start_pop: &'a mut LazyPopup<StartMenuView>,
    start_hwnd: HWND,
    spot_pop: &'a mut LazyPopup<SpotlightView>,
    spot_hwnd: HWND,
    clip_pop: &'a mut LazyPopup<ClipboardView>,
    clip_hwnd: HWND,
    clip_pending_deactivate: &'a mut bool,
    clipboard_prev_fg: &'a mut Option<ClipboardPasteTarget>,
    run_pop: &'a mut LazyPopup<RunPopupView>,
    run_hwnd: HWND,
    browse_generation: &'a mut u64,
    preview_pop: &'a mut LazyPopup<PreviewPopupHost>,
    preview_hwnd: HWND,
    preview_state: &'a mut PreviewHoverState,
    expose_pop: &'a mut LazyPopup<ExposePopupHost>,
    expose_hwnd: HWND,
    expose_state: &'a mut ExposeState,
    stack_pop: &'a mut LazyPopup<StackPopupHost>,
    stack_hwnd: HWND,
    clock_pop: &'a mut LazyPopup<ClockPopupView>,
    clock_hwnd: HWND,
    stats_pop: &'a mut LazyPopup<StatsPopupView>,
    stats_hwnd: HWND,
    tray_pop: &'a mut LazyPopup<TrayPopupView>,
    tray_hwnd: HWND,
    app_menu_pop: &'a mut LazyPopup<AppMenuPopupView>,
    app_menu_hwnd: HWND,
    settings_pop: &'a mut LazyPopup<SettingsWindowView>,
    settings_hwnd: HWND,
    settings_visible: &'a mut bool,
    update_status: &'a mut UpdateStatus,
    update_tx: &'a std::sync::mpsc::Sender<Result<Option<UpdateInfo>, String>>,
    install_tx: &'a std::sync::mpsc::Sender<Result<StagedUpdate, String>>,
    manual_update_toast: &'a mut bool,
    dock_view: &'a mut DockView,
    settings_dirty: &'a mut bool,
    force_dock_render: &'a mut bool,
}

fn audio_popup_dimensions(
    work: RECT,
    bounds: RECT,
    cfg: &AppConfig,
    dpi_scale: f32,
) -> (f32, i32, i32) {
    let (avail_w, avail_h) = popup_available_space_px(
        work,
        bounds,
        cfg.dock_position,
        cfg.dock_height,
        cfg.dock_bottom_gap,
        12.0,
        dpi_scale,
    );
    let scale = fitted_popup_scale(AUDIO_W, AUDIO_H, dpi_scale, avail_w, avail_h);
    let w_px = ((AUDIO_W as f32 * scale).floor() as i32).min(avail_w).max(1);
    let h_px = ((AUDIO_H as f32 * scale).floor() as i32).min(avail_h).max(1);
    (scale, w_px, h_px)
}

fn dispatch_quick_tool_action(
    tool: QuickToolAction,
    just_hid_popup: bool,
    ctx: &mut ScreenToolCtx<'_>,
) {
    match tool {
        QuickToolAction::StartColorPicker => {
            start_screen_tool(ScreenToolMode::ColorPicker, just_hid_popup, ctx);
        }
        QuickToolAction::StartRegionSnip => {
            start_screen_tool(ScreenToolMode::RegionSnip, just_hid_popup, ctx);
        }
        QuickToolAction::StartTextExtract => {
            start_screen_tool(ScreenToolMode::TextExtract, just_hid_popup, ctx);
        }
        QuickToolAction::ToggleDnd => {
            toggle_dnd(
                ctx.cfg,
                ctx.island_view,
                ctx.active_notif,
                ctx.pending_notifs,
                ctx.resume_pending_notif,
                ctx.pending_manual_update_toast,
                ctx.force_island_render,
                ctx.audio_pop,
                ctx.audio_dirty,
            );
            if ctx.cfg.dock_dnd_enabled {
                *ctx.force_dock_render = true;
            }
        }
        QuickToolAction::CycleAwake => {
            cycle_awake(
                ctx.awake_ctrl,
                ctx.cfg,
                ctx.island_view,
                ctx.active_notif,
                ctx.pending_notifs,
                ctx.resume_pending_notif,
                ctx.force_island_render,
                ctx.audio_pop,
                ctx.audio_dirty,
            );
            if ctx.cfg.widget_awake.on_dock() {
                *ctx.force_dock_render = true;
            }
        }
        QuickToolAction::CheckUpdates => {
            trigger_app_update(
                ctx.cfg,
                ctx.update_status,
                ctx.update_tx,
                ctx.install_tx,
                ctx.manual_update_toast,
                ctx.island_view,
                ctx.dock_view,
                ctx.settings_dirty,
                ctx.force_island_render,
                ctx.force_dock_render,
                true,
            );
        }
    }
}

fn summarize_dock_ai_widget<'a>(
    ai_mgr: &AiQuotaManager,
    active_slot_id: impl Fn(AiProvider) -> &'a str,
) -> (Option<AiProvider>, &'static str, Option<u8>, String) {
    let mut best_provider: Option<AiProvider> = None;
    let mut best_tag = "AI";
    let mut best_pct: Option<u8> = None;
    let mut tooltip_parts = Vec::new();

    for provider in AiProvider::ALL {
        let slot_id = active_slot_id(provider);
        let state = ai_mgr.get_state(provider, slot_id);
        if state.windows.is_empty() || state.needs_sign_in {
            continue;
        }
        let max_used = state.windows.iter().map(|w| w.used).fold(0.0f32, f32::max);
        let rem_pct = ((1.0 - max_used).clamp(0.0, 1.0) * 100.0).round() as u8;
        let (tag, name) = match provider {
            AiProvider::Claude => ("CLD", "Claude"),
            AiProvider::Codex => ("GPT", "ChatGPT"),
        };
        tooltip_parts.push(format!("{name} {rem_pct}%"));
        if best_pct.is_none_or(|cur| rem_pct < cur) {
            best_pct = Some(rem_pct);
            best_tag = tag;
            best_provider = Some(provider);
        }
    }

    if tooltip_parts.is_empty() {
        (None, "AI", None, "AI Quota".to_string())
    } else {
        (best_provider, best_tag, best_pct, tooltip_parts.join(" · "))
    }
}

fn summarize_dock_shelf_widget(shelf_store: &ShelfStore) -> (usize, String) {
    let count = shelf_store.items().len();
    let summary = match count {
        0 => "Quick Shelf · Empty".to_string(),
        1 => "Quick Shelf · 1 item".to_string(),
        n => format!("Quick Shelf · {n} items"),
    };
    (count, summary)
}

#[allow(clippy::too_many_arguments)]
fn toggle_dnd(
    cfg: &mut AppConfig,
    island_view: &mut DynamicIslandView,
    active_notif: &mut Option<SystemNotification>,
    pending_notifs: &mut VecDeque<SystemNotification>,
    resume_pending_notif: &mut bool,
    pending_manual_update_toast: &mut Option<SystemNotification>,
    force_island_render: &mut bool,
    audio_pop: &LazyPopup<AudioPopupView>,
    audio_dirty: &mut bool,
) {
    cfg.dnd_enabled = !cfg.dnd_enabled;
    cfg.save();
    island_view.set_dnd_active(cfg.dnd_enabled);
    if cfg.dnd_enabled {
        pending_notifs.clear();
        *resume_pending_notif = false;
        *active_notif = None;
        *pending_manual_update_toast = None;
        if !island_hud_allowed(cfg) && island_view.has_notification_toast() {
            island_view.dismiss_notification_toast();
        }
    }
    if island_hud_allowed(cfg) {
        requeue_interrupted_notification(
            island_view.has_notification_toast(),
            active_notif,
            pending_notifs,
            resume_pending_notif,
        );
        island_view.post_dnd_hud(cfg.dnd_enabled);
    }
    *force_island_render = true;
    if audio_pop.is_visible(|v| v.visible) {
        *audio_dirty = true;
    }
}

#[allow(clippy::too_many_arguments)]
fn cycle_awake(
    awake_ctrl: &mut AwakeController,
    cfg: &AppConfig,
    island_view: &mut DynamicIslandView,
    active_notif: &mut Option<SystemNotification>,
    pending_notifs: &mut VecDeque<SystemNotification>,
    resume_pending_notif: &mut bool,
    force_island_render: &mut bool,
    audio_pop: &mut LazyPopup<AudioPopupView>,
    audio_dirty: &mut bool,
) {
    let now = Instant::now();
    match awake_ctrl.cycle(now) {
        Ok(next) => {
            island_view.set_awake_active(next.is_active());
            if let Some(av) = audio_pop.as_mut() {
                av.set_awake_badge(awake_ctrl.badge_label(now));
                if av.visible {
                    *audio_dirty = true;
                }
            }
            if island_hud_allowed(cfg) {
                requeue_interrupted_notification(
                    island_view.has_notification_toast(),
                    active_notif,
                    pending_notifs,
                    resume_pending_notif,
                );
                island_view.post_awake_hud(next.hud_label(), next.is_active());
            }
            *force_island_render = true;
        }
        Err(()) => {
            if island_hud_allowed(cfg) {
                requeue_interrupted_notification(
                    island_view.has_notification_toast(),
                    active_notif,
                    pending_notifs,
                    resume_pending_notif,
                );
                island_view.post_toast(
                    "Keep Awake".into(),
                    "Keep Awake unavailable".into(),
                    2400,
                );
                *force_island_render = true;
            }
        }
    }
}

fn next_ocr_generation(ocr_gen: &mut u64) -> u64 {
    *ocr_gen = ocr_gen.wrapping_add(1);
    *ocr_gen
}

fn finish_screen_tool(result: ScreenToolResult, ctx: &mut ScreenToolCtx<'_>) {
    SCREEN_TOOL_ACTIVE.store(false, Ordering::Release);
    SCREEN_TOOL_DRAGGING.store(false, Ordering::Release);
    *ctx.screen_tool_overlay = None;
    if let Some(hwnd) = ctx.screen_tool_hwnd.take() {
        unsafe {
            if GetCapture() == hwnd {
                SCREEN_TOOL_RELEASING_CAPTURE.store(true, Ordering::Release);
                let _ = ReleaseCapture();
                SCREEN_TOOL_RELEASING_CAPTURE.store(false, Ordering::Release);
            }
            let _ = DestroyWindow(hwnd);
        }
    }
    match result {
        ScreenToolResult::PickedColor { r, g, b, hex } => {
            let _ = next_ocr_generation(ctx.ocr_gen);
            let (saved_to_shelf, copied) = ctx.shelf_store.push_and_copy_text(&hex);
            if island_hud_allowed(ctx.cfg) {
                requeue_interrupted_notification(
                    ctx.island_view.has_notification_toast(),
                    ctx.active_notif,
                    ctx.pending_notifs,
                    ctx.resume_pending_notif,
                );
                ctx.island_view
                    .post_color_hud(r, g, b, &hex, copied, saved_to_shelf);
            }
            *ctx.force_island_render = true;
        }
        ScreenToolResult::CapturedSnip {
            width,
            height,
            dib_bytes,
            thumb_bgra,
            thumb_w,
            thumb_h,
        } => {
            let _ = next_ocr_generation(ctx.ocr_gen);
            let (saved_to_shelf, copied) = ctx.shelf_store.push_and_copy_image(
                width,
                height,
                dib_bytes,
                thumb_bgra,
                thumb_w,
                thumb_h,
            );
            if island_hud_allowed(ctx.cfg) {
                requeue_interrupted_notification(
                    ctx.island_view.has_notification_toast(),
                    ctx.active_notif,
                    ctx.pending_notifs,
                    ctx.resume_pending_notif,
                );
                ctx.island_view
                    .post_snip_hud(width, height, copied, saved_to_shelf);
            }
            *ctx.force_island_render = true;
        }
        ScreenToolResult::CapturedOcrRegion {
            width,
            height,
            bgra,
        } => {
            let gen_id = next_ocr_generation(ctx.ocr_gen);
            let tx = ctx.ocr_tx.clone();
            let dock_hwnd_raw = ctx.dock_hwnd.0 as isize;
            if std::thread::Builder::new()
                .name("ocr-worker".into())
                .spawn(move || {
                    let result = extract_text_from_bgra(width, height, &bgra);
                    if tx.send((gen_id, result)).is_ok() {
                        unsafe {
                            let _ = PostMessageW(
                                HWND(dock_hwnd_raw as *mut std::ffi::c_void),
                                WM_NULL,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                })
                .is_err()
            {
                if island_hud_allowed(ctx.cfg) {
                    requeue_interrupted_notification(
                        ctx.island_view.has_notification_toast(),
                        ctx.active_notif,
                        ctx.pending_notifs,
                        ctx.resume_pending_notif,
                    );
                    ctx.island_view.post_toast(
                        "Text Extractor".into(),
                        "Could not start OCR worker".into(),
                        2400,
                    );
                }
                *ctx.force_island_render = true;
            }
        }
        ScreenToolResult::Cancelled => {}
    }
}

fn start_screen_tool(mode: ScreenToolMode, just_hid_popup: bool, ctx: &mut ScreenToolCtx<'_>) {
    let _ = next_ocr_generation(ctx.ocr_gen);
    let mut any_popup_was_visible = just_hid_popup;
    if ctx.screen_tool_overlay.is_some() || ctx.screen_tool_hwnd.is_some() {
        any_popup_was_visible = true;
        finish_screen_tool(ScreenToolResult::Cancelled, ctx);
    }

    if ctx.audio_pop.is_visible(|v| v.visible) {
        close_audio_popup(ctx.audio_pop, ctx.audio_hwnd);
        any_popup_was_visible = true;
    }
    if ctx.start_pop.is_visible(|v| v.visible) {
        ctx.start_pop.close(ctx.start_hwnd, |v| v.visible = false);
        any_popup_was_visible = true;
    }
    if ctx.spot_pop.is_visible(|v| v.visible) {
        ctx.spot_pop.close(ctx.spot_hwnd, |v| v.visible = false);
        any_popup_was_visible = true;
    }
    if ctx.clip_pop.is_visible(|v| v.visible) {
        ctx.clip_pop.close(ctx.clip_hwnd, |v| v.visible = false);
        *ctx.clip_pending_deactivate = false;
        *ctx.clipboard_prev_fg = None;
        any_popup_was_visible = true;
    }
    if ctx.run_pop.is_visible(|v| v.visible) {
        close_run_popup(ctx.run_pop, ctx.run_hwnd, ctx.browse_generation);
        any_popup_was_visible = true;
    }
    if ctx.preview_pop.is_visible(|h| h.visible) {
        close_preview_popup(ctx.preview_pop, ctx.preview_hwnd, ctx.preview_state);
        any_popup_was_visible = true;
    }
    if ctx.expose_pop.is_visible(|h| h.visible) {
        close_expose_popup(ctx.expose_pop, ctx.expose_hwnd, ctx.expose_state, false);
        any_popup_was_visible = true;
    }
    if ctx.stack_pop.is_visible(|h| h.visible) {
        close_stack_popup(ctx.stack_pop, ctx.stack_hwnd);
        any_popup_was_visible = true;
    }
    if ctx.clock_pop.is_visible(|v| v.visible) {
        ctx.clock_pop.close(ctx.clock_hwnd, |v| v.visible = false);
        any_popup_was_visible = true;
    }
    if ctx.stats_pop.is_visible(|v| v.visible) {
        close_stats_popup(ctx.stats_pop, ctx.stats_hwnd);
        any_popup_was_visible = true;
    }
    if ctx.tray_pop.is_visible(|v| v.visible) {
        close_tray_popup(ctx.tray_pop, ctx.tray_hwnd);
        any_popup_was_visible = true;
    }
    if ctx.app_menu_pop.is_visible(|v| v.visible) {
        ctx.app_menu_pop
            .close(ctx.app_menu_hwnd, |v| v.visible = false);
        any_popup_was_visible = true;
    }
    if *ctx.settings_visible {
        release_settings_capture(ctx.settings_hwnd);
        ctx.settings_pop.close(ctx.settings_hwnd, |v| {
            v.on_mouse_leave();
            v.surface.release_refract_snap();
        });
        *ctx.settings_visible = false;
        any_popup_was_visible = true;
    }

    if any_popup_was_visible {
        std::thread::sleep(Duration::from_millis(35));
        unsafe {
            let _ = DwmFlush();
        }
    }

    let post_capture_unavailable = |ctx: &mut ScreenToolCtx<'_>| {
        if island_hud_allowed(ctx.cfg) {
            requeue_interrupted_notification(
                ctx.island_view.has_notification_toast(),
                ctx.active_notif,
                ctx.pending_notifs,
                ctx.resume_pending_notif,
            );
            ctx.island_view.post_toast(
                "Screen Capture".into(),
                "Screen capture unavailable".into(),
                2600,
            );
            *ctx.force_island_render = true;
        }
    };

    let Some(capture) = capture_cursor_monitor() else {
        post_capture_unavailable(ctx);
        return;
    };

    let mut cursor_pt = POINT::default();
    let initial_cursor_dip = if unsafe { GetCursorPos(&mut cursor_pt).is_ok() } {
        (
            (cursor_pt.x - capture.origin_x) as f32 / capture.dpi_scale,
            (cursor_pt.y - capture.origin_y) as f32 / capture.dpi_scale,
        )
    } else {
        (
            capture.width_px as f32 * 0.5 / capture.dpi_scale,
            capture.height_px as f32 * 0.5 / capture.dpi_scale,
        )
    };

    let origin_x = capture.origin_x;
    let origin_y = capture.origin_y;
    let width_px = capture.width_px as i32;
    let height_px = capture.height_px as i32;
    SCREEN_TOOL_DPI.store(capture.dpi_scale.to_bits(), Ordering::Relaxed);

    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            w!("ChalzDockScreenTool"),
            w!("ChalzDock Screen Tool"),
            WS_POPUP,
            origin_x,
            origin_y,
            width_px,
            height_px,
            None,
            None,
            ctx.hinst,
            None,
        )
    }) else {
        post_capture_unavailable(ctx);
        return;
    };

    let Ok(mut overlay) = ScreenToolOverlay::new(ctx.gfx, hwnd, mode, capture, initial_cursor_dip)
    else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        post_capture_unavailable(ctx);
        return;
    };

    overlay.render(ctx.gfx, ctx.cfg);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            origin_x,
            origin_y,
            width_px,
            height_px,
            SWP_SHOWWINDOW,
        );
        let _ = AllowSetForegroundWindow(std::process::id());
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
    }
    SCREEN_TOOL_ACTIVE.store(true, Ordering::Release);
    *ctx.screen_tool_hwnd = Some(hwnd);
    *ctx.screen_tool_overlay = Some(overlay);
}

fn handle_start_action(
    act: StartMenuAction,
    catalog: &mut AppCatalog,
    start_pop: &mut LazyPopup<StartMenuView>,
    start_hwnd: HWND,
    sleep_fail_tx: &std::sync::mpsc::Sender<(&'static str, &'static str)>,
) -> Option<QuickToolAction> {
    start_pop.close(start_hwnd, |v| v.visible = false);
    match act {
        StartMenuAction::Launch(target, name) => {
            if target == "action:lock" {
                lock_pc();
            } else if target == "action:restart" {
                restart_pc();
            } else if target == "action:shutdown" {
                shutdown_pc();
            } else if target == "action:update_restart" {
                update_and_restart_pc(sleep_fail_tx);
            } else if target == "action:update_shutdown" {
                update_and_shutdown_pc(sleep_fail_tx);
            } else if target == "action:color_picker" {
                return Some(QuickToolAction::StartColorPicker);
            } else if target == "action:region_snip" {
                return Some(QuickToolAction::StartRegionSnip);
            } else if target == "action:text_extract" {
                return Some(QuickToolAction::StartTextExtract);
            } else if target == "action:toggle_dnd" {
                return Some(QuickToolAction::ToggleDnd);
            } else if target == "action:cycle_awake" {
                return Some(QuickToolAction::CycleAwake);
            } else if target == "action:check_updates" {
                return Some(QuickToolAction::CheckUpdates);
            } else {
                catalog.record_launch(&name);
                launch_catalog_target(&target);
            }
        }
        StartMenuAction::LockPc => lock_pc(),
        StartMenuAction::SleepPc => request_sleep_pc(sleep_fail_tx),
        StartMenuAction::RestartPc => restart_pc(),
        StartMenuAction::ShutDownPc => shutdown_pc(),
        StartMenuAction::UpdateAndRestartPc => update_and_restart_pc(sleep_fail_tx),
        StartMenuAction::UpdateAndShutDownPc => update_and_shutdown_pc(sleep_fail_tx),
    }
    None
}

fn show_warning_alert(title: &'static str, body: &'static str) {
    let show = move || {
        let title_w = wide_null(title);
        let body_w = wide_null(body);
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(body_w.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
            );
        }
    };
    if std::thread::Builder::new()
        .name("warning-alert".into())
        .spawn(show)
        .is_err()
    {
        show();
    }
}

fn open_release_url(url: &str) {
    if !is_safe_release_url(url) {
        return;
    }
    let wide = wide_null(url);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn sync_update_indicators(
    update_status: &UpdateStatus,
    island_view: &mut DynamicIslandView,
    dock_view: &mut DockView,
) -> bool {
    let avail = matches!(update_status, UpdateStatus::Available(_));
    let tag = match update_status {
        UpdateStatus::Available(info) => Some(info.tag.clone()),
        _ => None,
    };
    island_view.set_update_available(avail);
    dock_view.set_update_available(tag)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateTriggerDecision {
    StartInstall,
    StartCheck,
    InFlightNoOp,
}

fn decide_update_trigger(status: &UpdateStatus) -> UpdateTriggerDecision {
    match status {
        UpdateStatus::Available(_) => UpdateTriggerDecision::StartInstall,
        UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Error(_) => {
            UpdateTriggerDecision::StartCheck
        }
        UpdateStatus::Checking | UpdateStatus::Downloading(_) | UpdateStatus::Installing(_) => {
            UpdateTriggerDecision::InFlightNoOp
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn trigger_app_update(
    cfg: &AppConfig,
    update_status: &mut UpdateStatus,
    update_tx: &std::sync::mpsc::Sender<Result<Option<UpdateInfo>, String>>,
    install_tx: &std::sync::mpsc::Sender<Result<StagedUpdate, String>>,
    manual_update_toast: &mut bool,
    island_view: &mut DynamicIslandView,
    dock_view: &mut DockView,
    settings_dirty: &mut bool,
    force_island_render: &mut bool,
    force_dock_render: &mut bool,
    open_settings_if_island_hidden: bool,
) {
    match decide_update_trigger(update_status) {
        UpdateTriggerDecision::StartInstall => {
            if let UpdateStatus::Available(info) = update_status.clone() {
                if spawn_update_install(info, install_tx, update_status)
                    || matches!(update_status, UpdateStatus::Error(_))
                {
                    if sync_update_indicators(update_status, island_view, dock_view) {
                        *force_dock_render = true;
                    }
                    *settings_dirty = true;
                    *force_island_render = true;
                }
            }
        }
        UpdateTriggerDecision::StartCheck => {
            *manual_update_toast = true;
            let started = spawn_update_check(update_tx, update_status);
            if started || matches!(update_status, UpdateStatus::Error(_)) {
                if sync_update_indicators(update_status, island_view, dock_view) {
                    *force_dock_render = true;
                }
                *settings_dirty = true;
                *force_island_render = true;
            }
            if open_settings_if_island_hidden && !island_notifications_visible(cfg, false) {
                push_event(UiEvent::OpenSettingsWindow);
            }
        }
        UpdateTriggerDecision::InFlightNoOp => {
            if open_settings_if_island_hidden && !island_notifications_visible(cfg, false) {
                push_event(UiEvent::OpenSettingsWindow);
            }
        }
    }
}

fn spawn_update_check(
    tx: &std::sync::mpsc::Sender<Result<Option<UpdateInfo>, String>>,
    status: &mut UpdateStatus,
) -> bool {
    if matches!(
        status,
        UpdateStatus::Checking | UpdateStatus::Downloading(_) | UpdateStatus::Installing(_)
    ) {
        return false;
    }
    *status = UpdateStatus::Checking;
    let tx = tx.clone();
    if std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            let _ = tx.send(check_latest_release());
        })
        .is_err()
    {
        *status = UpdateStatus::Error("Failed to start update check".into());
        return false;
    }
    true
}

fn spawn_update_install(
    info: UpdateInfo,
    install_tx: &std::sync::mpsc::Sender<Result<StagedUpdate, String>>,
    update_status: &mut UpdateStatus,
) -> bool {
    if info.download_url.is_none() || info.expected_sha256.is_none() {
        open_release_url(&info.url);
        return false;
    }
    *update_status = UpdateStatus::Downloading(info.tag.clone());
    let tx = install_tx.clone();
    if std::thread::Builder::new()
        .name("update-download".into())
        .spawn(move || {
            let _ = tx.send(download_and_stage_update(&info));
        })
        .is_err()
    {
        *update_status = UpdateStatus::Error("Could not start update download".into());
        return false;
    }
    true
}

fn close_run_popup(
    run_pop: &mut LazyPopup<RunPopupView>,
    run_hwnd: HWND,
    browse_generation: &mut u64,
) {
    RUN_HIGH_SURROGATE.store(0, Ordering::Relaxed);
    *browse_generation = browse_generation.wrapping_add(1);
    unsafe {
        let _ = EnableWindow(run_hwnd, true);
    }
    run_pop.close(run_hwnd, |v| v.visible = false);
}

#[allow(clippy::too_many_arguments)]
fn handle_run_action(
    act: RunPopupAction,
    run_pop: &mut LazyPopup<RunPopupView>,
    run_hwnd: HWND,
    gfx: &GfxContext,
    cfg: &AppConfig,
    browse_tx: &std::sync::mpsc::Sender<(u64, Option<String>)>,
    browse_in_progress: &mut bool,
    browse_generation: &mut u64,
) {
    match act {
        RunPopupAction::Dismiss => {
            close_run_popup(run_pop, run_hwnd, browse_generation);
        }
        RunPopupAction::Browse => {
            if !*browse_in_progress {
                *browse_in_progress = true;
                *browse_generation = browse_generation.wrapping_add(1);
                let gen_id = *browse_generation;
                unsafe {
                    let _ = EnableWindow(run_hwnd, false);
                }
                let owner_raw = run_hwnd.0 as isize;
                let tx = browse_tx.clone();
                if std::thread::Builder::new()
                    .name("run-browse".into())
                    .spawn(move || {
                        let owner = HWND(owner_raw as *mut std::ffi::c_void);
                        let _ = tx.send((gen_id, browse_for_executable(owner)));
                    })
                    .is_err()
                {
                    *browse_in_progress = false;
                    unsafe {
                        let _ = EnableWindow(run_hwnd, true);
                    }
                }
            }
        }
        RunPopupAction::Run { command, as_admin } => match execute_run_command(&command, as_admin) {
            Ok(()) => {
                let cmd_owned = command;
                let _ = std::thread::Builder::new()
                    .name("run-mru-save".into())
                    .spawn(move || {
                        save_run_mru_entry(&cmd_owned);
                    });
                close_run_popup(run_pop, run_hwnd, browse_generation);
            }
            Err(msg) => {
                if let Some(rv) = run_pop.as_mut() {
                    rv.set_error(msg);
                    if rv.visible {
                        rv.render(gfx, cfg);
                    }
                }
            }
        },
    }
}

fn weather_service_wanted(
    dynamic_island_enabled: bool,
    dock_is_top: bool,
    widget_weather: config::WidgetPlacement,
) -> bool {
    (dynamic_island_enabled && !dock_is_top && widget_weather.on_island())
        || widget_weather.on_dock()
}

fn should_start_weather_service(
    dynamic_island_enabled: bool,
    dock_is_top: bool,
    widget_weather: config::WidgetPlacement,
    already_started: bool,
) -> bool {
    weather_service_wanted(dynamic_island_enabled, dock_is_top, widget_weather) && !already_started
}

fn should_poll_island_clock(
    dynamic_island_enabled: bool,
    dock_is_top: bool,
    island_fully_hidden: bool,
    elapsed: Duration,
) -> bool {
    dynamic_island_enabled
        && !dock_is_top
        && !island_fully_hidden
        && elapsed >= Duration::from_secs(1)
}

#[allow(clippy::too_many_arguments)]
fn island_hit_region_bounds(
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    island_scale: f32,
    host_w_px: u32,
    host_h_px: u32,
    drag_hover_active: bool,
) -> (i32, i32, i32, i32, i32) {
    let x1 = (left * island_scale).floor().max(0.0) as i32;
    let y1 = if drag_hover_active {
        0
    } else {
        (top * island_scale).ceil() as i32
    };
    let x2 = (right * island_scale).ceil().min(host_w_px as f32) as i32;
    let y2 = (bottom * island_scale).ceil().min(host_h_px as f32) as i32;
    let h_dip = bottom - top;
    let corner_r = if h_dip <= 60.0 { h_dip * 0.5 } else { 28.0 };
    let diam = (2.0 * corner_r * island_scale).round() as i32;
    (x1, y1, x2, y2, diam)
}

fn handle_spotlight_action(
    act: SpotlightAction,
    catalog: &mut AppCatalog,
    spot_pop: &mut LazyPopup<SpotlightView>,
    spot_hwnd: HWND,
    island_view: &mut DynamicIslandView,
    sleep_fail_tx: &std::sync::mpsc::Sender<(&'static str, &'static str)>,
) -> Option<QuickToolAction> {
    spot_pop.close(spot_hwnd, |v| v.visible = false);
    match act {
        SpotlightAction::Launch(target, name) => {
            if target == "action:lock" {
                lock_pc();
            } else if target == "action:restart" {
                restart_pc();
            } else if target == "action:shutdown" {
                shutdown_pc();
            } else if target == "action:update_restart" {
                update_and_restart_pc(sleep_fail_tx);
            } else if target == "action:update_shutdown" {
                update_and_shutdown_pc(sleep_fail_tx);
            } else if target == "action:color_picker" {
                return Some(QuickToolAction::StartColorPicker);
            } else if target == "action:region_snip" {
                return Some(QuickToolAction::StartRegionSnip);
            } else if target == "action:text_extract" {
                return Some(QuickToolAction::StartTextExtract);
            } else if target == "action:toggle_dnd" {
                return Some(QuickToolAction::ToggleDnd);
            } else if target == "action:cycle_awake" {
                return Some(QuickToolAction::CycleAwake);
            } else if target == "action:check_updates" {
                return Some(QuickToolAction::CheckUpdates);
            } else {
                catalog.record_launch(&name);
                launch_catalog_target(&target);
            }
        }
        SpotlightAction::CopyMath(ans) => {
            copy_text_to_clipboard(&ans);
            island_view.post_toast("Copied Result".into(), ans, 2200);
        }
        SpotlightAction::CopyConversion(val) => {
            copy_text_to_clipboard(&val);
            island_view.post_toast("Copied Conversion".into(), val, 2200);
        }
        SpotlightAction::RunCommand(kind) => match kind {
            SpotlightCommandKind::Sleep => request_sleep_pc(sleep_fail_tx),
            SpotlightCommandKind::Lock => lock_pc(),
            SpotlightCommandKind::Restart => restart_pc(),
            SpotlightCommandKind::Shutdown => shutdown_pc(),
            SpotlightCommandKind::EmptyRecycleBin => {
                empty_recycle_bin_async();
                island_view.post_toast("Recycle Bin".into(), "Emptying Recycle Bin".into(), 2000);
            }
            SpotlightCommandKind::OpenSettings => push_event(UiEvent::OpenSettingsWindow),
            SpotlightCommandKind::OpenControlCenter => push_event(UiEvent::HotkeyControlCenter),
            SpotlightCommandKind::OpenSystemMonitor => push_event(UiEvent::HotkeySystemMonitor),
            SpotlightCommandKind::ToggleKeepAwake => return Some(QuickToolAction::CycleAwake),
            SpotlightCommandKind::ToggleDnd => return Some(QuickToolAction::ToggleDnd),
            SpotlightCommandKind::StartColorPicker => return Some(QuickToolAction::StartColorPicker),
            SpotlightCommandKind::StartRegionSnip => return Some(QuickToolAction::StartRegionSnip),
            SpotlightCommandKind::StartTextExtract => return Some(QuickToolAction::StartTextExtract),
        },
        SpotlightAction::KillApp {
            pid,
            creation_time,
            name,
            exe_stem,
        } => {
            if kill_process_by_pid(pid, creation_time, &exe_stem, &name) {
                island_view.post_toast("Closed App".into(), name, 1800);
            } else {
                island_view.post_toast("Could Not Close".into(), name, 2000);
            }
        }
        SpotlightAction::WebSearch(q) => {
            if let Some(url) = build_default_browser_search_url(&q) {
                open_http_url_in_default_browser(&url);
            }
        }
        SpotlightAction::OpenFile(path) => {
            open_path_shell(std::path::Path::new(&path));
        }
    }
    None
}

fn synced_external_brightness_targets(
    monitors: &[crate::sys::monitors::MonitorSnapshot],
) -> Vec<&str> {
    monitors
        .iter()
        .filter(|m| !m.is_internal && m.ddc_supported && m.brightness.is_some())
        .map(|m| m.id.as_str())
        .collect()
}

fn primary_or_first_external_ddc_target(
    monitors: &[crate::sys::monitors::MonitorSnapshot],
) -> Option<&str> {
    monitors
        .iter()
        .find(|m| !m.is_internal && m.ddc_supported && m.brightness.is_some() && m.is_primary)
        .or_else(|| {
            monitors
                .iter()
                .find(|m| !m.is_internal && m.ddc_supported && m.brightness.is_some())
        })
        .map(|m| m.id.as_str())
}

fn handle_audio_actions(
    actions: &[AudioAction],
    cfg: &mut AppConfig,
    brightness: &BrightnessController,
    monitors_ctrl: &crate::sys::monitors::MultiMonitorController,
    audio_dirty: &mut bool,
) {
    let internal_supported = brightness.supported();
    for action in actions {
        match action {
            AudioAction::SetBrightness(pct) => {
                let pct = *pct;
                if cfg.sync_display_brightness {
                    if internal_supported {
                        monitors_ctrl.sync_internal_brightness(Some(pct));
                    } else {
                        monitors_ctrl.sync_internal_brightness(None);
                    }
                    let snap = monitors_ctrl.snapshot();
                    for id in synced_external_brightness_targets(&snap.monitors) {
                        monitors_ctrl.set_brightness(id, pct);
                    }
                } else if internal_supported {
                    monitors_ctrl.sync_internal_brightness(Some(pct));
                } else {
                    monitors_ctrl.sync_internal_brightness(None);
                    let snap = monitors_ctrl.snapshot();
                    if let Some(target_id) = primary_or_first_external_ddc_target(&snap.monitors) {
                        monitors_ctrl.set_brightness(target_id, pct);
                    }
                }
            }
            AudioAction::SetMonitorBrightness {
                monitor_id,
                is_internal,
                pct,
            } => {
                let pct = *pct;
                if cfg.sync_display_brightness {
                    if internal_supported {
                        brightness.set_percent(pct);
                        monitors_ctrl.sync_internal_brightness(Some(pct));
                    } else {
                        monitors_ctrl.sync_internal_brightness(None);
                    }
                    let snap = monitors_ctrl.snapshot();
                    for id in synced_external_brightness_targets(&snap.monitors) {
                        monitors_ctrl.set_brightness(id, pct);
                    }
                } else if *is_internal {
                    if internal_supported {
                        brightness.set_percent(pct);
                        monitors_ctrl.sync_internal_brightness(Some(pct));
                    } else {
                        monitors_ctrl.sync_internal_brightness(None);
                    }
                } else {
                    monitors_ctrl.set_brightness(monitor_id, pct);
                }
            }
            AudioAction::SetMonitorContrast { monitor_id, pct } => {
                monitors_ctrl.set_contrast(monitor_id, *pct);
            }
            AudioAction::SetMonitorSpeakerVolume { monitor_id, pct } => {
                monitors_ctrl.set_speaker_volume(monitor_id, *pct);
            }
            AudioAction::ToggleSyncDisplayBrightness => {
                cfg.sync_display_brightness = !cfg.sync_display_brightness;
                cfg.save();
                *audio_dirty = true;
            }
            AudioAction::SetDisplayTopology(topo) => {
                monitors_ctrl.set_topology(*topo);
            }
            AudioAction::RefreshDisplays => {
                monitors_ctrl.refresh();
                *audio_dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_deactivation_keeps_reactivated_popup_open() {
        assert!(!should_close_clock_on_deactivate(
            Duration::from_millis(260),
            true,
        ));
    }

    #[test]
    fn clock_deactivation_closes_inactive_popup_after_opening_grace_period() {
        assert!(!should_close_clock_on_deactivate(
            Duration::from_millis(259),
            false,
        ));
        assert!(should_close_clock_on_deactivate(
            Duration::from_millis(260),
            false,
        ));
    }

    #[test]
    fn clip_deactivation_defers_within_grace_and_closes_once_inactive_after_grace() {
        assert_eq!(
            classify_clip_deactivate(Duration::from_millis(120), false),
            ClipDeactivateAction::DeferPending
        );
        assert_eq!(
            classify_clip_deactivate(Duration::from_millis(259), true),
            ClipDeactivateAction::DeferPending
        );
        assert_eq!(
            classify_clip_deactivate(Duration::from_millis(260), true),
            ClipDeactivateAction::KeepOpen
        );
        assert_eq!(
            classify_clip_deactivate(Duration::from_millis(260), false),
            ClipDeactivateAction::CloseNow
        );
        assert!(!should_close_pending_clip_deactivate(
            Duration::from_millis(259),
            false,
        ));
        assert!(!should_close_pending_clip_deactivate(
            Duration::from_millis(260),
            true,
        ));
        assert!(should_close_pending_clip_deactivate(
            Duration::from_millis(260),
            false,
        ));
    }

    #[test]
    fn clipboard_paste_target_rejects_null_and_own_handles() {
        let own = HWND(std::ptr::dangling_mut());
        assert_eq!(capture_clipboard_paste_target(HWND::default(), &[]), None);
        assert_eq!(capture_clipboard_paste_target(own, &[own]), None);
    }

    fn scanned_app(name: &str) -> ScannedApp {
        ScannedApp {
            id: format!("scan:name:{}", name.to_lowercase()),
            name: name.into(),
            category: crate::shell::scanner::ScanCategory::Dev,
            target: String::new(),
            exe_path: String::new(),
            icon: None,
            already_pinned: false,
        }
    }

    #[test]
    fn auto_scan_applies_and_undoes_pins_without_losing_the_previous_backup() {
        let original = scanned_app("Original");
        let mut pinned = replace_pinned_with_scanned(std::slice::from_ref(&original));
        let mut results = [original, scanned_app("New")];
        let mut backup = None;
        let mut status = None;
        let save = |_: &[DockAppItem]| Ok(());

        assert!(apply_scan_selection(
            &results, false, &mut pinned, &mut backup, &mut status, save,
        ));
        assert_eq!(status.as_deref(), Some("Added 1 app"));
        assert_eq!(pinned.len(), 2);
        assert_eq!(pinned[0].name, "Original");
        assert_eq!(pinned[1].name, "New");
        refresh_scan_pinned_flags(&mut results, &pinned);
        assert!(results.iter().all(|app| app.already_pinned));

        assert!(!apply_scan_selection(
            &results, false, &mut pinned, &mut backup, &mut status, |_| panic!("no-op Merge saved"),
        ));
        assert_eq!(status.as_deref(), Some("All selected apps already pinned"));
        assert!(!apply_scan_selection(
            &results, true, &mut pinned, &mut backup, &mut status, |_| panic!("no-op Replace saved"),
        ));
        assert_eq!(status.as_deref(), Some("Dock already matches selection"));
        assert!(!apply_scan_selection(
            &[], true, &mut pinned, &mut backup, &mut status, |_| panic!("empty Replace saved"),
        ));
        assert_eq!(pinned.len(), 2);
        assert!(undo_scan_selection(&mut pinned, &mut backup, &mut status, save));
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].name, "Original");
        refresh_scan_pinned_flags(&mut results, &pinned);
        assert!(results[0].already_pinned);
        assert!(!results[1].already_pinned);

        assert!(apply_scan_selection(
            &results[1..], true, &mut pinned, &mut backup, &mut status, save,
        ));
        assert_eq!(status.as_deref(), Some("Replaced dock (1 apps)"));
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].name, "New");
        assert!(undo_scan_selection(&mut pinned, &mut backup, &mut status, save));
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].name, "Original");
        assert!(!undo_scan_selection(&mut pinned, &mut backup, &mut status, save));
    }

    #[test]
    fn failed_scan_saves_preserve_current_pins_and_undo_snapshot() {
        let mut pinned = replace_pinned_with_scanned(&[scanned_app("Current")]);
        let mut backup = Some(replace_pinned_with_scanned(&[scanned_app("Previous")]));
        let selected = [scanned_app("New")];
        let mut status = None;
        let fail = |_: &[DockAppItem]| Err(std::io::ErrorKind::PermissionDenied.into());

        for replace in [false, true] {
            assert!(!apply_scan_selection(
                &selected, replace, &mut pinned, &mut backup, &mut status, fail,
            ));
            assert_eq!(status.take().as_deref(), Some("Could not save pinned apps"));
            assert_eq!(pinned.len(), 1);
            assert_eq!(pinned[0].name, "Current");
            assert_eq!(backup.as_ref().unwrap()[0].name, "Previous");
        }
        assert!(!undo_scan_selection(&mut pinned, &mut backup, &mut status, fail));
        assert_eq!(status.as_deref(), Some("Could not save pinned apps"));
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].name, "Current");
        assert_eq!(backup.as_ref().unwrap()[0].name, "Previous");
    }

    #[test]
    fn manual_pin_reorder_invalidates_scan_undo_only_when_order_changes() {
        let mut pinned = replace_pinned_with_scanned(&[scanned_app("First"), scanned_app("Second")]);
        let mut backup = Some(pinned.clone());
        let first_id = pinned[0].id.clone();

        let reordered = reorder_pinned_in_memory(&mut pinned, &first_id, 0);
        assert!(!invalidate_scan_undo_after_manual_edit(reordered, &mut backup));
        assert!(backup.is_some());

        let reordered = reorder_pinned_in_memory(&mut pinned, &first_id, 1);
        assert!(invalidate_scan_undo_after_manual_edit(reordered, &mut backup));
        assert_eq!(pinned[1].id, first_id);
        assert!(backup.is_none());
    }

    #[test]
    fn fullscreen_gates_notifications_only_when_the_island_hides() {
        let mut cfg = AppConfig {
            dynamic_island_enabled: true,
            island_notifications_enabled: true,
            dynamic_island_hide_in_fullscreen: true,
            ..AppConfig::default()
        };

        assert!(island_notifications_visible(&cfg, false));
        assert!(!island_notifications_visible(&cfg, true));

        cfg.dynamic_island_hide_in_fullscreen = false;
        assert!(island_notifications_visible(&cfg, true));
    }

    #[test]
    fn native_banners_stay_visible_in_fullscreen_and_suppressed_with_an_expanded_island() {
        for hide_in_fullscreen in [false, true] {
            let cfg = AppConfig {
                dynamic_island_enabled: true,
                dynamic_island_hide_in_fullscreen: hide_in_fullscreen,
                island_notifications_enabled: true,
                island_suppress_native_toasts: true,
                ..AppConfig::default()
            };

            assert!(should_suppress_native_toasts(&cfg, false, false, 0));
            assert!(!should_suppress_native_toasts(&cfg, true, false, 0));
            assert!(should_suppress_native_toasts(&cfg, false, true, 0));
            assert!(!should_suppress_native_toasts(&cfg, true, true, 0));
        }
    }

    #[test]
    fn native_banners_stay_visible_when_the_notification_queue_is_full() {
        let cfg = AppConfig {
            dynamic_island_enabled: true,
            island_notifications_enabled: true,
            island_suppress_native_toasts: true,
            ..AppConfig::default()
        };

        assert!(should_suppress_native_toasts(
            &cfg,
            false,
            false,
            MAX_PENDING_NOTIFICATIONS - 1,
        ));
        assert!(!should_suppress_native_toasts(
            &cfg,
            false,
            false,
            MAX_PENDING_NOTIFICATIONS,
        ));
    }

    #[test]
    fn interrupted_notification_returns_to_the_front_of_a_full_queue() {
        let notification = |id| SystemNotification {
            id,
            event_id: 0,
            app_name: String::new(),
            title: String::new(),
            body: String::new(),
            avatar_bgra: None,
            received_unix: now_unix_secs(),
        };
        let mut pending_notifs = (1..=MAX_PENDING_NOTIFICATIONS as i64)
            .map(notification)
            .collect::<VecDeque<_>>();
        let mut active_notif = Some(notification(0));
        let mut resume_pending_notif = false;

        requeue_interrupted_notification(
            true,
            &mut active_notif,
            &mut pending_notifs,
            &mut resume_pending_notif,
        );

        assert!(active_notif.is_none());
        assert!(resume_pending_notif);
        let ids: Vec<_> = pending_notifs.iter().map(|notif| notif.id).collect();
        let expected: Vec<_> = std::iter::once(0)
            .chain(2..=MAX_PENDING_NOTIFICATIONS as i64)
            .collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn enqueue_pending_notification_caps_queue_and_preserves_resumed_front() {
        let notification = |id| SystemNotification {
            id,
            event_id: 0,
            app_name: String::new(),
            title: String::new(),
            body: String::new(),
            avatar_bgra: None,
            received_unix: now_unix_secs(),
        };

        // Without resume_pending_notif: oldest front item is evicted
        let mut q1 = (0..MAX_PENDING_NOTIFICATIONS as i64)
            .map(notification)
            .collect::<VecDeque<_>>();
        enqueue_pending_notification(&mut q1, false, notification(99));
        let ids1: Vec<_> = q1.iter().map(|n| n.id).collect();
        let expected1: Vec<_> = (1..MAX_PENDING_NOTIFICATIONS as i64)
            .chain(std::iter::once(99))
            .collect();
        assert_eq!(ids1.len(), MAX_PENDING_NOTIFICATIONS);
        assert_eq!(ids1, expected1);

        // With resume_pending_notif: index 0 is preserved and index 1 is evicted
        let mut q2 = (0..MAX_PENDING_NOTIFICATIONS as i64)
            .map(notification)
            .collect::<VecDeque<_>>();
        enqueue_pending_notification(&mut q2, true, notification(99));
        let ids2: Vec<_> = q2.iter().map(|n| n.id).collect();
        let expected2: Vec<_> = std::iter::once(0)
            .chain(2..MAX_PENDING_NOTIFICATIONS as i64)
            .chain(std::iter::once(99))
            .collect();
        assert_eq!(ids2.len(), MAX_PENDING_NOTIFICATIONS);
        assert_eq!(ids2, expected2);
    }

    #[test]
    fn island_notifications_require_both_settings_enabled() {
        for (island_enabled, notifications_enabled) in [(false, true), (true, false)] {
            let cfg = AppConfig {
                dynamic_island_enabled: island_enabled,
                island_notifications_enabled: notifications_enabled,
                ..AppConfig::default()
            };

            assert!(!island_notifications_visible(&cfg, false));
        }
    }

    #[test]
    fn startup_command_matches_only_the_current_executable() {
        let exe = Path::new(r"C:\Apps\Chalz Dock\ChalzDock.exe");
        assert!(startup_command_matches_exe(
            r#"  "c:\apps\chalz dock\CHALZDOCK.EXE"  "#,
            exe
        ));
        assert!(startup_command_matches_exe(
            r"C:\Apps\Chalz Dock\ChalzDock.exe",
            exe
        ));
        assert!(!startup_command_matches_exe(
            r#" "C:\Old\ChalzDock.exe" "#,
            exe
        ));
        assert!(!startup_command_matches_exe("", exe));
        assert!(!startup_command_matches_exe(
            r#""C:\Apps\Chalz Dock\ChalzDock.exe" --settings"#,
            exe
        ));
    }

    #[test]
    fn settings_dpi_change_queues_the_fitted_rect() {
        let suggested = RECT {
            left: -100,
            top: 20,
            right: 500,
            bottom: 480,
        };
        let hwnd = HWND::default();
        let work = settings_work_area(hwnd, Some(&suggested));
        let (scale, fitted) = fit_settings_rect(1.5, suggested, work);
        unsafe {
            settings_wnd_proc(
                hwnd,
                WM_DPICHANGED,
                WPARAM((144 << 16) | 144),
                LPARAM((&suggested as *const RECT) as isize),
            );
        }
        let events = EVENTS.with(|q| std::mem::take(&mut *q.borrow_mut()));
        assert!(matches!(
            events.as_slice(),
            [UiEvent::SettingsDpiChanged(1.5, rect)] if *rect == fitted
        ));
        HIT_STATE.with(|h| assert_eq!(h.borrow().settings_scale, scale));
    }

    #[test]
    fn hidden_overlay_parking_pos_stays_strictly_outside_large_negative_virtual_desktop() {
        let (px, py) = hidden_overlay_parking_pos(-32000, -16000, 3840, 2160);
        assert!(px + 3840 < -32000);
        assert!(py + 2160 < -16000);
        let (px2, py2) = hidden_overlay_parking_pos(0, 0, 660, 476);
        assert!(px2 + 660 < 0);
        assert!(py2 + 476 < 0);
    }

    #[test]
    fn settings_refits_to_a_smaller_work_area_at_the_same_dpi() {
        let destination = RECT {
            left: -640,
            top: 0,
            right: 0,
            bottom: 400,
        };
        let dragged = RECT {
            left: -100,
            top: 150,
            right: 770,
            bottom: 780,
        };
        let (scale, fitted) = fit_settings_rect(1.5, dragged, destination);
        assert!(scale < 1.5);
        assert_eq!(fitted.right, destination.right);
        assert_eq!(fitted.bottom, destination.bottom);
        assert!(fitted.left >= destination.left);
        assert!(fitted.top >= destination.top);
    }

    #[test]
    fn settings_mouse_down_uses_fitted_settings_scale() {
        HIT_STATE.with(|h| h.borrow_mut().settings_scale = 0.75);
        let pixels = LPARAM((15 << 16) | 90);
        unsafe {
            settings_wnd_proc(HWND::default(), WM_LBUTTONDOWN, WPARAM(0), pixels);
        }
        let events = EVENTS.with(|q| std::mem::take(&mut *q.borrow_mut()));
        assert!(matches!(
            events.as_slice(),
            [UiEvent::SettingsMouseDown(120.0, 20.0)]
        ));
    }

    #[test]
    fn island_click_uses_live_island_scale() {
        HIT_STATE.with(|h| h.borrow_mut().island_scale = 1.25);
        let pixels = LPARAM((100 << 16) | 150);
        unsafe {
            island_wnd_proc(HWND::default(), WM_LBUTTONUP, WPARAM(0), pixels);
        }
        let events = EVENTS.with(|q| std::mem::take(&mut *q.borrow_mut()));
        assert!(matches!(
            events.as_slice(),
            [UiEvent::IslandClick(120.0, 80.0)]
        ));
    }

    #[test]
    fn safe_clamp_handles_normal_and_inverted_bounds() {
        assert_eq!(safe_clamp(50, 10, 100), 50);
        assert_eq!(safe_clamp(2, 10, 100), 10);
        assert_eq!(safe_clamp(200, 10, 100), 100);
        // Inverted bounds (e.g. popup taller/wider than narrow high-DPI monitor) must not panic
        assert_eq!(safe_clamp(50, 100, 20), 100);
        assert_eq!(safe_clamp(-50, 8, -40), 8);
    }

    #[test]
    fn decode_utf16_char_handles_bmp_surrogate_pairs_and_stray_units() {
        let mut pending = 0u16;
        // BMP ASCII & CJK
        assert_eq!(decode_utf16_char(&mut pending, b'A' as u16), Some('A'));
        assert_eq!(pending, 0);
        assert_eq!(decode_utf16_char(&mut pending, 0x4E2D), Some('中'));

        // Valid surrogate pair for U+1F600 (😀): 0xD83D + 0xDE00
        assert_eq!(decode_utf16_char(&mut pending, 0xD83D), None);
        assert_eq!(pending, 0xD83D);
        assert_eq!(decode_utf16_char(&mut pending, 0xDE00), Some('😀'));
        assert_eq!(pending, 0);

        // Stray low surrogate is safely dropped
        assert_eq!(decode_utf16_char(&mut pending, 0xDE00), None);
        assert_eq!(pending, 0);

        // High surrogate followed by BMP resets pending and emits BMP char
        assert_eq!(decode_utf16_char(&mut pending, 0xD83D), None);
        assert_eq!(decode_utf16_char(&mut pending, b'x' as u16), Some('x'));
        assert_eq!(pending, 0);
    }

    #[test]
    fn expose_reopen_suppression_blocks_same_app_within_window_only() {
        let t0 = Instant::now();
        assert!(should_suppress_expose_reopen(
            "app.chrome",
            Some("app.chrome"),
            Some(t0),
            t0 + Duration::from_millis(120),
        ));
        assert!(should_suppress_expose_reopen(
            "app.chrome",
            Some("app.chrome"),
            Some(t0),
            t0 + Duration::from_millis(EXPOSE_REOPEN_SUPPRESS_MS),
        ));
        assert!(!should_suppress_expose_reopen(
            "app.chrome",
            Some("app.chrome"),
            Some(t0),
            t0 + Duration::from_millis(EXPOSE_REOPEN_SUPPRESS_MS + 1),
        ));
        assert!(!should_suppress_expose_reopen(
            "app.code",
            Some("app.chrome"),
            Some(t0),
            t0 + Duration::from_millis(50),
        ));
        assert!(!should_suppress_expose_reopen(
            "app.chrome",
            None,
            None,
            t0,
        ));
    }

    #[test]
    fn fitted_popup_scale_fits_high_dpi_narrow_and_short_viewports() {
        // 1024px wide @ 200% DPI: CLOCK_W (556 * 2.0 = 1112) must shrink to fit avail_w = 1008
        let c_scale = fitted_popup_scale(CLOCK_W, CLOCK_H, 2.0, 1024 - 16, 768 - 16);
        assert!(c_scale < 2.0);
        assert!((CLOCK_W as f32 * c_scale).round() as i32 <= 1024 - 16);
        assert!((CLOCK_H as f32 * c_scale).round() as i32 <= 768 - 16);

        // 800px tall @ 150% DPI: STATS_H (508 * 1.5 = 762) vs avail_h = 784 fits at 1.5;
        // at 720px tall @ 150% DPI (avail_h = 704), STATS_H must shrink to fit
        let s_fit = fitted_popup_scale(STATS_W, STATS_H, 1.5, 1366 - 16, 800 - 16);
        assert!((s_fit - 1.5).abs() < 1e-4);
        let s_shrink = fitted_popup_scale(STATS_W, STATS_H, 1.5, 1366 - 16, 720 - 16);
        assert!(s_shrink < 1.5);
        assert!((STATS_H as f32 * s_shrink).round() as i32 <= 720 - 16);

        // Extreme tiny viewport clamps cleanly at 0.5 floor
        assert_eq!(fitted_popup_scale(CLOCK_W, CLOCK_H, 2.0, 100, 100), 0.5);
    }

    #[test]
    fn dock_host_rect_places_window_on_all_four_edges() {
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(
            dock_host_rect(bounds, DockPosition::Bottom, 1.0),
            (0, 1080 - DOCK_HOST_H as i32, 1920, DOCK_HOST_H)
        );
        assert_eq!(
            dock_host_rect(bounds, DockPosition::Top, 1.0),
            (0, 0, 1920, DOCK_HOST_H)
        );
        assert_eq!(
            dock_host_rect(bounds, DockPosition::Left, 1.0),
            (0, 0, DOCK_HOST_SIDE_W, 1080)
        );
        assert_eq!(
            dock_host_rect(bounds, DockPosition::Right, 1.0),
            (1920 - DOCK_HOST_SIDE_W as i32, 0, DOCK_HOST_SIDE_W, 1080)
        );
    }

    #[test]
    fn dock_nchittest_hits_tight_bounds_and_reveal_strip_on_all_four_edges() {
        // Left dock: transparent area past dock_hit_rect.2 + 18 must pass clicks through
        let left_vis = HitState {
            dock_pos: DockPosition::Left,
            dock_hit_rect: (8.0, 200.0, 56.0, 880.0),
            dock_hidden: false,
            dock_host_w: DOCK_HOST_SIDE_W as f32,
            dock_host_h: 1080.0,
            ..HitState::default()
        };
        assert!(dock_nchittest_hit(30.0, 500.0, &left_vis));
        assert!(!dock_nchittest_hit(140.0, 500.0, &left_vis));
        assert!(!dock_nchittest_hit(30.0, 50.0, &left_vis));

        // Left dock hidden: only narrow 6px left edge strip hits
        let left_hid = HitState {
            dock_hidden: true,
            ..left_vis
        };
        assert!(dock_nchittest_hit(2.0, 500.0, &left_hid));
        assert!(!dock_nchittest_hit(10.0, 500.0, &left_hid));

        // Right dock visible & hidden
        let right_vis = HitState {
            dock_pos: DockPosition::Right,
            dock_hit_rect: (184.0, 200.0, 232.0, 880.0),
            dock_hidden: false,
            dock_host_w: DOCK_HOST_SIDE_W as f32,
            dock_host_h: 1080.0,
            ..HitState::default()
        };
        assert!(dock_nchittest_hit(210.0, 500.0, &right_vis));
        assert!(!dock_nchittest_hit(100.0, 500.0, &right_vis));
        let right_hid = HitState {
            dock_hidden: true,
            ..right_vis
        };
        assert!(dock_nchittest_hit(238.0, 500.0, &right_hid));
        assert!(!dock_nchittest_hit(220.0, 500.0, &right_hid));

        // Top dock visible & hidden
        let top_vis = HitState {
            dock_pos: DockPosition::Top,
            dock_hit_rect: (500.0, 8.0, 1400.0, 56.0),
            dock_hidden: false,
            dock_host_w: 1920.0,
            dock_host_h: DOCK_HOST_H as f32,
            ..HitState::default()
        };
        assert!(dock_nchittest_hit(900.0, 30.0, &top_vis));
        assert!(!dock_nchittest_hit(900.0, 100.0, &top_vis));
        let top_hid = HitState {
            dock_hidden: true,
            ..top_vis
        };
        assert!(dock_nchittest_hit(900.0, 3.0, &top_hid));
        assert!(!dock_nchittest_hit(900.0, 12.0, &top_hid));
    }

    #[test]
    fn cursor_at_dock_edge_detects_active_edge_only() {
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(cursor_at_dock_edge(POINT { x: 960, y: 1079 }, bounds, DockPosition::Bottom));
        assert!(!cursor_at_dock_edge(POINT { x: 960, y: 0 }, bounds, DockPosition::Bottom));
        assert!(cursor_at_dock_edge(POINT { x: 960, y: 1 }, bounds, DockPosition::Top));
        assert!(cursor_at_dock_edge(POINT { x: 1, y: 540 }, bounds, DockPosition::Left));
        assert!(!cursor_at_dock_edge(POINT { x: 1919, y: 540 }, bounds, DockPosition::Left));
        assert!(cursor_at_dock_edge(POINT { x: 1919, y: 540 }, bounds, DockPosition::Right));
    }

    #[test]
    fn cursor_at_island_top_edge_is_dpi_aware_and_ignores_upper_monitor() {
        let bounds_4k = RECT {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2160,
        };
        // At 200% DPI (scale = 2.0), top_edge_px = 8px, island_w_px = 1280, edge_inset_px = 80
        let island_x = 1280;
        let island_w_px = 1280;
        assert!(cursor_at_island_top_edge(
            POINT { x: 1920, y: 8 },
            bounds_4k,
            DockPosition::Bottom,
            island_x,
            island_w_px,
            2.0,
        ));
        assert!(!cursor_at_island_top_edge(
            POINT { x: 1920, y: 9 },
            bounds_4k,
            DockPosition::Bottom,
            island_x,
            island_w_px,
            2.0,
        ));
        // Cursor on upper stacked monitor (y < bounds.top) must not trigger
        assert!(!cursor_at_island_top_edge(
            POINT { x: 1920, y: -1 },
            bounds_4k,
            DockPosition::Bottom,
            island_x,
            island_w_px,
            2.0,
        ));
        // Top dock disables island top-edge trigger
        assert!(!cursor_at_island_top_edge(
            POINT { x: 1920, y: 2 },
            bounds_4k,
            DockPosition::Top,
            island_x,
            island_w_px,
            2.0,
        ));
        // Raw Win32 DPI (96..384) converted via dpi_to_scale keeps 100% scaling strictly 4px
        let scale_100 = dpi_to_scale(96.0);
        assert_eq!(scale_100, 1.0);
        assert!(cursor_at_island_top_edge(
            POINT { x: 960, y: 4 },
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            DockPosition::Bottom,
            640,
            640,
            scale_100,
        ));
        assert!(!cursor_at_island_top_edge(
            POINT { x: 960, y: 5 },
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            DockPosition::Bottom,
            640,
            640,
            scale_100,
        ));
        assert_eq!(dpi_to_scale(192.0), 2.0);
    }

    #[test]
    fn apply_island_hover_hide_delay_guards_disabled_and_always_visible_modes() {
        let mut cfg = AppConfig {
            dynamic_island_enabled: false,
            island_visibility_mode: config::IslandVisibilityMode::AutoHide,
            island_hover_hide_delay_ms: 450,
            ..AppConfig::default()
        };
        assert!(!apply_island_hover_hide_delay(&mut cfg, 900));
        assert_eq!(cfg.island_hover_hide_delay_ms, 450);

        cfg.dynamic_island_enabled = true;
        cfg.island_visibility_mode = config::IslandVisibilityMode::AlwaysVisible;
        assert!(!apply_island_hover_hide_delay(&mut cfg, 900));
        assert_eq!(cfg.island_hover_hide_delay_ms, 450);

        cfg.island_visibility_mode = config::IslandVisibilityMode::AutoHide;
        assert!(apply_island_hover_hide_delay(&mut cfg, 2500));
        assert_eq!(cfg.island_hover_hide_delay_ms, 1500);
    }

    #[test]
    fn top_dock_hides_dynamic_island_and_gates_notifications_and_toast_suppression() {
        let mut cfg = AppConfig {
            dynamic_island_enabled: true,
            island_notifications_enabled: true,
            island_suppress_native_toasts: true,
            dock_position: DockPosition::Top,
            ..AppConfig::default()
        };

        assert!(!dynamic_island_effectively_visible(&cfg, false));
        assert!(!island_notifications_visible(&cfg, false));
        assert!(!should_suppress_native_toasts(&cfg, false, false, 0));

        for pos in [DockPosition::Bottom, DockPosition::Left, DockPosition::Right] {
            cfg.dock_position = pos;
            assert!(dynamic_island_effectively_visible(&cfg, false));
            assert!(island_notifications_visible(&cfg, false));
            assert!(should_suppress_native_toasts(&cfg, false, false, 0));
        }
    }

    #[test]
    fn anchor_popup_to_dock_opens_inward_without_clipping_on_all_four_edges() {
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let work = bounds;
        let pw = 360;
        let ph = 420;

        // Bottom: opens above dock, clamped inside work
        let (bx, by) = anchor_popup_to_dock(
            work,
            bounds,
            DockPosition::Bottom,
            48.0,
            8.0,
            12.0,
            (960, 1048),
            pw,
            ph,
            1.0,
        );
        assert_eq!(bx, 960 - pw / 2);
        assert_eq!(by, 1080 - 68 - ph);
        assert!(by >= work.top + 8 && by + ph <= work.bottom - 8);

        // Top: opens below dock
        let (tx, ty) = anchor_popup_to_dock(
            work,
            bounds,
            DockPosition::Top,
            48.0,
            8.0,
            12.0,
            (960, 32),
            pw,
            ph,
            1.0,
        );
        assert_eq!(tx, 960 - pw / 2);
        assert_eq!(ty, 68);
        assert!(ty >= work.top + 8 && ty + ph <= work.bottom - 8);

        // Left: opens to the right of left dock, even near top corner clamps within work
        let (lx, ly) = anchor_popup_to_dock(
            work,
            bounds,
            DockPosition::Left,
            48.0,
            8.0,
            12.0,
            (32, 40),
            pw,
            ph,
            1.0,
        );
        assert_eq!(lx, 68);
        assert_eq!(ly, 8);
        assert!(lx + pw <= work.right - 8 && ly + ph <= work.bottom - 8);

        // Right: opens to the left of right dock, near bottom clamps cleanly
        let (rx, ry) = anchor_popup_to_dock(
            work,
            bounds,
            DockPosition::Right,
            48.0,
            8.0,
            12.0,
            (1888, 1060),
            pw,
            ph,
            1.0,
        );
        assert_eq!(rx, 1920 - 68 - pw);
        assert_eq!(ry, 1080 - ph - 8);
        assert!(rx >= work.left + 8 && ry >= work.top + 8);
    }

    #[test]
    fn weather_location_config_conversion_round_trips() {
        let loc = WeatherLocation {
            city: "Osaka".into(),
            region: "Osaka".into(),
            country: "Japan".into(),
            lat: 34.6937,
            lon: 135.5023,
        };
        let saved = weather_to_saved_loc(&loc);
        let restored = saved_to_weather_loc(Some(&saved)).unwrap();
        assert_eq!(restored, loc);
        assert!(saved_to_weather_loc(None).is_none());
    }

    #[test]
    fn make_unique_stack_config_dedupes_paths_and_suffixes_ids() {
        let mut stacks = Vec::new();
        let first = make_unique_stack_config(&stacks, Path::new(r"C:\Users\Demo\Downloads"))
            .expect("first stack should succeed");
        assert_eq!(first.id, "stack:downloads");
        assert_eq!(first.name, "Downloads");
        stacks.push(first);

        // Case-insensitive and trailing-slash duplicate is rejected
        assert!(make_unique_stack_config(&stacks, Path::new(r"c:\users\demo\downloads\")).is_none());

        // Different path with same folder name gets a unique suffixed id
        let second = make_unique_stack_config(&stacks, Path::new(r"D:\Archive\Downloads"))
            .expect("different path with same leaf name should succeed");
        assert_eq!(second.id, "stack:downloads_2");
        assert_eq!(second.name, "Downloads");
    }

    #[test]
    fn preview_snapshot_detects_same_count_replacement_and_target_validation_rejects_stale_hwnd() {
        let h1 = HWND(0x1001 as *mut std::ffi::c_void);
        let h2 = HWND(0x2002 as *mut std::ffi::c_void);
        let h_other = HWND(0x3003 as *mut std::ffi::c_void);

        let snap_a = preview_windows_snapshot(&[PreviewWindowInfo {
            hwnd: h1,
            title: "Doc A".into(),
            is_active: true,
            is_minimized: false,
            is_topmost: false,
        }]);
        // Same window count (1) but different HWND -> snapshot differs
        let snap_replaced = preview_windows_snapshot(&[PreviewWindowInfo {
            hwnd: h2,
            title: "Doc A".into(),
            is_active: true,
            is_minimized: false,
            is_topmost: false,
        }]);
        assert_ne!(snap_a, snap_replaced);

        // Same HWND, changed title -> snapshot differs
        let snap_title = preview_windows_snapshot(&[PreviewWindowInfo {
            hwnd: h1,
            title: "Doc B".into(),
            is_active: true,
            is_minimized: false,
            is_topmost: false,
        }]);
        assert_ne!(snap_a, snap_title);

        // Same HWND, changed active, minimized, or topmost state -> snapshot differs
        let snap_inactive = preview_windows_snapshot(&[PreviewWindowInfo {
            hwnd: h1,
            title: "Doc A".into(),
            is_active: false,
            is_minimized: false,
            is_topmost: false,
        }]);
        let snap_min = preview_windows_snapshot(&[PreviewWindowInfo {
            hwnd: h1,
            title: "Doc A".into(),
            is_active: true,
            is_minimized: true,
            is_topmost: false,
        }]);
        let snap_topmost = preview_windows_snapshot(&[PreviewWindowInfo {
            hwnd: h1,
            title: "Doc A".into(),
            is_active: true,
            is_minimized: false,
            is_topmost: true,
        }]);
        assert_ne!(snap_a, snap_inactive);
        assert_ne!(snap_a, snap_min);
        assert_ne!(snap_a, snap_topmost);

        let items = vec![DockAppItem {
            id: "pin:editor".into(),
            name: "Editor".into(),
            launch_target: String::new(),
            exe_path: String::new(),
            package_family: None,
            is_pinned: true,
            is_running: true,
            is_active: true,
            hwnds: vec![h2],
            window_titles: vec![(h2, "Doc A".into())],
            icon: None,
        }];

        // Current valid HWND belonging to shown app passes
        assert_eq!(
            is_valid_preview_target(h2.0 as isize, Some("pin:editor"), &items, |_| true),
            Some(h2)
        );
        // Stale HWND no longer in dock_items is rejected even if OS recycled the handle
        assert!(
            is_valid_preview_target(h1.0 as isize, Some("pin:editor"), &items, |_| true).is_none()
        );
        // Valid HWND belonging to another app or destroyed window is rejected
        assert!(
            is_valid_preview_target(h_other.0 as isize, Some("pin:editor"), &items, |_| true)
                .is_none()
        );
        assert!(
            is_valid_preview_target(h2.0 as isize, Some("pin:editor"), &items, |_| false).is_none()
        );
        assert!(
            is_valid_preview_target(h2.0 as isize, Some("pin:other"), &items, |_| true).is_none()
        );
    }

    #[test]
    fn dpi_scaled_preview_and_stack_popups_fit_within_work_area_without_overlapping_dock() {
        // Test high-DPI short/narrow viewports: 1366x768 @ 150% and 1920x1080 @ 200% / 250%
        let cases = [
            (1366, 768, 1.5_f32),
            (1920, 1080, 2.0_f32),
            (1920, 1080, 2.5_f32),
        ];
        let dock_h = 48.0_f32;
        let dock_gap = 8.0_f32;
        let margin = 12.0_f32;

        for (bw, bh, dpi) in cases {
            let bounds = RECT {
                left: 0,
                top: 0,
                right: bw,
                bottom: bh,
            };
            let work = bounds;
            let clearance = ((dock_h + dock_gap + margin) * dpi).round() as i32;

            for pos in [
                DockPosition::Bottom,
                DockPosition::Top,
                DockPosition::Left,
                DockPosition::Right,
            ] {
                let (avail_w, avail_h) =
                    popup_available_space_px(work, bounds, pos, dock_h, dock_gap, margin, dpi);

                // Both 4-card WindowPreviewPopup (930x172 horizontal or 240x658 vertical) and StackPopup (364x392)
                let preview_dip = if pos.is_vertical() {
                    (240_u32, 658_u32)
                } else {
                    (930_u32, 172_u32)
                };
                let stack_dip = (STACK_WIDTH as u32, MAX_STACK_HEIGHT as u32);

                for (lw, lh) in [preview_dip, stack_dip] {
                    let scale = fitted_popup_scale(lw, lh, dpi, avail_w, avail_h);
                    let w_px = (lw as f32 * scale).floor().max(2.0) as i32;
                    let h_px = (lh as f32 * scale).floor().max(2.0) as i32;
                    let (px, py) = anchor_popup_to_dock(
                        work,
                        bounds,
                        pos,
                        dock_h,
                        dock_gap,
                        margin,
                        (bw / 2, bh / 2),
                        w_px,
                        h_px,
                        dpi,
                    );

                    assert!(
                        px >= work.left + 8 && px + w_px <= work.right - 8,
                        "popup ({lw}x{lh}@{dpi} on {bw}x{bh} {pos:?}) X [{px}..{}] out of work",
                        px + w_px
                    );
                    assert!(
                        py >= work.top + 8 && py + h_px <= work.bottom - 8,
                        "popup ({lw}x{lh}@{dpi} on {bw}x{bh} {pos:?}) Y [{py}..{}] out of work",
                        py + h_px
                    );
                    match pos {
                        DockPosition::Bottom => assert!(py + h_px <= bounds.bottom - clearance),
                        DockPosition::Top => assert!(py >= bounds.top + clearance),
                        DockPosition::Left => assert!(px >= bounds.left + clearance),
                        DockPosition::Right => assert!(px + w_px <= bounds.right - clearance),
                    }
                }
            }
        }
    }

    #[test]
    fn launch_animation_triggers_only_when_launching_not_focusing_or_minimizing() {
        let mut app = DockAppItem {
            id: "pin:code".into(),
            name: "Code".into(),
            launch_target: "code.exe".into(),
            exe_path: "code.exe".into(),
            package_family: None,
            is_pinned: true,
            is_running: false,
            is_active: false,
            hwnds: Vec::new(),
            window_titles: Vec::new(),
            icon: None,
        };
        assert!(should_trigger_launch_anim(&app));

        // Running but empty hwnds (e.g. background process with no window) -> launches
        app.is_running = true;
        assert!(should_trigger_launch_anim(&app));

        // Running with open window (inactive -> focus/restore) -> must NOT trigger launch anim
        app.hwnds.push(HWND(0x1234 as *mut std::ffi::c_void));
        assert!(!should_trigger_launch_anim(&app));

        // Running + active (click minimizes) -> must NOT trigger launch anim
        app.is_active = true;
        assert!(!should_trigger_launch_anim(&app));
    }

    #[test]
    fn folder_picker_rx_handles_result_and_worker_disconnect() {
        // 1. Normal selection delivers path and clears receiver
        let (tx, rx) = mpsc::channel();
        let mut slot = Some(rx);
        assert!(poll_folder_picker_rx(&mut slot).is_none());
        assert!(slot.is_some());
        tx.send(Some(PathBuf::from(r"C:\Users\Demo\Projects")))
            .unwrap();
        assert_eq!(
            poll_folder_picker_rx(&mut slot),
            Some(Some(PathBuf::from(r"C:\Users\Demo\Projects")))
        );
        assert!(slot.is_none());

        // 2. Worker unwind/panic drops sender without sending -> Disconnected clears slot so Settings re-enables
        let (tx2, rx2) = mpsc::channel::<Option<PathBuf>>();
        let mut slot2 = Some(rx2);
        drop(tx2);
        assert_eq!(poll_folder_picker_rx(&mut slot2), Some(None));
        assert!(slot2.is_none());
    }

    #[test]
    fn icon_picker_rx_and_cycle_stack_icon_clear_custom_path() {
        let (tx, rx) = mpsc::channel();
        let mut slot = Some(PendingIconPicker {
            stack_id: "stack:downloads".into(),
            disabled_settings: true,
            rx,
        });
        assert!(poll_icon_picker_rx(&mut slot).is_none());
        let dummy_icon = RawIcon {
            width: 2,
            height: 2,
            bgra: vec![255; 16],
        };
        tx.send(IconPickerOutcome::Decoded {
            path: PathBuf::from(r"C:\Icons\folder.ico"),
            icon: dummy_icon,
        })
        .unwrap();
        match poll_icon_picker_rx(&mut slot) {
            Some((id, disabled, IconPickerOutcome::Decoded { path, icon })) => {
                assert_eq!(id, "stack:downloads");
                assert!(disabled);
                assert_eq!(path, PathBuf::from(r"C:\Icons\folder.ico"));
                assert_eq!((icon.width, icon.height), (2, 2));
            }
            _ => panic!("expected Decoded icon outcome"),
        }
        assert!(slot.is_none());

        // Invalid/oversized icon yields IconPickerOutcome::Invalid
        let (tx_bad, rx_bad) = mpsc::channel();
        let mut slot_bad = Some(PendingIconPicker {
            stack_id: "stack:bad".into(),
            disabled_settings: false,
            rx: rx_bad,
        });
        tx_bad.send(IconPickerOutcome::Invalid).unwrap();
        assert!(matches!(
            poll_icon_picker_rx(&mut slot_bad),
            Some((ref id, false, IconPickerOutcome::Invalid)) if id == "stack:bad"
        ));
        assert!(slot_bad.is_none());

        // Disconnected worker still yields Cancelled so Settings re-enables
        let (tx2, rx2) = mpsc::channel::<IconPickerOutcome>();
        let mut slot2 = Some(PendingIconPicker {
            stack_id: "stack:code".into(),
            disabled_settings: true,
            rx: rx2,
        });
        drop(tx2);
        assert!(matches!(
            poll_icon_picker_rx(&mut slot2),
            Some((ref id, true, IconPickerOutcome::Cancelled)) if id == "stack:code"
        ));
        assert!(slot2.is_none());

        // Setting stack icon explicitly clears custom_icon_path and applies StackIcon
        let mut cfg = AppConfig {
            dock_stacks: vec![DockStackConfig {
                id: "stack:code".into(),
                name: "Code".into(),
                path: r"C:\Code".into(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: Some(r"C:\Icons\custom.png".into()),
            }],
            ..AppConfig::default()
        };
        assert_eq!(
            set_stack_icon_by_id(&mut cfg, "stack:code", StackIcon::Code),
            Some((StackIcon::Code, StackColor::Auto))
        );
        assert_eq!(cfg.dock_stacks[0].icon, StackIcon::Code);
        assert_eq!(cfg.dock_stacks[0].custom_icon_path, None);
        assert_eq!(
            set_stack_icon_by_id(&mut cfg, "stack:missing", StackIcon::Code),
            None
        );

        // Setting stack color applies StackColor without resetting icon
        assert_eq!(
            set_stack_color_by_id(&mut cfg, "stack:code", StackColor::Teal),
            Some((StackIcon::Code, StackColor::Teal))
        );
        assert_eq!(cfg.dock_stacks[0].color, StackColor::Teal);
        assert_eq!(
            set_stack_color_by_id(&mut cfg, "stack:missing", StackColor::Teal),
            None
        );
    }

    #[test]
    fn build_default_browser_search_url_handles_queries_urls_and_rejects_unsafe_schemes() {
        assert_eq!(build_default_browser_search_url(""), None);
        assert_eq!(build_default_browser_search_url("   \t  "), None);
        assert_eq!(build_default_browser_search_url("hello\0world"), None);
        assert_eq!(build_default_browser_search_url("hello\nworld"), None);

        assert_eq!(
            build_default_browser_search_url("rust"),
            Some("https://www.baidu.com/s?wd=rust".into())
        );
        assert_eq!(
            build_default_browser_search_url("  rust & c++?  "),
            Some("https://www.baidu.com/s?wd=rust%20%26%20c%2B%2B%3F".into())
        );

        assert_eq!(
            build_default_browser_search_url("github.com"),
            Some("https://github.com".into())
        );
        assert_eq!(
            build_default_browser_search_url("youtube.com/watch?v=123"),
            Some("https://youtube.com/watch?v=123".into())
        );
        assert_eq!(
            build_default_browser_search_url("https://docs.rs/windows"),
            Some("https://docs.rs/windows".into())
        );
        assert_eq!(
            build_default_browser_search_url("HTTP://example.com/path"),
            Some("HTTP://example.com/path".into())
        );

        // Dangerous schemes must NEVER pass through directly; they fall back to safe Google search
        let file_url = build_default_browser_search_url("file:///C:/Windows/System32/calc.exe")
            .expect("file:// should fall back to safe search");
        assert!(file_url.starts_with("https://www.baidu.com/s?wd="));

        let js_url = build_default_browser_search_url("javascript:alert(document.cookie)")
            .expect("javascript: should fall back to safe search");
        assert!(js_url.starts_with("https://www.baidu.com/s?wd="));

        let msdt_url = build_default_browser_search_url("ms-msdt:id/PCWDiagnostic.exe")
            .expect("ms-msdt: should fall back to safe search");
        assert!(msdt_url.starts_with("https://www.baidu.com/s?wd="));

        let cmd_url = build_default_browser_search_url("cmd:calc.exe")
            .expect("cmd: should fall back to safe search");
        assert!(cmd_url.starts_with("https://www.baidu.com/s?wd="));

        let dotted = build_default_browser_search_url(".hidden.com")
            .expect("leading dot should fall back to safe search");
        assert!(dotted.starts_with("https://www.baidu.com/s?wd="));
    }

    #[test]
    fn shell_metacharacters_are_percent_encoded_and_never_passed_as_bare_urls() {
        for raw in [
            "& calc",
            "| whoami",
            "^",
            "%TEMP%",
            "\"",
            "example.com/&calc\"&whoami",
            "example.com/|whoami",
            "example.com/^calc",
            "example.com/%TEMP%",
            "example.com/\"calc\"",
            "example.com\\calc",
            "https://example.com/|whoami",
            "https://example.com/^calc",
            "https://example.com/%TEMP%",
            "https://example.com/\"calc\"",
            "https://example.com/a\\b",
        ] {
            let url = build_default_browser_search_url(raw)
                .unwrap_or_else(|| panic!("expected safe fallback search URL for {raw:?}"));
            assert!(
                url.starts_with("https://www.baidu.com/s?wd="),
                "metacharacter payload {raw:?} must fall back to Google Search, got {url:?}"
            );
            assert!(
                is_safe_http_url(&url),
                "generated search URL must pass strict HTTP(S) validation: {url:?}"
            );
            let query_part = url.strip_prefix("https://www.baidu.com/s?wd=").unwrap();
            assert!(!query_part.contains('&'));
            assert!(!query_part.contains('|'));
            assert!(!query_part.contains('^'));
            assert!(!query_part.contains('"'));
            assert!(!query_part.contains('\\'));
        }

        // Strict HTTP(S) launcher validator rejects non-HTTP schemes, quotes, backslashes, and spaces
        assert!(is_safe_http_url("https://www.baidu.com/s?wd=rust%20%26%20calc"));
        assert!(is_safe_http_url("http://localhost:3000/api?a=1&b=2"));
        assert!(!is_safe_http_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_safe_http_url("https://example.com/\"&calc"));
        assert!(!is_safe_http_url("https://example.com/a\\b"));
        assert!(!is_safe_http_url("https://example.com/a b"));
        assert!(!is_safe_http_url("https://example.com/%TEMP%"));
        assert!(!is_safe_http_url("https://example.com/^calc"));
        assert!(!is_safe_http_url("https://example.com/|whoami"));
        assert!(!is_safe_http_url("https://"));
    }

    #[test]
    fn global_shortcut_state_tracks_registrations_and_reports_conflicts() {
        let mut state = GlobalShortcutState::default();
        let mut reg_calls = Vec::new();
        let mut unreg_calls = Vec::new();

        // First enable: Ctrl+Alt+C fails (in use by another app), others succeed
        let conflicts = state.sync_with(
            true,
            |id, _vk| {
                reg_calls.push(id);
                id != HOTKEY_CONTROL_CENTER
            },
            |id| unreg_calls.push(id),
        );
        assert_eq!(conflicts, vec!["Ctrl+Alt+C"]);
        assert_eq!(format_shortcut_conflict_notice(&conflicts), "Shortcut in use: Ctrl+Alt+C");
        assert_eq!(reg_calls.len(), GLOBAL_SHORTCUT_SPECS.len());
        assert!(unreg_calls.is_empty());

        // Second enable: only retries the unregistered ID (never double-registers active ones)
        reg_calls.clear();
        let conflicts2 = state.sync_with(
            true,
            |id, _vk| {
                reg_calls.push(id);
                true
            },
            |id| unreg_calls.push(id),
        );
        assert!(conflicts2.is_empty());
        assert_eq!(reg_calls, vec![HOTKEY_CONTROL_CENTER]);

        // Disable: unregisters every active ID once
        let conflicts3 = state.sync_with(false, |_, _| true, |id| unreg_calls.push(id));
        assert!(conflicts3.is_empty());
        assert_eq!(unreg_calls.len(), GLOBAL_SHORTCUT_SPECS.len());

        // Second disable: no-op (zero redundant UnregisterHotKey calls)
        unreg_calls.clear();
        let conflicts4 = state.sync_with(false, |_, _| true, |id| unreg_calls.push(id));
        assert!(conflicts4.is_empty());
        assert!(unreg_calls.is_empty());

        assert_eq!(
            format_shortcut_conflict_notice(&["Ctrl+Alt+C", "Ctrl+Alt+M"]),
            "Shortcut in use: Ctrl+Alt+C (+1 more)"
        );
    }

    #[test]
    fn hotkey_toggle_island_blocks_expansion_when_settings_visible() {
        // Hidden Island: no-op regardless of Settings state
        assert_eq!(next_island_expanded_on_hotkey(false, false, false), None);
        assert_eq!(next_island_expanded_on_hotkey(false, true, true), None);

        // Settings visible + collapsed Island: MUST NOT expand over Settings
        assert_eq!(next_island_expanded_on_hotkey(true, false, true), None);

        // Settings visible + already expanded Island: collapsing remains allowed
        assert_eq!(next_island_expanded_on_hotkey(true, true, true), Some(false));

        // Settings hidden: toggles both ways normally
        assert_eq!(next_island_expanded_on_hotkey(true, false, false), Some(true));
        assert_eq!(next_island_expanded_on_hotkey(true, true, false), Some(false));
    }

    #[test]
    fn storage_clean_guard_rejects_batched_double_click_and_invalid_states() {
        use crate::sys::storage::CacheCategoryInfo;

        let mut snap = StorageSnapshot {
            categories: vec![
                CacheCategoryInfo {
                    category: CacheCategory::WindowsTemp,
                    bytes: 128 << 20,
                    item_count: 14,
                    selected: true,
                },
                CacheCategoryInfo {
                    category: CacheCategory::Thumbnails,
                    bytes: 0,
                    item_count: 0,
                    selected: false,
                },
            ],
            total_reclaimable: 128 << 20,
            ..Default::default()
        };

        // Wrong tab must be rejected without setting cleaning
        assert_eq!(try_begin_storage_clean(StatsTab::Monitor, &mut snap), None);
        assert!(!snap.cleaning);

        // Active scan must reject clean
        snap.scanning = true;
        assert_eq!(try_begin_storage_clean(StatsTab::Storage, &mut snap), None);
        assert!(!snap.cleaning);
        snap.scanning = false;

        // Zero-byte selection must reject clean
        snap.categories[0].selected = false;
        snap.categories[1].selected = true;
        assert_eq!(try_begin_storage_clean(StatsTab::Storage, &mut snap), None);
        assert!(!snap.cleaning);

        // Valid first click succeeds and immediately marks cleaning = true
        snap.categories[0].selected = true;
        let first = try_begin_storage_clean(StatsTab::Storage, &mut snap);
        assert_eq!(
            first,
            Some(vec![CacheCategory::WindowsTemp, CacheCategory::Thumbnails])
        );
        assert!(snap.cleaning);

        // Immediate batched second click in the same frame must be rejected
        assert_eq!(try_begin_storage_clean(StatsTab::Storage, &mut snap), None);
    }

    #[test]
    fn ms_settings_uri_classifier_accepts_only_ms_settings_prefix() {
        assert!(is_ms_settings_uri("ms-settings:"));
        assert!(is_ms_settings_uri("ms-settings:windowsupdate"));
        assert!(!is_ms_settings_uri(""));
        assert!(!is_ms_settings_uri("ms-settings"));
        assert!(!is_ms_settings_uri("https://example.com"));
        assert!(!is_ms_settings_uri("cmd.exe"));
        assert!(!launch_ms_settings_uri("https://example.com"));
    }

    #[test]
    fn power_shutdown_command_reports_spawn_error_and_nonzero_exit() {
        use std::os::windows::process::ExitStatusExt;
        use std::process::ExitStatus;

        let (tx, rx) = std::sync::mpsc::channel();
        run_power_command_checked(
            || Ok(ExitStatus::from_raw(0)),
            "Restart failed",
            "Open Windows Update to finish restarting",
            &tx,
        );
        assert!(rx.try_recv().is_err());

        run_power_command_checked(
            || Ok(ExitStatus::from_raw(5)),
            "Restart failed",
            "Open Windows Update to finish restarting",
            &tx,
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            ("Restart failed", "Open Windows Update to finish restarting")
        );

        run_power_command_checked(
            || Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied")),
            "Shut down failed",
            "Open Windows Update to finish restarting",
            &tx,
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            ("Shut down failed", "Open Windows Update to finish restarting")
        );
    }

    #[test]
    fn compute_compensated_snap_rect_adjusts_dwm_borders_and_falls_back_when_zero() {
        use crate::shell::snap::compute_compensated_snap_rect;
        let win_rect = RECT {
            left: 93,
            top: 100,
            right: 907,
            bottom: 707,
        };
        let ext_rect = RECT {
            left: 100,
            top: 100,
            right: 900,
            bottom: 700,
        };

        // Left half of a 1920x1032 work area
        let left_target = RECT {
            left: 0,
            top: 0,
            right: 960,
            bottom: 1032,
        };
        let left_snap = compute_compensated_snap_rect(left_target, win_rect, ext_rect);
        assert_eq!(
            left_snap,
            RECT {
                left: -7,
                top: 0,
                right: 967,
                bottom: 1039,
            }
        );

        // Right half of the same work area
        let right_target = RECT {
            left: 960,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let right_snap = compute_compensated_snap_rect(right_target, win_rect, ext_rect);
        assert_eq!(
            right_snap,
            RECT {
                left: 953,
                top: 0,
                right: 1927,
                bottom: 1039,
            }
        );

        // Zero-border fallback (ext_rect == win_rect) leaves target unchanged
        assert_eq!(
            compute_compensated_snap_rect(left_target, ext_rect, ext_rect),
            left_target
        );
        assert_eq!(
            compute_compensated_snap_rect(right_target, ext_rect, ext_rect),
            right_target
        );
    }

    #[test]
    fn parse_brightness_power_setting_handles_unaligned_raw_buffers() {
        let guid_off = std::mem::offset_of!(POWERBROADCAST_SETTING, PowerSetting);
        let len_off = std::mem::offset_of!(POWERBROADCAST_SETTING, DataLength);
        let data_off = std::mem::offset_of!(POWERBROADCAST_SETTING, Data);

        // Allocate extra padding and slice at index 1 to force an unaligned base pointer
        let mut backing = [0u8; 64];
        let buf = &mut backing[1..];
        let guid_bytes = unsafe {
            std::slice::from_raw_parts(
                (&GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS as *const GUID).cast::<u8>(),
                std::mem::size_of::<GUID>(),
            )
        };
        buf[guid_off..guid_off + std::mem::size_of::<GUID>()].copy_from_slice(guid_bytes);
        buf[len_off..len_off + 4].copy_from_slice(&4u32.to_le_bytes());
        buf[data_off..data_off + 4].copy_from_slice(&72u32.to_le_bytes());

        assert_eq!(unsafe { parse_brightness_power_setting(buf.as_ptr()) }, Some(72));

        // Values > 100 clamp to 100
        buf[data_off..data_off + 4].copy_from_slice(&145u32.to_le_bytes());
        assert_eq!(unsafe { parse_brightness_power_setting(buf.as_ptr()) }, Some(100));

        // Short DataLength (< 4) is rejected
        buf[len_off..len_off + 4].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(unsafe { parse_brightness_power_setting(buf.as_ptr()) }, None);

        // Wrong GUID and null pointer are rejected
        buf[len_off..len_off + 4].copy_from_slice(&4u32.to_le_bytes());
        buf[guid_off] ^= 0xFF;
        assert_eq!(unsafe { parse_brightness_power_setting(buf.as_ptr()) }, None);
        assert_eq!(unsafe { parse_brightness_power_setting(std::ptr::null()) }, None);
    }

    #[test]
    fn bluetooth_hud_tracker_tracks_multi_device_and_guards_transient_failures() {
        use crate::sys::quick_controls::{BluetoothDevice, QuickControlsSnapshot};

        let dev = |name: &str, address: u64, connected: bool| BluetoothDevice {
            name: name.into(),
            address,
            connected,
            remembered: true,
        };

        let mut tracker = BluetoothHudTracker::default();

        // Version 0 never initializes or emits
        assert!(tracker
            .update_from_snapshot(&QuickControlsSnapshot::default())
            .is_empty());
        assert!(!tracker.initialized);

        // First non-zero snapshot sets baseline silently even if already connected
        let snap1 = QuickControlsSnapshot {
            version: 1,
            bt_available: true,
            bt_on: true,
            bt_connected_name: Some("AirPods Pro".into()),
            bt_devices: vec![dev("AirPods Pro", 1, true), dev("MX Master 3S", 2, false)],
            ..Default::default()
        };
        assert!(tracker.update_from_snapshot(&snap1).is_empty());
        assert!(tracker.initialized);

        // Connecting a secondary device fires Connected("MX Master 3S") while primary stays connected
        let snap2 = QuickControlsSnapshot {
            version: 2,
            bt_available: true,
            bt_on: true,
            bt_connected_name: Some("AirPods Pro".into()),
            bt_devices: vec![dev("AirPods Pro", 1, true), dev("MX Master 3S", 2, true)],
            ..Default::default()
        };
        assert_eq!(
            tracker.update_from_snapshot(&snap2),
            vec![BluetoothHudTransition::Connected("MX Master 3S".into())]
        );

        // Transient enumeration failure (!bt_available) ignores disconnects
        let snap_transient_fail = QuickControlsSnapshot {
            version: 3,
            bt_available: false,
            bt_on: false,
            bt_connected_name: None,
            bt_devices: Vec::new(),
            ..Default::default()
        };
        assert!(tracker.update_from_snapshot(&snap_transient_fail).is_empty());

        // Recovery with both devices still connected emits nothing (no spurious reconnect)
        let snap_recovered = QuickControlsSnapshot {
            version: 4,
            ..snap2.clone()
        };
        assert!(tracker.update_from_snapshot(&snap_recovered).is_empty());

        // Disconnecting secondary device while bt_available is true emits Disconnected("MX Master 3S")
        let snap5 = QuickControlsSnapshot {
            version: 5,
            bt_available: true,
            bt_on: true,
            bt_connected_name: Some("AirPods Pro".into()),
            bt_devices: vec![dev("AirPods Pro", 1, true), dev("MX Master 3S", 2, false)],
            ..Default::default()
        };
        assert_eq!(
            tracker.update_from_snapshot(&snap5),
            vec![BluetoothHudTransition::Disconnected("MX Master 3S".into())]
        );

        // Turning Bluetooth off (bt_available = true, bt_on = false) emits Disconnected for remaining device
        let snap6 = QuickControlsSnapshot {
            version: 6,
            bt_available: true,
            bt_on: false,
            bt_connected_name: None,
            bt_devices: Vec::new(),
            ..Default::default()
        };
        assert_eq!(
            tracker.update_from_snapshot(&snap6),
            vec![BluetoothHudTransition::Disconnected("AirPods Pro".into())]
        );
    }

    #[test]
    fn brightness_hud_tracker_primes_silently_and_suppresses_echo_window() {
        let mut tracker = BrightnessHudTracker::default();
        let t0 = Instant::now();

        // Initial PBT_POWERSETTINGCHANGE registration callback primes baseline without firing HUD
        assert_eq!(tracker.on_power_setting_changed_at(75, t0), None);
        assert!(tracker.primed);
        assert_eq!(tracker.last_pct, Some(75));

        // Duplicate notification does not fire
        assert_eq!(
            tracker.on_power_setting_changed_at(75, t0 + Duration::from_millis(50)),
            None
        );

        // Subsequent external change fires HUD
        assert_eq!(
            tracker.on_power_setting_changed_at(80, t0 + Duration::from_millis(100)),
            Some(80)
        );

        // Control Center slider drag to 55 fires HUD immediately
        let t_slide = t0 + Duration::from_millis(200);
        assert_eq!(
            tracker.on_slider_changed_at(Some(80), Some(55), t_slide),
            Some(55)
        );

        // Delayed +/-1 and +/-2 rounded echoes within 800ms are suppressed
        assert_eq!(
            tracker.on_power_setting_changed_at(54, t_slide + Duration::from_millis(150)),
            None
        );
        assert_eq!(
            tracker.on_power_setting_changed_at(57, t_slide + Duration::from_millis(400)),
            None
        );

        // A genuine larger change (> +/-2) within 800ms still fires
        assert_eq!(
            tracker.on_power_setting_changed_at(65, t_slide + Duration::from_millis(500)),
            Some(65)
        );

        // After 800ms window expires, even +/-1 or +/-2 changes fire normally
        assert_eq!(
            tracker.on_power_setting_changed_at(56, t_slide + Duration::from_millis(900)),
            Some(56)
        );

        // Unchanged slider drag emits nothing
        assert_eq!(
            tracker.on_slider_changed_at(Some(56), Some(56), t_slide + Duration::from_millis(950)),
            None
        );
    }

    #[test]
    fn island_hit_region_bounds_match_exact_pill_and_stadium_diameter_across_dpi() {
        let left = 146.0_f32;
        let top = 10.0_f32;
        let right = 314.0_f32;
        let bottom = 40.0_f32; // h = 30.0, r = 15.0

        for (dpi, expected_diam) in [(1.0_f32, 30), (1.25_f32, 38), (1.5_f32, 45)] {
            let host_w = (460.0 * dpi).round() as u32;
            let host_h = (410.0 * dpi).round() as u32;
            let (x1, y1, x2, y2, diam) =
                island_hit_region_bounds(left, top, right, bottom, dpi, host_w, host_h, false);
            assert_eq!(x1, (left * dpi).floor() as i32);
            assert_eq!(y1, (top * dpi).ceil() as i32);
            assert!(y1 >= (top * dpi).floor() as i32);
            assert_eq!(x2, (right * dpi).ceil() as i32);
            assert_eq!(y2, (bottom * dpi).ceil() as i32);
            assert_eq!(diam, expected_diam);
        }

        // Drag-hover still pins y1 to 0 so top-edge drops stay active
        let (_, drag_y1, _, _, _) =
            island_hit_region_bounds(left, top, right, bottom, 1.25, 575, 513, true);
        assert_eq!(drag_y1, 0);
    }

    #[test]
    fn weather_service_start_and_island_clock_polling_gates_behave_cleanly() {
        // Starts after ResetDefaults / SetDynamicIslandEnabled(true) when initially disabled
        assert!(should_start_weather_service(
            true,
            false,
            config::WidgetPlacement::Island,
            false
        ));
        // Also starts when Weather widget is placed on Dock even if Island is disabled or Dock is Top
        assert!(should_start_weather_service(
            false,
            false,
            config::WidgetPlacement::Dock,
            false
        ));
        assert!(should_start_weather_service(
            true,
            true,
            config::WidgetPlacement::Dock,
            false
        ));
        // Does NOT start when Weather widget is Off even with Island enabled
        assert!(!should_start_weather_service(
            true,
            false,
            config::WidgetPlacement::Off,
            false
        ));
        // Does not respawn if already started or if neither Island nor Dock needs Weather
        assert!(!should_start_weather_service(
            true,
            false,
            config::WidgetPlacement::Island,
            true
        ));
        assert!(!should_start_weather_service(
            false,
            false,
            config::WidgetPlacement::Island,
            false
        ));
        assert!(!should_start_weather_service(
            true,
            true,
            config::WidgetPlacement::Island,
            false
        ));

        // Clock rollover polls only when visible and >= 1s has elapsed
        assert!(!should_poll_island_clock(
            true,
            false,
            false,
            Duration::from_millis(999)
        ));
        assert!(should_poll_island_clock(
            true,
            false,
            false,
            Duration::from_secs(1)
        ));
        assert!(!should_poll_island_clock(
            false,
            false,
            false,
            Duration::from_secs(2)
        ));
        assert!(!should_poll_island_clock(
            true,
            true,
            false,
            Duration::from_secs(2)
        ));
        assert!(!should_poll_island_clock(
            true,
            false,
            true,
            Duration::from_secs(2)
        ));
    }

    #[test]
    fn should_display_notification_banner_gates_on_dnd_and_island_allowed() {
        assert!(should_display_notification_banner(false, true));
        assert!(!should_display_notification_banner(true, true));
        assert!(!should_display_notification_banner(false, false));
        assert!(!should_display_notification_banner(true, false));
    }

    #[test]
    fn global_shortcut_specs_include_color_picker_and_region_snip() {
        assert!(GLOBAL_SHORTCUT_SPECS.contains(&(
            HOTKEY_COLOR_PICKER,
            VK_P.0 as u32,
            "Ctrl+Alt+P"
        )));
        assert!(GLOBAL_SHORTCUT_SPECS.contains(&(
            HOTKEY_REGION_SNIP,
            VK_S.0 as u32,
            "Ctrl+Alt+S"
        )));
        assert!(GLOBAL_SHORTCUT_SPECS.contains(&(
            HOTKEY_TEXT_EXTRACT,
            VK_O.0 as u32,
            "Ctrl+Alt+O"
        )));
        assert!(GLOBAL_SHORTCUT_SPECS.contains(&(
            HOTKEY_CLIPBOARD,
            VK_V.0 as u32,
            "Ctrl+Alt+V"
        )));
        assert!(GLOBAL_SHORTCUT_SPECS.contains(&(
            HOTKEY_SNAP_LEFT,
            VK_LEFT.0 as u32,
            "Ctrl+Alt+Left"
        )));
        assert!(GLOBAL_SHORTCUT_SPECS.contains(&(
            HOTKEY_SNAP_MAXIMIZE,
            VK_RETURN.0 as u32,
            "Ctrl+Alt+Enter"
        )));
    }

    #[test]
    fn ocr_generation_invalidates_pending_ocr_when_newer_tool_or_capture_runs() {
        let mut ocr_gen = 0u64;
        let ocr_job_1 = next_ocr_generation(&mut ocr_gen);
        assert_eq!(ocr_job_1, 1);

        // Starting ColorPicker/RegionSnip/TextExtract or finishing PickedColor/CapturedSnip bumps ocr_gen.
        let after_new_tool = next_ocr_generation(&mut ocr_gen);
        assert_ne!(after_new_tool, ocr_job_1);
        assert_eq!(ocr_gen, 2);

        let after_color_or_snip = next_ocr_generation(&mut ocr_gen);
        assert_ne!(after_color_or_snip, ocr_job_1);
        assert_eq!(ocr_gen, 3);
    }

    #[test]
    fn dnd_suppresses_native_toasts_even_when_island_suppress_native_toasts_is_false() {
        let mut cfg = AppConfig {
            dynamic_island_enabled: true,
            island_notifications_enabled: true,
            island_suppress_native_toasts: false,
            dnd_enabled: true,
            ..AppConfig::default()
        };
        assert!(should_suppress_native_toasts(&cfg, false, false, 0));
        assert!(!should_suppress_native_toasts(&cfg, true, false, 0));

        cfg.island_notifications_enabled = false;
        assert!(!should_suppress_native_toasts(&cfg, false, false, 0));

        cfg.island_notifications_enabled = true;
        cfg.dynamic_island_enabled = false;
        assert!(!should_suppress_native_toasts(&cfg, false, false, 0));
    }

    #[test]
    fn control_center_clamps_to_work_area_and_dock_on_768p_scaled_displays() {
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 1366,
            bottom: 768,
        };
        let work = RECT {
            left: 0,
            top: 0,
            right: 1366,
            bottom: 720,
        };
        let cfg = AppConfig::default();
        for dpi in [1.0f32, 1.25, 1.5] {
            let (scale, w_px, h_px) = audio_popup_dimensions(work, bounds, &cfg, dpi);
            let (ax, ay) = anchor_popup_to_dock(
                work,
                bounds,
                cfg.dock_position,
                cfg.dock_height,
                cfg.dock_bottom_gap,
                12.0,
                (683, 730),
                w_px,
                h_px,
                dpi,
            );
            let clearance = ((cfg.dock_height + cfg.dock_bottom_gap + 12.0) * dpi).round() as i32;
            assert!(scale >= 0.5 && scale <= dpi);
            assert!(ax >= work.left + 8);
            assert!(ax + w_px <= work.right - 8);
            assert!(ay >= work.top + 8);
            assert!(ay + h_px <= work.bottom - 8);
            assert!(ay + h_px <= bounds.bottom - clearance);
        }
    }

    #[test]
    fn update_trigger_decision_matches_update_status() {
        let info = UpdateInfo {
            version: "9.9.9".into(),
            tag: "v9.9.9".into(),
            url: "https://github.com/example/repo/releases/tag/v9.9.9".into(),
            download_url: Some("https://github.com/example/repo/releases/download/v9.9.9/app.zip".into()),
            expected_sha256: Some("0".repeat(64)),
        };
        assert_eq!(
            decide_update_trigger(&UpdateStatus::Available(info)),
            UpdateTriggerDecision::StartInstall
        );
        assert_eq!(
            decide_update_trigger(&UpdateStatus::Idle),
            UpdateTriggerDecision::StartCheck
        );
        assert_eq!(
            decide_update_trigger(&UpdateStatus::UpToDate),
            UpdateTriggerDecision::StartCheck
        );
        assert_eq!(
            decide_update_trigger(&UpdateStatus::Error("network error".into())),
            UpdateTriggerDecision::StartCheck
        );
        assert_eq!(
            decide_update_trigger(&UpdateStatus::Checking),
            UpdateTriggerDecision::InFlightNoOp
        );
        assert_eq!(
            decide_update_trigger(&UpdateStatus::Downloading("v9.9.9".into())),
            UpdateTriggerDecision::InFlightNoOp
        );
        assert_eq!(
            decide_update_trigger(&UpdateStatus::Installing("v9.9.9".into())),
            UpdateTriggerDecision::InFlightNoOp
        );
    }

    #[test]
    fn initial_alt_tab_selection_picks_mru_previous_and_wraps_reverse() {
        assert_eq!(initial_alt_tab_selection(0, false), 0);
        assert_eq!(initial_alt_tab_selection(0, true), 0);
        assert_eq!(initial_alt_tab_selection(1, false), 0);
        assert_eq!(initial_alt_tab_selection(1, true), 0);
        assert_eq!(initial_alt_tab_selection(2, false), 1);
        assert_eq!(initial_alt_tab_selection(2, true), 1);
        assert_eq!(initial_alt_tab_selection(5, false), 1);
        assert_eq!(initial_alt_tab_selection(5, true), 4);
    }

    #[test]
    fn move_active_window_to_front_fixes_topmost_window_ordering() {
        let mut wins = vec![
            crate::shell::windows::RunningWindow {
                hwnd: HWND(std::ptr::without_provenance_mut(1)),
                title: "PiP Topmost".into(),
                exe_path: "c:\\pip.exe".into(),
                package_family: None,
                aumid: None,
                is_active: false,
            },
            crate::shell::windows::RunningWindow {
                hwnd: HWND(std::ptr::without_provenance_mut(2)),
                title: "Active App".into(),
                exe_path: "c:\\active.exe".into(),
                package_family: None,
                aumid: None,
                is_active: true,
            },
            crate::shell::windows::RunningWindow {
                hwnd: HWND(std::ptr::without_provenance_mut(3)),
                title: "Previous App".into(),
                exe_path: "c:\\prev.exe".into(),
                package_family: None,
                aumid: None,
                is_active: false,
            },
        ];
        move_active_window_to_front(&mut wins);
        assert_eq!(wins[0].title, "Active App");
        assert_eq!(wins[1].title, "PiP Topmost");
        assert_eq!(wins[2].title, "Previous App");
    }

    #[test]
    fn synced_brightness_fanout_targets_only_external_ddc_monitors() {
        use crate::sys::monitors::MonitorSnapshot;
        let monitors = vec![
            MonitorSnapshot {
                id: "internal-0".into(),
                name: "Built-in Display".into(),
                is_primary: true,
                is_internal: true,
                ddc_supported: false,
                brightness: Some(80),
                contrast: None,
                speaker_volume: None,
            },
            MonitorSnapshot {
                id: "ext-ddc-1".into(),
                name: "Dell U2723QE".into(),
                is_primary: false,
                is_internal: false,
                ddc_supported: true,
                brightness: Some(65),
                contrast: Some(75),
                speaker_volume: None,
            },
            MonitorSnapshot {
                id: "ext-noddc-2".into(),
                name: "HDMI TV".into(),
                is_primary: false,
                is_internal: false,
                ddc_supported: false,
                brightness: None,
                contrast: None,
                speaker_volume: None,
            },
            MonitorSnapshot {
                id: "ext-ddc-3".into(),
                name: "LG UltraFine".into(),
                is_primary: false,
                is_internal: false,
                ddc_supported: true,
                brightness: Some(70),
                contrast: None,
                speaker_volume: Some(50),
            },
        ];

        let targets = synced_external_brightness_targets(&monitors);
        assert_eq!(targets, vec!["ext-ddc-1", "ext-ddc-3"]);
        assert_eq!(
            primary_or_first_external_ddc_target(&monitors),
            Some("ext-ddc-1")
        );
    }

    #[test]
    fn external_only_brightness_target_prefers_primary_ddc_monitor() {
        use crate::sys::monitors::MonitorSnapshot;
        let monitors = vec![
            MonitorSnapshot {
                id: "ext-sec".into(),
                name: "Secondary DDC".into(),
                is_primary: false,
                is_internal: false,
                ddc_supported: true,
                brightness: Some(50),
                contrast: None,
                speaker_volume: None,
            },
            MonitorSnapshot {
                id: "ext-pri".into(),
                name: "Primary DDC".into(),
                is_primary: true,
                is_internal: false,
                ddc_supported: true,
                brightness: Some(80),
                contrast: None,
                speaker_volume: None,
            },
        ];
        assert_eq!(
            primary_or_first_external_ddc_target(&monitors),
            Some("ext-pri")
        );
    }

    #[test]
    fn dock_badge_counts_increment_cap_and_clear_by_name_or_exe_stem() {
        let mut tracker = DockBadgeTracker::default();
        assert!(!tracker.on_notification(1, "   "));
        assert!(tracker.on_notification(10, "Google Chrome"));
        assert!(tracker.on_notification(11, "chrome.exe"));
        // Duplicate notification id is idempotent
        assert!(!tracker.on_notification(11, "chrome.exe"));
        assert_eq!(tracker.counts().get("chrome"), Some(&2));

        // Exact count tracks past 999 (display caps at "99+") so 1,024-entry eviction stays exact
        tracker.counts.insert("discord".into(), 998);
        assert!(tracker.on_notification(20, "Discord"));
        assert!(tracker.on_notification(21, "Discord"));
        assert_eq!(tracker.counts().get("discord"), Some(&1000));

        // Idempotent dismiss: dismissing toast + history for id=10 only decrements once
        assert!(tracker.on_dismiss_notification(10, "Chrome"));
        assert_eq!(tracker.counts().get("chrome"), Some(&1));
        assert!(!tracker.on_dismiss_notification(10, "Chrome"));
        assert_eq!(tracker.counts().get("chrome"), Some(&1));
        // Synthetic alerts (id <= 0) never decrement real app badges
        assert!(!tracker.on_dismiss_notification(-1002, "Chrome"));
        assert_eq!(tracker.counts().get("chrome"), Some(&1));
        // Dismissing second notification clears the badge
        assert!(tracker.on_dismiss_notification(11, "Chrome"));
        assert!(!tracker.counts().contains_key("chrome"));

        // Clear by DockAppItem name or exe stem also invalidates prior notification IDs
        assert!(tracker.on_notification(30, "Visual Studio Code"));
        let item = DockAppItem {
            id: "vscode".into(),
            name: "Visual Studio Code".into(),
            launch_target: String::new(),
            exe_path: r"C:\Users\demo\AppData\Local\Programs\Microsoft VS Code\Code.exe".into(),
            package_family: None,
            is_pinned: true,
            is_running: true,
            is_active: false,
            hwnds: Vec::new(),
            window_titles: Vec::new(),
            icon: None,
        };
        assert!(tracker.clear_for_item(&item));
        assert!(!tracker.counts().contains_key("code"));
        // New notification arrives; dismissing old id=30 from history must NOT clear id=31
        assert!(tracker.on_notification(31, "Visual Studio Code"));
        assert!(!tracker.on_dismiss_notification(30, "Visual Studio Code"));
        assert_eq!(tracker.counts().get("code"), Some(&1));

        // Identical synthetic alerts have distinct event_ids: dismissing the older one preserves the newer one
        let older_synthetic = SystemNotification {
            id: -1002,
            event_id: 10,
            app_name: "ChalzDock".into(),
            title: "Sleep unavailable".into(),
            body: "Windows could not enter sleep mode".into(),
            avatar_bgra: None,
            received_unix: 100,
        };
        let newer_synthetic = SystemNotification {
            event_id: 11,
            ..older_synthetic.clone()
        };
        let mut pending = VecDeque::new();
        pending.push_back(older_synthetic.clone());
        pending.push_back(newer_synthetic.clone());
        let mut pending_manual_update = Some(SystemNotification {
            id: -1001,
            event_id: 12,
            app_name: "ChalzDock".into(),
            title: "Update available".into(),
            body: "v1.6.0 ready".into(),
            avatar_bgra: None,
            received_unix: 100,
        });
        let mut resume_pending = true;
        let mut active_notif = Some(older_synthetic.clone());
        assert!(dismiss_queued_notification_match(
            &mut pending,
            &mut pending_manual_update,
            &mut active_notif,
            older_synthetic.event_id,
            older_synthetic.id,
        ));
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].event_id, 11);
        assert!(active_notif.is_none());

        // Clear All clears badges, pending banners, update toasts, resume flag, and active_notif
        active_notif = Some(SystemNotification {
            id: 32,
            event_id: 13,
            app_name: "Discord".into(),
            title: "Ping".into(),
            body: String::new(),
            avatar_bgra: None,
            received_unix: 101,
        });
        assert!(clear_all_notification_state(
            &mut tracker,
            &mut pending,
            &mut pending_manual_update,
            &mut resume_pending,
            &mut active_notif,
        ));
        assert!(tracker.counts().is_empty());
        assert!(pending.is_empty());
        assert!(pending_manual_update.is_none());
        assert!(!resume_pending);
        assert!(active_notif.is_none());

        // 1,024 notifications from one app + 999 evictions leaves exactly 25 (no 999-cap desync)
        let mut evict_tracker = DockBadgeTracker::default();
        for id in 1..=1024 {
            assert!(evict_tracker.on_notification(id, "Discord"));
        }
        assert_eq!(evict_tracker.counts().get("discord"), Some(&1024));
        for id in 1025..=(1024 + 999) {
            assert!(evict_tracker.on_notification(id, "Chrome"));
        }
        assert_eq!(evict_tracker.counts().get("discord"), Some(&25));
        assert_eq!(evict_tracker.counts().get("chrome"), Some(&999));
    }

    #[test]
    fn dock_monitor_follow_falls_back_to_primary_when_active_disconnects() {
        let primary = MonitorMetrics {
            bounds: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            work: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
        };
        let secondary = MonitorMetrics {
            bounds: RECT { left: 1920, top: 0, right: 3840, bottom: 1080 },
            work: RECT { left: 1920, top: 0, right: 3840, bottom: 1040 },
        };

        // Still connected + follow_cursor ON -> keeps secondary (with refreshed work area)
        let kept = resolve_dock_monitor_after_display_change(
            secondary,
            &[primary, secondary],
            true,
            primary,
        );
        assert_eq!(kept.bounds, secondary.bounds);

        // Disconnected + follow_cursor ON -> falls back cleanly to primary
        let fallback =
            resolve_dock_monitor_after_display_change(secondary, &[primary], true, primary);
        assert_eq!(fallback.bounds, primary.bounds);

        // follow_cursor OFF -> always returns primary
        let disabled = resolve_dock_monitor_after_display_change(
            secondary,
            &[primary, secondary],
            false,
            primary,
        );
        assert_eq!(disabled.bounds, primary.bounds);
    }

    #[test]
    fn process_exe_matches_kill_target_rejects_reused_pid_and_matches_expected_app() {
        assert!(process_exe_matches_kill_target(
            r"C:\Windows\System32\notepad.exe",
            "notepad",
            "Notepad",
        ));
        assert!(process_exe_matches_kill_target(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "chrome",
            "Google Chrome",
        ));
        // Reused PID running a different binary must be rejected
        assert!(!process_exe_matches_kill_target(
            r"C:\Windows\System32\svchost.exe",
            "notepad",
            "Notepad",
        ));
        assert!(!process_exe_matches_kill_target("", "notepad", "Notepad"));
    }

    #[test]
    fn process_identity_matches_kill_target_requires_matching_creation_time_and_exe() {
        assert!(process_identity_matches_kill_target(
            133_900_000_000_000_000,
            133_900_000_000_000_000,
            r"C:\Windows\System32\notepad.exe",
            "notepad",
            "Notepad",
        ));
        // Same exe name on a reused PID with a different creation timestamp must be rejected
        assert!(!process_identity_matches_kill_target(
            133_900_000_000_000_001,
            133_900_000_000_000_000,
            r"C:\Windows\System32\notepad.exe",
            "notepad",
            "Notepad",
        ));
        // Missing/zero creation time must be rejected
        assert!(!process_identity_matches_kill_target(
            0,
            0,
            r"C:\Windows\System32\notepad.exe",
            "notepad",
            "Notepad",
        ));
    }

    #[test]
    fn island_work_area_geometry_clamps_to_work_area_and_top_taskbar() {
        // Top-docked taskbar shifts work.top to 48 and shrinks height
        let work = RECT {
            left: 100,
            top: 48,
            right: 1100,
            bottom: 648,
        };
        let (scale, w_px, h_px, x, y) = island_work_area_geometry(work, 1.5, 1.0);
        assert!(scale > 0.0 && scale <= 1.5);
        assert_eq!(y, work.top);
        assert!(x >= work.left);
        assert!(x + w_px as i32 <= work.right);
        assert!(y + h_px as i32 <= work.bottom);
    }

    #[test]
    fn heavy_stats_sampling_gates_on_monitor_tab_or_island_stats_only() {
        assert!(!should_sample_heavy_stats(false, false, None));
        assert!(!should_sample_heavy_stats(false, true, Some(StatsTab::Storage)));
        assert!(should_sample_heavy_stats(false, true, Some(StatsTab::Monitor)));
        assert!(should_sample_heavy_stats(true, false, None));
        assert!(should_sample_heavy_stats(true, true, Some(StatsTab::Storage)));
    }

    #[test]
    fn power_event_unplug_clears_live_battery_fields_before_subsequent_basic_poll() {
        let mut bh = BatteryHealth {
            has_battery: true,
            percent: 82,
            ac_online: true,
            charging: true,
            rate_mw: Some(18_800),
            voltage_mv: Some(12_150),
            current_capacity_mwh: Some(39_770),
            ..Default::default()
        };

        // Unplugging flips ac_online & charging -> must clear stale charging live telemetry immediately
        apply_power_event_to_battery(&mut bh, PowerEvent::Unplugged(82));
        assert!(!bh.ac_online && !bh.charging);
        assert_eq!(bh.rate_mw, None);
        assert_eq!(bh.voltage_mv, None);
        assert_eq!(bh.current_capacity_mwh, None);

        // LowBattery while already discharging preserves discharging live readings
        bh.rate_mw = Some(-11_500);
        bh.voltage_mv = Some(11_200);
        bh.current_capacity_mwh = Some(9_200);
        apply_power_event_to_battery(&mut bh, PowerEvent::LowBattery(18));
        assert_eq!(bh.percent, 18);
        assert_eq!(bh.rate_mw, Some(-11_500));
        assert_eq!(bh.voltage_mv, Some(11_200));
        assert_eq!(bh.current_capacity_mwh, Some(9_200));

        // Plugging back in flips ac_online -> sets ac_online = true, charging = false
        // (waits for the real Windows snapshot to confirm active charging on charge-limited laptops)
        // and clears stale discharging telemetry
        apply_power_event_to_battery(&mut bh, PowerEvent::PluggedIn(86));
        assert_eq!(bh.percent, 86);
        assert!(bh.ac_online && !bh.charging);
        assert_eq!(bh.rate_mw, None);
        assert_eq!(bh.voltage_mv, None);
        assert_eq!(bh.current_capacity_mwh, None);
    }

    #[test]
    fn app_menu_popup_fits_200_dpi_720p_monitor_and_keeps_quit_reachable() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        let dpi_scale = 2.0_f32;
        let logical_w = APP_MENU_W as f32;
        let logical_h = crate::overlays::app_menu::compute_app_menu_card_height(4, true, true, true);
        assert_eq!(logical_h, 386.0);

        let (scale, mx, my, w_px, h_px) = compute_app_menu_popup_layout(
            logical_w,
            logical_h,
            mon,
            mon,
            DockPosition::Bottom,
            48.0,
            8.0,
            (640, 680),
            dpi_scale,
        );

        assert!(scale < dpi_scale, "200% DPI on 720px height must scale down to fit");
        assert!(mx >= mon.left && mx + w_px <= mon.right);
        assert!(my >= mon.top && my + h_px <= mon.bottom);
        let dock_clearance_px = ((48.0 + 8.0 + 12.0) * dpi_scale).round() as i32;
        assert!(
            my + h_px <= mon.bottom - dock_clearance_px,
            "menu bottom ({}) must clear Dock ({})",
            my + h_px,
            mon.bottom - dock_clearance_px
        );

        // Verify bottom Quit row physical pixel unpacks cleanly to logical Quit row [346..376]
        let quit_logical_center_y = logical_h - 20.0;
        let quit_phys_x = ((logical_w * 0.5) * scale).round() as i16 as u16 as usize;
        let quit_phys_y = (quit_logical_center_y * scale).round() as i16 as u16 as usize;
        assert!((quit_phys_y as i32) < h_px);
        let lp = LPARAM(((quit_phys_y << 16) | quit_phys_x) as isize);
        let (ux, uy) = unpack_xy_with_scale(lp, scale);
        assert!((ux - logical_w * 0.5).abs() <= 1.5);
        assert!((uy - quit_logical_center_y).abs() <= 1.5);
    }

    #[test]
    fn start_pin_toggle_failure_rolls_back_config_and_catalog_under_temp_dir() {
        let root = std::env::temp_dir().join(format!(
            "chalzdock_start_pin_fail_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let unwritable_dir = root.join("blocked_config_dir");
        std::fs::create_dir_all(&unwritable_dir).unwrap();

        let item = DockAppItem {
            id: "pin:tool_a".into(),
            name: "Tool".into(),
            launch_target: r"C:\ToolsA\Tool.exe".into(),
            exe_path: r"C:\ToolsA\Tool.exe".into(),
            package_family: None,
            is_pinned: false,
            is_running: true,
            is_active: false,
            hwnds: Vec::new(),
            window_titles: Vec::new(),
            icon: None,
        };
        let mut cfg = AppConfig::default();
        let catalog = AppCatalog::default();
        assert!(!catalog.is_start_pinned(&item));

        // Failing persistence must return Err and leave both cfg and catalog untouched
        let err = apply_start_pin_toggle_with_saver(&mut cfg, &catalog, &item, |c| {
            c.try_save_to(&unwritable_dir)
        });
        assert!(err.is_err());
        assert!(cfg.start_pinned_apps.is_empty());
        assert!(cfg.start_unpinned_apps.is_empty());
        assert!(!catalog.is_start_pinned(&item));

        // Writable temp path succeeds, updates cfg + catalog, and uses ChalzDock Start copy
        let good_cfg_path = root.join("config.json");
        let (pinned, title, _body) =
            apply_start_pin_toggle_with_saver(&mut cfg, &catalog, &item, |c| {
                c.try_save_to(&good_cfg_path)
            })
            .unwrap();
        assert!(pinned);
        assert_eq!(title, "Pinned to ChalzDock Start");
        assert!(catalog.is_start_pinned(&item));
        assert_eq!(cfg.start_pinned_apps.len(), 1);
        assert!(good_cfg_path.is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cursor_anchored_app_menu_clamps_corners_and_fits_200_dpi_720p() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        let logical_w = APP_MENU_W as f32;
        let logical_h = crate::overlays::app_menu::compute_app_menu_card_height(4, true, true, true);

        // 200% DPI on 720p must scale down to fit inside mon_work with 8px pad
        let (scale, mx, my, w_px, h_px) = compute_app_menu_popup_layout_at_point(
            logical_w,
            logical_h,
            mon,
            (1270, 710),
            2.0,
        );
        assert!(scale < 2.0, "200% DPI on 720p must scale down to fit");
        assert!(mx >= mon.left + 8 && mx + w_px <= mon.right - 8);
        assert!(my >= mon.top + 8 && my + h_px <= mon.bottom - 8);

        // Normal 1080p 100% DPI: opens down-right near center, flips inward at bottom-right corner
        let mon_fhd = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let (s_mid, x_mid, y_mid, w_mid, h_mid) = compute_app_menu_popup_layout_at_point(
            logical_w,
            logical_h,
            mon_fhd,
            (500, 300),
            1.0,
        );
        assert_eq!(s_mid, 1.0);
        assert_eq!((x_mid, y_mid), (500, 300));
        assert!(x_mid + w_mid <= mon_fhd.right - 8);
        assert!(y_mid + h_mid <= mon_fhd.bottom - 8);

        let (_s_br, x_br, y_br, w_br, h_br) = compute_app_menu_popup_layout_at_point(
            logical_w,
            logical_h,
            mon_fhd,
            (1910, 1030),
            1.0,
        );
        assert!(x_br >= mon_fhd.left + 8 && x_br + w_br <= mon_fhd.right - 8);
        assert!(y_br >= mon_fhd.top + 8 && y_br + h_br <= mon_fhd.bottom - 8);
        assert!(x_br < 1910 - w_br / 2, "must flip left when right-clicking near right edge");
        assert!(y_br < 1030 - h_br / 2, "must flip up when right-clicking near bottom edge");
    }

    #[test]
    fn menu_item_fallback_pins_unpinned_non_running_spotlight_or_start_app_to_start_and_dock() {
        let root = std::env::temp_dir().join(format!(
            "chalzdock_menu_fallback_pin_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let dock_items: Vec<DockAppItem> = Vec::new();
        let catalog = AppCatalog::default();
        let menu_item = build_context_menu_item(
            &dock_items,
            &catalog,
            r"C:\Apps\Obsidian\Obsidian.exe",
            "Obsidian",
        );
        assert!(!menu_item.is_pinned);
        assert!(!menu_item.is_running);
        assert!(menu_item.id.starts_with("menu:"));

        // Not present in dock_items -> fallback resolves active_menu_item cleanly
        assert!(dock_items.iter().all(|it| it.id != menu_item.id));
        let resolved = resolve_app_menu_item(&dock_items, Some(&menu_item), &menu_item.id)
            .expect("must resolve active menu item when absent from dock_items");
        assert_eq!(resolved.name, "Obsidian");
        assert_eq!(resolved.launch_target, r"C:\Apps\Obsidian\Obsidian.exe");
        assert_eq!(resolved.exe_path, r"c:\apps\obsidian\obsidian.exe");

        // Mismatched id returns None
        assert!(resolve_app_menu_item(&dock_items, Some(&menu_item), "menu:other").is_none());

        // Pin to ChalzDock Start via fallback item
        let mut cfg = AppConfig::default();
        let cfg_path = root.join("config.json");
        let (start_pinned, start_title, _) =
            apply_start_pin_toggle_with_saver(&mut cfg, &catalog, &resolved, |c| {
                c.try_save_to(&cfg_path)
            })
            .expect("start pin should save");
        assert!(start_pinned);
        assert_eq!(start_title, "Pinned to ChalzDock Start");
        assert!(catalog.is_start_pinned(&resolved));

        // Pin to Dock via fallback item: failure rolls back pinned_apps
        let mut pinned_apps: Vec<DockAppItem> = Vec::new();
        let err = apply_dock_pin_toggle_with_saver(&mut pinned_apps, &resolved, |_| {
            Err(std::io::Error::other("disk full"))
        });
        assert!(err.is_err());
        assert!(pinned_apps.is_empty(), "failed dock pin save must roll back");

        // Succeeding Dock pin save commits and marks pinned with target-scoped ID
        let (dock_pinned, dock_title, _) =
            apply_dock_pin_toggle_with_saver(&mut pinned_apps, &resolved, |_| Ok(()))
                .expect("dock pin should succeed")
                .expect("first pin must mutate pinned_apps");
        assert!(dock_pinned);
        assert_eq!(dock_title, "Pinned to Dock");
        assert_eq!(pinned_apps.len(), 1);
        assert_eq!(
            pinned_apps[0].id,
            r"pin:target:c:\apps\obsidian\obsidian.exe"
        );
        assert!(pinned_apps[0].is_pinned);

        // Duplicate pin attempt returns Ok(None) and does NOT invoke saver
        let mut saver_called = false;
        let dup = apply_dock_pin_toggle_with_saver(&mut pinned_apps, &resolved, |_| {
            saver_called = true;
            Ok(())
        })
        .expect("duplicate check must not error");
        assert!(dup.is_none(), "duplicate pin must not report false success");
        assert!(!saver_called, "duplicate pin must not rewrite pinned.json");

        // Once in dock_items, build_context_menu_item reuses the live pinned/running item
        let live_match = build_context_menu_item(
            &pinned_apps,
            &catalog,
            r"C:\Apps\Obsidian\Obsidian.exe",
            "Obsidian",
        );
        assert_eq!(live_match.id, r"pin:target:c:\apps\obsidian\obsidian.exe");
        assert!(live_match.is_pinned);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shared_executable_shortcuts_preserve_selected_target_and_pin_independently() {
        use windows::core::Interface;
        use windows::Win32::System::Com::IPersistFile;
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

        let root = std::env::temp_dir().join(format!(
            "chalzdock_shared_lnk_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let shared_exe = root.join("Update.exe");
        std::fs::write(&shared_exe, b"MZ").unwrap();

        let make_lnk = |lnk_path: &Path, args: &str| {
            let com_ok =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                let target_w = wide_null(&shared_exe.to_string_lossy());
                link.SetPath(PCWSTR(target_w.as_ptr())).unwrap();
                let args_w = wide_null(args);
                link.SetArguments(PCWSTR(args_w.as_ptr())).unwrap();
                let pf: IPersistFile = link.cast().unwrap();
                let lnk_w = wide_null(&lnk_path.to_string_lossy());
                pf.Save(PCWSTR(lnk_w.as_ptr()), true).unwrap();
            }
            if com_ok {
                unsafe { CoUninitialize() };
            }
        };

        let lnk_a = root.join("ProfileA.lnk");
        let lnk_b = root.join("ProfileB.lnk");
        make_lnk(&lnk_a, "--processStart AppA.exe");
        make_lnk(&lnk_b, "--processStart AppB.exe");
        let lnk_a_str = lnk_a.to_string_lossy().to_string();
        let lnk_b_str = lnk_b.to_string_lossy().to_string();

        let catalog = AppCatalog::default();
        let mut pinned_apps: Vec<DockAppItem> = Vec::new();

        // Pin shortcut A (same name "Profile" and same Update.exe target as B)
        let item_a = build_context_menu_item(&pinned_apps, &catalog, &lnk_a_str, "Profile");
        assert_eq!(item_a.launch_target, lnk_a_str);
        assert!(
            apply_dock_pin_toggle_with_saver(&mut pinned_apps, &item_a, |_| Ok(()))
                .unwrap()
                .is_some()
        );
        assert_eq!(pinned_apps.len(), 1);

        // Right-clicking shortcut B must NOT inherit shortcut A's launch_target or pin state
        let item_b = build_context_menu_item(&pinned_apps, &catalog, &lnk_b_str, "Profile");
        assert!(!item_b.is_pinned);
        assert_eq!(item_b.launch_target, lnk_b_str);
        assert_ne!(item_b.id, pinned_apps[0].id);
        let elev_b = crate::shell::windows::resolve_elevation_target(&item_b)
            .expect("shortcut B elevation must resolve");
        assert_eq!(elev_b.arguments.as_deref(), Some("--processStart AppB.exe"));

        // Pinning shortcut B with identical name & shared exe succeeds independently
        let pin_b = apply_dock_pin_toggle_with_saver(&mut pinned_apps, &item_b, |_| Ok(()))
            .unwrap();
        assert!(pin_b.is_some(), "second distinct shortcut must pin independently");
        assert_eq!(pinned_apps.len(), 2);
        assert_ne!(pinned_apps[0].id, pinned_apps[1].id);
        assert!(pinned_apps[0].launch_target.eq_ignore_ascii_case(&lnk_a_str));
        assert!(pinned_apps[1].launch_target.eq_ignore_ascii_case(&lnk_b_str));

        // Duplicate pin of shortcut B returns None (no false success)
        let dup_b = apply_dock_pin_toggle_with_saver(&mut pinned_apps, &item_b, |_| Ok(()))
            .unwrap();
        assert!(dup_b.is_none());
        assert_eq!(pinned_apps.len(), 2);

        // Right-clicking shortcut A still matches pinned shortcut A exactly
        let match_a = build_context_menu_item(&pinned_apps, &catalog, &lnk_a_str, "Profile");
        assert!(match_a.is_pinned);
        assert!(match_a.launch_target.eq_ignore_ascii_case(&lnk_a_str));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn early_app_menu_deactivate_defers_then_closes_only_when_foreground_moved_away() {
        // Early deactivate (< 260ms) is deferred rather than dropped forever
        assert_eq!(
            classify_app_menu_deactivate(Duration::from_millis(80), false),
            AppMenuDeactivateAction::DeferPending
        );
        assert_eq!(
            classify_app_menu_deactivate(Duration::from_millis(80), true),
            AppMenuDeactivateAction::DeferPending
        );
        assert!(!should_close_pending_app_menu_deactivate(
            Duration::from_millis(259),
            false
        ));

        // Once grace window elapses, stays open if foreground returned to menu
        assert_eq!(
            classify_app_menu_deactivate(Duration::from_millis(260), true),
            AppMenuDeactivateAction::KeepOpen
        );
        assert!(!should_close_pending_app_menu_deactivate(
            Duration::from_millis(260),
            true
        ));

        // Closes cleanly once grace window elapses and foreground is elsewhere
        assert_eq!(
            classify_app_menu_deactivate(Duration::from_millis(260), false),
            AppMenuDeactivateAction::CloseNow
        );
        assert!(should_close_pending_app_menu_deactivate(
            Duration::from_millis(260),
            false
        ));
    }

    #[test]
    fn hidden_alerts_toast_effect_guards_stale_open_and_preserves_intentional_dismiss() {
        let notif_a = SystemNotification {
            id: 201,
            event_id: 1,
            app_name: "Discord".into(),
            title: "Alice".into(),
            body: "Hi".into(),
            avatar_bgra: None,
            received_unix: 100,
        };
        let notif_b = SystemNotification {
            id: 202,
            event_id: 2,
            app_name: "Slack".into(),
            title: "Bob".into(),
            body: "Update".into(),
            avatar_bgra: None,
            received_unix: 101,
        };

        let mut badges = DockBadgeTracker::default();
        assert!(badges.on_notification(notif_a.id, &notif_a.app_name));
        assert!(badges.on_notification(notif_b.id, &notif_b.app_name));

        let mut pending = VecDeque::new();
        pending.push_back(notif_b.clone());
        let mut resume_pending = true;
        let mut active = Some(notif_a.clone());

        // 1. Stale OpenNotificationsFromToast after Alerts hidden -> completely ignored
        let stale = apply_island_toast_effect(
            &IslandAction::OpenNotificationsFromToast,
            false,
            &mut pending,
            &mut resume_pending,
            &mut active,
            &mut badges,
        );
        assert_eq!(stale, ToastActionEffect::Ignored);
        assert_eq!(pending.len(), 1, "pending queue must not be cleared when Alerts hidden");
        assert!(resume_pending);
        assert!(active.is_some(), "stale ignored action must not consume active_notif");
        assert_eq!(badges.counts().get("discord"), Some(&1));
        assert_eq!(badges.counts().get("slack"), Some(&1));

        // 2. Intentional DismissToast while Alerts hidden -> dismisses only active toast badge,
        // preserving pending queue and unrelated Slack badge
        let dismissed = apply_island_toast_effect(
            &IslandAction::DismissToast,
            false,
            &mut pending,
            &mut resume_pending,
            &mut active,
            &mut badges,
        );
        assert_eq!(
            dismissed,
            ToastActionEffect::Dismissed {
                badges_changed: true
            }
        );
        assert!(active.is_none());
        assert_eq!(pending.len(), 1, "intentional dismiss must preserve pending queue");
        assert!(resume_pending);
        assert_eq!(badges.counts().get("discord"), None);
        assert_eq!(badges.counts().get("slack"), Some(&1));

        // 3. When Alerts IS visible, OpenNotificationsFromToast clears queue and active badge
        active = Some(notif_b.clone());
        let opened = apply_island_toast_effect(
            &IslandAction::OpenNotificationsFromToast,
            true,
            &mut pending,
            &mut resume_pending,
            &mut active,
            &mut badges,
        );
        assert_eq!(
            opened,
            ToastActionEffect::OpenedAlerts {
                badges_changed: true
            }
        );
        assert!(pending.is_empty());
        assert!(!resume_pending);
        assert!(active.is_none());
        assert!(badges.counts().is_empty());
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum FakeTxEvent {
        StartWinKeyHook,
        SyncWinKeyHook { keep_alive: bool },
        RegisterSpotlight(SpotlightHotkey),
        UnregisterSpotlight(SpotlightHotkey),
        SaveConfig {
            ok: bool,
            spotlight: SpotlightHotkey,
            screen_time: bool,
        },
        ApplyCommitted {
            screen_time: bool,
            catalog_rebuilt: bool,
            awake_reset: bool,
            ai_blur_reset: bool,
            global_shortcuts: bool,
        },
        Feedback(SettingsFeedback),
        ReconcileUiAfterAbort,
    }

    struct FakeSettingsBackend {
        os_hotkeys: Vec<SpotlightHotkey>,
        unavailable_hotkeys: Vec<SpotlightHotkey>,
        win_key_hook_alive: bool,
        win_key_hook_start_ok: bool,
        save_ok: bool,
        screen_time_runtime: bool,
        catalog_pins: Vec<config::StartPinnedApp>,
        awake_active: bool,
        ai_blur_enabled: bool,
        global_shortcuts_runtime: bool,
        events: Vec<FakeTxEvent>,
    }

    impl FakeSettingsBackend {
        fn new(initial_hotkey: Option<SpotlightHotkey>) -> Self {
            let mut os_hotkeys = Vec::new();
            if let Some(hk) = initial_hotkey {
                os_hotkeys.push(hk);
            }
            Self {
                os_hotkeys,
                unavailable_hotkeys: Vec::new(),
                win_key_hook_alive: true,
                win_key_hook_start_ok: true,
                save_ok: true,
                screen_time_runtime: true,
                catalog_pins: Vec::new(),
                awake_active: false,
                ai_blur_enabled: true,
                global_shortcuts_runtime: true,
                events: Vec::new(),
            }
        }
    }

    impl SettingsTxBackend for FakeSettingsBackend {
        fn is_win_key_hook_alive(&mut self) -> bool {
            self.win_key_hook_alive
        }
        fn start_win_key_hook(&mut self, _next_cfg: &AppConfig) -> bool {
            self.events.push(FakeTxEvent::StartWinKeyHook);
            if self.win_key_hook_start_ok {
                self.win_key_hook_alive = true;
                true
            } else {
                false
            }
        }
        fn sync_win_key_hook(&mut self, active_cfg: &AppConfig) {
            let keep = should_keep_win_key_hook(active_cfg);
            if !keep {
                self.win_key_hook_alive = false;
            }
            self.events
                .push(FakeTxEvent::SyncWinKeyHook { keep_alive: keep });
        }
        fn register_spotlight_hotkey(&mut self, hk: SpotlightHotkey) -> bool {
            self.events.push(FakeTxEvent::RegisterSpotlight(hk));
            if self.unavailable_hotkeys.contains(&hk) {
                false
            } else {
                if !self.os_hotkeys.contains(&hk) {
                    self.os_hotkeys.push(hk);
                }
                true
            }
        }
        fn unregister_spotlight_hotkey(&mut self, hk: SpotlightHotkey) {
            self.events.push(FakeTxEvent::UnregisterSpotlight(hk));
            self.os_hotkeys.retain(|k| *k != hk);
        }
        fn save_config(&mut self, next_cfg: &AppConfig) -> std::io::Result<()> {
            self.events.push(FakeTxEvent::SaveConfig {
                ok: self.save_ok,
                spotlight: next_cfg.spotlight_hotkey,
                screen_time: next_cfg.screen_time_enabled,
            });
            if self.save_ok {
                Ok(())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected save failure",
                ))
            }
        }
        fn apply_committed_effects(
            &mut self,
            action: &SettingsAction,
            prev_cfg: &AppConfig,
            cfg: &AppConfig,
        ) {
            if cfg.screen_time_enabled != prev_cfg.screen_time_enabled
                || matches!(action, SettingsAction::ResetDefaults)
            {
                self.screen_time_runtime = cfg.screen_time_enabled;
            }
            let is_reset = matches!(action, SettingsAction::ResetDefaults);
            if is_reset {
                self.catalog_pins = cfg.start_pinned_apps.clone();
                self.awake_active = false;
                self.ai_blur_enabled = true;
            }
            if matches!(
                action,
                SettingsAction::SetGlobalShortcuts(_) | SettingsAction::ResetDefaults
            ) {
                self.global_shortcuts_runtime = cfg.global_shortcuts_enabled;
            }
            self.events.push(FakeTxEvent::ApplyCommitted {
                screen_time: self.screen_time_runtime,
                catalog_rebuilt: is_reset,
                awake_reset: is_reset,
                ai_blur_reset: is_reset,
                global_shortcuts: self.global_shortcuts_runtime,
            });
        }
        fn emit_feedback(&mut self, feedback: SettingsFeedback, _active_cfg: &AppConfig) {
            self.events.push(FakeTxEvent::Feedback(feedback));
        }
        fn reconcile_ui_after_abort(&mut self, _active_cfg: &AppConfig) {
            self.events.push(FakeTxEvent::ReconcileUiAfterAbort);
        }
    }

    #[test]
    fn settings_transaction_defers_screen_time_and_handles_spotlight_registered_and_unregistered_paths()
    {
        // 1. ToggleScreenTime: injected save failure must NOT mutate runtime screen_time
        let mut cfg = AppConfig::default();
        let mut reg = Some(SpotlightHotkey::AltSpace);
        let mut backend = FakeSettingsBackend::new(reg);
        backend.save_ok = false;

        let out = execute_settings_transaction(
            &SettingsAction::ToggleScreenTime,
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert!(cfg.screen_time_enabled);
        assert!(backend.screen_time_runtime);
        assert_eq!(
            backend.events,
            vec![
                FakeTxEvent::SaveConfig {
                    ok: false,
                    spotlight: SpotlightHotkey::AltSpace,
                    screen_time: false,
                },
                FakeTxEvent::Feedback(SettingsFeedback::SaveFailed),
                FakeTxEvent::ReconcileUiAfterAbort,
            ]
        );
        assert_eq!(
            settings_feedback_message(SettingsFeedback::SaveFailed),
            (
                "Could Not Save Settings",
                "Settings could not be written to disk."
            )
        );

        // Save success runs screen_time change strictly AFTER save_config
        backend.events.clear();
        backend.save_ok = true;
        let out_ok = execute_settings_transaction(
            &SettingsAction::ToggleScreenTime,
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(out_ok, SettingsTxOutcome::Committed { .. }));
        assert!(!cfg.screen_time_enabled);
        assert!(!backend.screen_time_runtime);
        assert!(matches!(
            backend.events.as_slice(),
            [
                FakeTxEvent::SaveConfig { ok: true, screen_time: false, .. },
                FakeTxEvent::ApplyCommitted { screen_time: false, .. },
            ]
        ));

        // 2. Spotlight REGISTERED path: reserve new before releasing old; on save failure
        // release ONLY new and keep old registered!
        let mut cfg = AppConfig::default();
        let mut reg = Some(SpotlightHotkey::AltSpace);
        let mut backend = FakeSettingsBackend::new(reg);
        backend.save_ok = false;
        let out_fail = execute_settings_transaction(
            &SettingsAction::SetSpotlightHotkey(SpotlightHotkey::CtrlSpace),
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out_fail,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert_eq!(cfg.spotlight_hotkey, SpotlightHotkey::AltSpace);
        assert_eq!(reg, Some(SpotlightHotkey::AltSpace));
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::AltSpace));
        assert!(!backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));
        assert_eq!(
            backend.events,
            vec![
                FakeTxEvent::RegisterSpotlight(SpotlightHotkey::CtrlSpace),
                FakeTxEvent::SaveConfig {
                    ok: false,
                    spotlight: SpotlightHotkey::CtrlSpace,
                    screen_time: true,
                },
                FakeTxEvent::UnregisterSpotlight(SpotlightHotkey::CtrlSpace),
                FakeTxEvent::Feedback(SettingsFeedback::SaveFailed),
                FakeTxEvent::ReconcileUiAfterAbort,
            ]
        );

        // Registered path save success: Reserve(Ctrl) -> Save -> Unregister(Alt)
        backend.events.clear();
        backend.save_ok = true;
        let out_switch = execute_settings_transaction(
            &SettingsAction::SetSpotlightHotkey(SpotlightHotkey::CtrlSpace),
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(out_switch, SettingsTxOutcome::Committed { .. }));
        assert_eq!(cfg.spotlight_hotkey, SpotlightHotkey::CtrlSpace);
        assert_eq!(reg, Some(SpotlightHotkey::CtrlSpace));
        assert!(!backend.os_hotkeys.contains(&SpotlightHotkey::AltSpace));
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));
        assert_eq!(
            &backend.events[..3],
            &[
                FakeTxEvent::RegisterSpotlight(SpotlightHotkey::CtrlSpace),
                FakeTxEvent::SaveConfig {
                    ok: true,
                    spotlight: SpotlightHotkey::CtrlSpace,
                    screen_time: true,
                },
                FakeTxEvent::UnregisterSpotlight(SpotlightHotkey::AltSpace),
            ]
        );

        // Same-key when already registered & matching config -> NoOp (zero OS or save calls)
        backend.events.clear();
        backend.save_ok = false;
        assert!(matches!(
            execute_settings_transaction(
                &SettingsAction::SetSpotlightHotkey(SpotlightHotkey::CtrlSpace),
                &mut cfg,
                &mut reg,
                &mut backend,
            ),
            SettingsTxOutcome::NoOp
        ));
        assert!(backend.events.is_empty());
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));

        // Same-key when registered == Some(CtrlSpace) but cfg drifted to AltSpace + save fails:
        // must NOT unregister CtrlSpace!
        cfg.spotlight_hotkey = SpotlightHotkey::AltSpace;
        backend.events.clear();
        let out_drift = execute_settings_transaction(
            &SettingsAction::SetSpotlightHotkey(SpotlightHotkey::CtrlSpace),
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out_drift,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert_eq!(cfg.spotlight_hotkey, SpotlightHotkey::AltSpace);
        assert_eq!(reg, Some(SpotlightHotkey::CtrlSpace));
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));
        assert!(!backend
            .events
            .iter()
            .any(|e| matches!(e, FakeTxEvent::RegisterSpotlight(_) | FakeTxEvent::UnregisterSpotlight(_))));

        // Unavailable target on registered path: old stays registered, no save attempted
        cfg.spotlight_hotkey = SpotlightHotkey::CtrlSpace;
        backend.unavailable_hotkeys.push(SpotlightHotkey::AltSpace);
        backend.save_ok = true;
        backend.events.clear();
        let out_unavail = execute_settings_transaction(
            &SettingsAction::SetSpotlightHotkey(SpotlightHotkey::AltSpace),
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out_unavail,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::ShortcutUnavailable(SpotlightHotkey::AltSpace)
            }
        ));
        assert_eq!(cfg.spotlight_hotkey, SpotlightHotkey::CtrlSpace);
        assert_eq!(reg, Some(SpotlightHotkey::CtrlSpace));
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));
        assert_eq!(
            settings_feedback_message(SettingsFeedback::ShortcutUnavailable(
                SpotlightHotkey::AltSpace
            )),
            ("Shortcut unavailable", "Another app is already using Alt+Space")
        );
        assert!(!backend
            .events
            .iter()
            .any(|e| matches!(e, FakeTxEvent::SaveConfig { .. } | FakeTxEvent::UnregisterSpotlight(_))));

        // 3. Spotlight UNREGISTERED (None) path: save failure releases newly reserved key,
        // keeps registered == None; save success acquires key without any unregister.
        let mut cfg = AppConfig::default(); // AltSpace
        let mut reg: Option<SpotlightHotkey> = None;
        let mut backend = FakeSettingsBackend::new(None);
        backend.save_ok = false;

        let out_none_fail = execute_settings_transaction(
            &SettingsAction::SetSpotlightHotkey(SpotlightHotkey::AltSpace),
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out_none_fail,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert_eq!(reg, None);
        assert!(backend.os_hotkeys.is_empty());
        assert_eq!(
            backend.events,
            vec![
                FakeTxEvent::RegisterSpotlight(SpotlightHotkey::AltSpace),
                FakeTxEvent::SaveConfig {
                    ok: false,
                    spotlight: SpotlightHotkey::AltSpace,
                    screen_time: true,
                },
                FakeTxEvent::UnregisterSpotlight(SpotlightHotkey::AltSpace),
                FakeTxEvent::Feedback(SettingsFeedback::SaveFailed),
                FakeTxEvent::ReconcileUiAfterAbort,
            ]
        );

        backend.events.clear();
        backend.save_ok = true;
        let out_none_ok = execute_settings_transaction(
            &SettingsAction::SetSpotlightHotkey(SpotlightHotkey::CtrlSpace),
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(out_none_ok, SettingsTxOutcome::Committed { .. }));
        assert_eq!(cfg.spotlight_hotkey, SpotlightHotkey::CtrlSpace);
        assert_eq!(reg, Some(SpotlightHotkey::CtrlSpace));
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));
        assert!(!backend
            .events
            .iter()
            .any(|e| matches!(e, FakeTxEvent::UnregisterSpotlight(_))));
    }

    #[test]
    fn reset_defaults_and_win_hook_save_failure_stay_consistent_with_runtime_and_catalog() {
        // 1. ResetDefaults (registered CtrlSpace) + save failure:
        // reserves AltSpace, fails save, unregisters ONLY AltSpace, keeps CtrlSpace,
        // keeps cfg/screen_time/catalog/awake/ai_blur/global_shortcuts untouched!
        let custom_pin = config::StartPinnedApp {
            id: "pin:custom".into(),
            name: "Custom".into(),
            target: r"C:\Custom.exe".into(),
        };
        let mut cfg = AppConfig {
            spotlight_hotkey: SpotlightHotkey::CtrlSpace,
            screen_time_enabled: false,
            global_shortcuts_enabled: false,
            start_pinned_apps: vec![custom_pin.clone()],
            ..AppConfig::default()
        };
        let mut reg = Some(SpotlightHotkey::CtrlSpace);
        let mut backend = FakeSettingsBackend::new(reg);
        backend.screen_time_runtime = false;
        backend.catalog_pins = vec![custom_pin.clone()];
        backend.awake_active = true;
        backend.ai_blur_enabled = false;
        backend.global_shortcuts_runtime = false;
        backend.save_ok = false;

        let out_reset_fail = execute_settings_transaction(
            &SettingsAction::ResetDefaults,
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out_reset_fail,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert_eq!(cfg.spotlight_hotkey, SpotlightHotkey::CtrlSpace);
        assert!(!cfg.screen_time_enabled);
        assert_eq!(cfg.start_pinned_apps, vec![custom_pin.clone()]);
        assert_eq!(reg, Some(SpotlightHotkey::CtrlSpace));
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));
        assert!(!backend.os_hotkeys.contains(&SpotlightHotkey::AltSpace));
        // Zero durable/runtime side effects ran!
        assert!(!backend.screen_time_runtime);
        assert_eq!(backend.catalog_pins, vec![custom_pin]);
        assert!(backend.awake_active);
        assert!(!backend.ai_blur_enabled);
        assert!(!backend.global_shortcuts_runtime);
        assert!(!backend
            .events
            .iter()
            .any(|e| matches!(e, FakeTxEvent::ApplyCommitted { .. })));

        // 2. ResetDefaults when AltSpace is unavailable + save FAILS:
        // emits ONLY SaveFailed (never misleading ShortcutUnavailable)
        backend.events.clear();
        backend.unavailable_hotkeys.push(SpotlightHotkey::AltSpace);
        let out_reset_unavail_fail = execute_settings_transaction(
            &SettingsAction::ResetDefaults,
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out_reset_unavail_fail,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert_eq!(
            backend
                .events
                .iter()
                .filter(|e| matches!(e, FakeTxEvent::Feedback(_)))
                .cloned()
                .collect::<Vec<_>>(),
            vec![FakeTxEvent::Feedback(SettingsFeedback::SaveFailed)]
        );

        // 3. ResetDefaults when AltSpace is unavailable + save SUCCEEDS:
        // keeps CtrlSpace registered & in cfg, applies all other resets + emits ShortcutUnavailable(AltSpace)
        backend.events.clear();
        backend.save_ok = true;
        let out_reset_unavail_ok = execute_settings_transaction(
            &SettingsAction::ResetDefaults,
            &mut cfg,
            &mut reg,
            &mut backend,
        );
        assert!(matches!(
            out_reset_unavail_ok,
            SettingsTxOutcome::Committed { .. }
        ));
        assert_eq!(cfg.spotlight_hotkey, SpotlightHotkey::CtrlSpace);
        assert!(cfg.screen_time_enabled);
        assert!(cfg.start_pinned_apps.is_empty());
        assert_eq!(reg, Some(SpotlightHotkey::CtrlSpace));
        assert!(backend.os_hotkeys.contains(&SpotlightHotkey::CtrlSpace));
        assert!(backend.screen_time_runtime);
        assert!(backend.catalog_pins.is_empty());
        assert!(!backend.awake_active);
        assert!(backend.ai_blur_enabled);
        assert!(backend.global_shortcuts_runtime);
        assert_eq!(
            backend.events.last(),
            Some(&FakeTxEvent::Feedback(
                SettingsFeedback::ShortcutUnavailable(SpotlightHotkey::AltSpace)
            ))
        );

        // 4. ResetDefaults on UNREGISTERED (None) path + save failure -> releases newly reserved AltSpace
        let mut cfg_none = AppConfig {
            spotlight_hotkey: SpotlightHotkey::CtrlSpace,
            ..AppConfig::default()
        };
        let mut reg_none: Option<SpotlightHotkey> = None;
        let mut backend_none = FakeSettingsBackend::new(None);
        backend_none.save_ok = false;
        let out_none = execute_settings_transaction(
            &SettingsAction::ResetDefaults,
            &mut cfg_none,
            &mut reg_none,
            &mut backend_none,
        );
        assert!(matches!(
            out_none,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert_eq!(reg_none, None);
        assert!(backend_none.os_hotkeys.is_empty());
        assert_eq!(cfg_none.spotlight_hotkey, SpotlightHotkey::CtrlSpace);

        // 5. ResetDefaults when ALREADY on default AltSpace + save failure -> never unregisters AltSpace
        let mut cfg_same = AppConfig {
            dock_height: 60.0,
            ..AppConfig::default()
        };
        let mut reg_same = Some(SpotlightHotkey::AltSpace);
        let mut backend_same = FakeSettingsBackend::new(reg_same);
        backend_same.save_ok = false;
        let out_same = execute_settings_transaction(
            &SettingsAction::ResetDefaults,
            &mut cfg_same,
            &mut reg_same,
            &mut backend_same,
        );
        assert!(matches!(
            out_same,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert_eq!(reg_same, Some(SpotlightHotkey::AltSpace));
        assert!(backend_same.os_hotkeys.contains(&SpotlightHotkey::AltSpace));
        assert!(!backend_same
            .events
            .iter()
            .any(|e| matches!(e, FakeTxEvent::RegisterSpotlight(_) | FakeTxEvent::UnregisterSpotlight(_))));

        // 6. ToggleInterceptWinKey when hook starts fresh and save FAILS -> rolls back & drops hook
        let mut cfg_hook = AppConfig {
            intercept_win_key: false,
            intercept_win_r: false,
            intercept_win_a: false,
            block_win_key_in_fullscreen: false,
            alt_tab_3d_enabled: false,
            ..AppConfig::default()
        };
        let mut reg_hook = Some(SpotlightHotkey::AltSpace);
        let mut backend_hook = FakeSettingsBackend::new(reg_hook);
        backend_hook.win_key_hook_alive = false;
        backend_hook.save_ok = false;
        let out_hook = execute_settings_transaction(
            &SettingsAction::ToggleInterceptWinKey,
            &mut cfg_hook,
            &mut reg_hook,
            &mut backend_hook,
        );
        assert!(matches!(
            out_hook,
            SettingsTxOutcome::Aborted {
                feedback: SettingsFeedback::SaveFailed
            }
        ));
        assert!(!cfg_hook.intercept_win_key);
        assert!(!backend_hook.win_key_hook_alive);
        assert_eq!(
            backend_hook.events,
            vec![
                FakeTxEvent::StartWinKeyHook,
                FakeTxEvent::SaveConfig {
                    ok: false,
                    spotlight: SpotlightHotkey::AltSpace,
                    screen_time: true,
                },
                FakeTxEvent::SyncWinKeyHook { keep_alive: false },
                FakeTxEvent::Feedback(SettingsFeedback::SaveFailed),
                FakeTxEvent::ReconcileUiAfterAbort,
            ]
        );
    }

    #[test]
    fn dock_items_signature_detects_delayed_icon_recovery() {
        let mut item = DockAppItem {
            id: "run:aumid:windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel".into(),
            name: "Settings".into(),
            launch_target: "shell:AppsFolder\\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel".into(),
            exe_path: r"c:\windows\immersivecontrolpanel\systemsettings.exe".into(),
            package_family: Some("windows.immersivecontrolpanel_cw5n1h2txyewy".into()),
            is_pinned: false,
            is_running: true,
            is_active: true,
            hwnds: vec![HWND(0x1234 as *mut std::ffi::c_void)],
            window_titles: vec![(HWND(0x1234 as *mut std::ffi::c_void), "Settings".into())],
            icon: None,
        };
        let sig_before = dock_items_signature(&[item.clone()]);
        item.icon = Some(RawIcon {
            width: 1,
            height: 1,
            bgra: vec![255, 255, 255, 255],
        });
        let sig_after = dock_items_signature(&[item]);
        assert_ne!(sig_before, sig_after);
    }
}
