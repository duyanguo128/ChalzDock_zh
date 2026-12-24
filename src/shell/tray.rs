use crate::shell::icons::{extract_icon, RawIcon};
use crate::shell::taskbar::find_explorer_shell_tray_wnd;
use crate::shell::windows::launch_target;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, LazyLock, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::{w, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_BINARY, REG_DWORD, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetThreadId, IsWow64Process, OpenProcess, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, PROCESS_VM_OPERATION, PROCESS_VM_READ,
};
use windows::Win32::UI::Shell::{
    SHGetKnownFolderPath, KF_FLAG_DEFAULT, NIF_GUID, NIF_MESSAGE, NIF_STATE, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIS_HIDDEN, NOTIFYICON_VERSION_4, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW, FindWindowW, GetCursorPos,
    GetMessageW, GetPropW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassW, RegisterWindowMessageW,
    RemovePropW, SendMessageTimeoutW, SetForegroundWindow, SetPropW, SetTimer, SetWindowPos,
    ShowWindow, UnregisterClassW, HWND_BROADCAST, HWND_TOPMOST, MSG, MSGFLT_ALLOW,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE, WM_CLOSE,
    WM_COMMAND, WM_CONTEXTMENU, WM_COPYDATA, WM_DESTROY, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_TIMER, WM_USER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTrayTarget {
    pub hwnd: isize,
    pub u_id: u32,
    pub callback_msg: u32,
    pub version: u32,
}

impl NativeTrayTarget {
    fn is_valid_for(&self, expected_exe_path: &str) -> bool {
        self.hwnd != 0
            && (WM_USER..=0xFFFF).contains(&self.callback_msg)
            && !expected_exe_path.trim().is_empty()
    }
}

fn callback_messages_for_context_menu(
    target: &NativeTrayTarget,
    screen_x: i32,
    screen_y: i32,
) -> impl Iterator<Item = (WPARAM, LPARAM)> {
    let coords = (screen_x as u16 as usize) | ((screen_y as u16 as usize) << 16);
    let id_word = target.u_id << 16;
    let v4 = |event: u32| (WPARAM(coords), LPARAM((id_word | event) as isize));
    let legacy = |event: u32| (WPARAM(target.u_id as usize), LPARAM(event as isize));
    let events = [WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU];
    let mut messages = if target.version >= NOTIFYICON_VERSION_4 {
        events.map(v4)
    } else {
        events.map(legacy)
    };

    let mut extra = None;
    if target.version == 0 {
        let v4_ctx = v4(WM_CONTEXTMENU);
        // Unknown protocol: whenever v4 packs the same lParam as legacy (i.e. low 16 bits
        // of u_id are zero, such as 0 or 65536), replace the legacy WM_CONTEXTMENU with
        // the positioned v4 one instead of emitting duplicate context-menu callbacks.
        if v4_ctx.1 == messages[2].1 {
            messages[2] = v4_ctx;
        } else {
            extra = Some(v4_ctx);
        }
    }
    messages.into_iter().chain(extra)
}

#[derive(Clone)]
pub struct TrayAppItem {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    pub icon_png: Option<Vec<u8>>,
    pub icon_raw: Option<RawIcon>,
    pub native_target: Option<NativeTrayTarget>,
}

// Shell_NotifyIcon uses a fixed 32-bit wire layout even for 64-bit senders.
const TRAY_SIGNATURE: u32 = 0x3475_3423;
const VERSION_OFFSET: usize = 800;
const GUID_OFFSET: usize = 936;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum IconKey {
    Window(isize, u32),
    Guid([u8; 16]),
}

struct IconUpdate {
    message: NOTIFY_ICON_MESSAGE,
    key: IconKey,
    hwnd: isize,
    u_id: u32,
    callback: Option<u32>,
    version: Option<u32>,
    tooltip: Option<String>,
    hidden: Option<bool>,
}

fn read_dword(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn parse_tray_update(packet: &[u8]) -> Option<IconUpdate> {
    if packet.len() < 8 + 24 || read_dword(packet, 0)? != TRAY_SIGNATURE {
        return None;
    }
    let message = NOTIFY_ICON_MESSAGE(read_dword(packet, 4)?);
    if !matches!(message, NIM_ADD | NIM_MODIFY | NIM_DELETE | NIM_SETVERSION) {
        return None;
    }
    let size = read_dword(packet, 8)? as usize;
    let data = packet.get(8..)?.get(..size)?;
    if data.len() < 24 {
        return None;
    }
    let hwnd = read_dword(data, 4)? as i32 as isize;
    let u_id = read_dword(data, 8)?;
    let flags = read_dword(data, 12)?;
    let key = if flags & NIF_GUID.0 != 0 {
        IconKey::Guid(data.get(GUID_OFFSET..GUID_OFFSET + 16)?.try_into().ok()?)
    } else {
        IconKey::Window(hwnd, u_id)
    };
    let mut update = IconUpdate {
        message,
        key,
        hwnd,
        u_id,
        callback: None,
        version: None,
        tooltip: None,
        hidden: None,
    };
    if message == NIM_SETVERSION {
        update.version = Some(read_dword(data, VERSION_OFFSET)?);
    } else if matches!(message, NIM_ADD | NIM_MODIFY) {
        if flags & NIF_MESSAGE.0 != 0 {
            update.callback = Some(read_dword(data, 16)?);
        }
        if flags & NIF_TIP.0 != 0 {
            // NOTIFYICONDATA_V1 contains only 64 UTF-16 code units.
            let tip = data.get(24..if size == 152 { 152 } else { 280 })?;
            let units: Vec<_> = tip
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .take_while(|&unit| unit != 0)
                .collect();
            update.tooltip = Some(clean_tray_tooltip(&String::from_utf16_lossy(&units)));
        }
        if flags & NIF_STATE.0 != 0 && read_dword(data, 284)? & NIS_HIDDEN.0 != 0 {
            update.hidden = Some(read_dword(data, 280)? & NIS_HIDDEN.0 != 0);
        }
    }
    Some(update)
}

#[derive(Clone)]
struct CapturedIcon {
    target: NativeTrayTarget,
    pid: u32,
    exe_path: String,
    tooltip: String,
    hidden: bool,
}

type IconTable = HashMap<IconKey, CapturedIcon>;
static PROXY_ICONS: LazyLock<Mutex<IconTable>> = LazyLock::new(Mutex::default);
static PROXY_STOPPING: AtomicBool = AtomicBool::new(false);
static LAST_NATIVE_MENU: AtomicU64 = AtomicU64::new(0);

fn window_pid(hwnd: isize) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid)) };
    pid
}

fn apply_tray_update(
    icons: &mut IconTable,
    update: IconUpdate,
    pid: u32,
    resolve_path: impl FnOnce(u32) -> Option<String>,
) {
    if update.message == NIM_DELETE {
        icons.remove(&update.key);
        return;
    }
    if update.message == NIM_SETVERSION {
        if let (Some(icon), Some(version)) = (icons.get_mut(&update.key), update.version) {
            icon.target.version = version;
        }
        return;
    }

    // A GUID-only modify may omit hWnd and uID. A fresh ADD resets negotiated version.
    let at_capacity = icons.len() >= 1024;
    let fresh = || {
        if pid == 0 {
            return None;
        }
        let exe_path = resolve_path(pid)?;
        Some(CapturedIcon {
            target: NativeTrayTarget {
                hwnd: update.hwnd,
                u_id: update.u_id,
                callback_msg: 0,
                version: 0,
            },
            pid,
            exe_path,
            tooltip: String::new(),
            hidden: false,
        })
    };
    use std::collections::hash_map::Entry;
    let icon = match icons.entry(update.key) {
        Entry::Occupied(mut entry) => {
            if update.message == NIM_ADD || (update.hwnd != 0 && entry.get().pid != pid) {
                let Some(icon) = fresh() else { return };
                entry.insert(icon);
            }
            entry.into_mut()
        }
        Entry::Vacant(entry) => {
            // WM_COPYDATA is public IPC. Bound memory even for a flood of fabricated IDs.
            if at_capacity {
                return;
            }
            let Some(icon) = fresh() else { return };
            entry.insert(icon)
        }
    };
    if update.hwnd != 0 && update.hwnd != icon.target.hwnd && pid == icon.pid {
        // A GUID can survive recreation of a process's callback window.
        icon.target.hwnd = update.hwnd;
        icon.target.u_id = update.u_id;
    }
    if let Some(callback) = update.callback {
        icon.target.callback_msg = callback;
    }
    if let Some(tooltip) = update.tooltip {
        icon.tooltip = tooltip;
    }
    if let Some(hidden) = update.hidden {
        icon.hidden = hidden;
    }
}

fn attach_proxy_targets(apps: &mut Vec<TrayAppItem>) {
    let snapshot = {
        let mut icons = PROXY_ICONS.lock().unwrap_or_else(|e| e.into_inner());
        icons.retain(|_, icon| {
            let hwnd = icon.target.hwnd;
            (unsafe { IsWindow(HWND(hwnd as *mut c_void)).as_bool() })
                && window_pid(hwnd) == icon.pid
        });
        icons.values().cloned().collect::<Vec<_>>()
    };
    merge_proxy_targets(apps, snapshot);
}

fn merge_proxy_targets(apps: &mut Vec<TrayAppItem>, snapshot: Vec<CapturedIcon>) {
    let mut best = HashMap::<String, CapturedIcon>::new();
    for icon in snapshot {
        let id = icon.exe_path.to_ascii_lowercase();
        let Some(name) = Path::new(&id).file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if is_excluded_tray_exe(name) {
            continue;
        }
        let rank = |i: &CapturedIcon| {
            (
                i.target.is_valid_for(&id),
                !i.hidden,
                i.target.version,
                std::cmp::Reverse(i.target.u_id),
                std::cmp::Reverse(i.target.hwnd),
            )
        };
        if best.get(&id).is_none_or(|prev| rank(&icon) > rank(prev)) {
            best.insert(id, icon);
        }
    }

    for app in apps.iter_mut() {
        if let Some(icon) = best.remove(&app.exe_path.to_ascii_lowercase()) {
            if icon.target.is_valid_for(&app.exe_path)
                && (!icon.hidden || app.native_target.is_none())
            {
                app.native_target = Some(icon.target);
            }
        }
    }
    let start = apps.len();
    for (id, icon) in best {
        if icon.hidden {
            continue;
        }
        let name = if icon.tooltip.is_empty() {
            Path::new(&icon.exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("App")
                .to_owned()
        } else {
            icon.tooltip
        };
        apps.push(TrayAppItem {
            id,
            name,
            icon_png: None,
            icon_raw: extract_icon(&icon.exe_path, 48),
            native_target: icon
                .target
                .is_valid_for(&icon.exe_path)
                .then_some(icon.target),
            exe_path: icon.exe_path,
        });
    }
    apps[start..].sort_by_key(|app| app.name.to_ascii_lowercase());
}

fn pack_icon_rect_reply(message: u32, cursor: POINT) -> Option<LRESULT> {
    // Shell_NotifyIconGetRect asks for the size (2) and origin (1), then adds
    // them. Returning absolute right/bottom here doubles the cursor offset.
    let (x, y) = match message {
        1 => (cursor.x, cursor.y),
        2 => (1, 1),
        _ => return None,
    };
    Some(LRESULT(
        (x as u16 as usize | ((y as u16 as usize) << 16)) as isize,
    ))
}

fn menu_recently_invoked(now: u64, last: u64) -> bool {
    last != 0 && now.wrapping_sub(last) < 2000
}

// The OS marshals WM_COPYDATA for the duration of the synchronous call. Only
// retain owned fields and release the map lock before forwarding to Explorer.
unsafe fn inspect_copy_data(lp: LPARAM) -> Option<LRESULT> {
    if lp.0 == 0 {
        return None;
    }
    let cds = (lp.0 as *const COPYDATASTRUCT).read_unaligned();
    let size = cds.cbData as usize;
    if cds.lpData.is_null() || size == 0 || size > isize::MAX as usize {
        return None;
    }
    let data = std::slice::from_raw_parts(cds.lpData.cast::<u8>(), size);
    match cds.dwData {
        1 => {
            let update = parse_tray_update(data)?;
            let pid = window_pid(update.hwnd);
            let mut icons = PROXY_ICONS.lock().unwrap_or_else(|e| e.into_inner());
            // A worker still finishing a timed send must not repopulate a cleared table.
            if !PROXY_STOPPING.load(Ordering::Relaxed) {
                apply_tray_update(&mut icons, update, pid, query_exe_for_pid);
            }
            None
        }
        3 if size >= 40
            && read_dword(data, 0)? == TRAY_SIGNATURE
            && menu_recently_invoked(
                GetTickCount64(),
                LAST_NATIVE_MENU.load(Ordering::Relaxed),
            ) =>
        {
            // WINNOTIFYICONIDENTIFIER starts with dwMagic, dwMessage.
            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor).ok()?;
            pack_icon_rect_reply(read_dword(data, 4)?, cursor)
        }
        _ => None,
    }
}

const TRAY_CLASS: PCWSTR = w!("Shell_TrayWnd");
const TASKBAND_PROP: PCWSTR = w!("TaskbandHWND");
const FORWARD_TIMEOUT_MS: u32 = 500;
const SHUTDOWN_TIMEOUT_MS: u32 = FORWARD_TIMEOUT_MS + 200;
static TASKBAR_CREATED: LazyLock<u32> =
    LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });

unsafe fn sync_taskband_prop(proxy_hwnd: HWND) {
    let taskband = find_explorer_shell_tray_wnd()
        .map(|real| GetPropW(real, TASKBAND_PROP))
        .unwrap_or_default();
    if taskband.0.is_null() {
        let _ = RemovePropW(proxy_hwnd, TASKBAND_PROP);
    } else {
        let _ = SetPropW(proxy_hwnd, TASKBAND_PROP, taskband);
    }
}

// WM_COPYDATA has a separate handler. Focus changes belong to this process,
// and Explorer already receives registered broadcasts directly.
fn should_forward_proxy_message(msg: u32) -> bool {
    matches!(msg, WM_COMMAND | WM_USER..0xC000)
}

unsafe fn raise_proxy(hwnd: HWND) -> windows::core::Result<()> {
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    )
}

unsafe fn forward_to_explorer(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(real) = find_explorer_shell_tray_wnd().filter(|&real| real != hwnd) else {
        return LRESULT(0);
    };
    if msg == WM_USER + 372 {
        return LRESULT(PostMessageW(real, msg, wp, lp).is_ok() as isize);
    }
    let mut result = 0;
    if SendMessageTimeoutW(
        real,
        msg,
        wp,
        lp,
        SMTO_ABORTIFHUNG,
        FORWARD_TIMEOUT_MS,
        Some(&mut result),
    ) == LRESULT(0)
    {
        return LRESULT(0);
    }
    LRESULT(result as isize)
}

unsafe extern "system" fn tray_proxy_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            inspect_copy_data(lp).unwrap_or_else(|| forward_to_explorer(hwnd, msg, wp, lp))
        }
        WM_TIMER => {
            // Usually the first match is us. Avoid process queries and Z-order
            // changes on that fast path.
            if FindWindowExW(None, None, TRAY_CLASS, None).ok() != Some(hwnd) {
                if let Some(real) = find_explorer_shell_tray_wnd() {
                    let mut previous = HWND::default();
                    for _ in 0..32 {
                        let Ok(next) = FindWindowExW(None, previous, TRAY_CLASS, None) else {
                            break;
                        };
                        if next == hwnd {
                            break;
                        }
                        if next == real {
                            let _ = raise_proxy(hwnd);
                            break;
                        }
                        previous = next;
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = RemovePropW(hwnd, TASKBAND_PROP);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ if msg == *TASKBAR_CREATED => {
            sync_taskband_prop(hwnd);
            let _ = raise_proxy(hwnd);
            LRESULT(0)
        }
        _ if should_forward_proxy_message(msg) => forward_to_explorer(hwnd, msg, wp, lp),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub struct TrayProxyService {
    hwnd: HWND,
    worker: Option<JoinHandle<()>>,
}

impl TrayProxyService {
    pub fn start() -> Option<Self> {
        Self::spawn(true)
    }

    fn spawn(discover: bool) -> Option<Self> {
        // A rendezvous lets a late worker notice a startup timeout and clean up.
        let (ready, rx) = mpsc::sync_channel(0);
        let worker = thread::Builder::new()
            .name("chalzdock-tray-proxy".into())
            .spawn(move || unsafe { run_tray_proxy(ready, discover) })
            .ok()?;
        let hwnd = HWND(rx.recv_timeout(Duration::from_secs(2)).ok()? as *mut c_void);
        Some(Self {
            hwnd,
            worker: Some(worker),
        })
    }
}

unsafe fn run_tray_proxy(ready: mpsc::SyncSender<isize>, discover: bool) {
    let Ok(module) = GetModuleHandleW(None) else {
        return;
    };
    let instance = HINSTANCE(module.0);
    let class = WNDCLASSW {
        hInstance: instance,
        lpfnWndProc: Some(tray_proxy_proc),
        lpszClassName: TRAY_CLASS,
        ..Default::default()
    };
    if *TASKBAR_CREATED == 0 || RegisterClassW(&class) == 0 {
        return;
    }
    PROXY_STOPPING.store(false, Ordering::Relaxed);
    if let Ok(hwnd) = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        TRAY_CLASS,
        None,
        WS_POPUP,
        -32000,
        -32000,
        0,
        0,
        None,
        None,
        instance,
        None,
    ) {
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        sync_taskband_prop(hwnd);
        if raise_proxy(hwnd).is_ok()
            && SetTimer(hwnd, 1, 500, None) != 0
            && ready.send(hwnd.0 as isize).is_ok()
        {
            if discover {
                let _ = PostMessageW(HWND_BROADCAST, *TASKBAR_CREATED, WPARAM(0), LPARAM(0));
            }
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
        if IsWindow(hwnd).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
    }
    clear_proxy_state();
    let _ = UnregisterClassW(TRAY_CLASS, instance);
}

fn clear_proxy_state() {
    PROXY_ICONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    LAST_NATIVE_MENU.store(0, Ordering::Relaxed);
}

impl Drop for TrayProxyService {
    fn drop(&mut self) {
        PROXY_STOPPING.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            unsafe {
                let thread = HANDLE(worker.as_raw_handle());
                let id = GetThreadId(thread);
                if id != 0
                    && GetWindowThreadProcessId(self.hwnd, None) == id
                    && PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)).is_err()
                {
                    let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
                // Only join a signaled thread. Explorer may be stuck in a timed send.
                if WaitForSingleObject(thread, SHUTDOWN_TIMEOUT_MS) == WAIT_OBJECT_0 {
                    let _ = worker.join();
                }
            }
        }
        clear_proxy_state();
    }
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

impl TrayData {
    fn native_target(&self, exe_path: &str) -> Option<NativeTrayTarget> {
        let target = NativeTrayTarget {
            hwnd: self.hwnd as isize,
            u_id: self.u_id,
            callback_msg: self.u_callback_message,
            // Explorer's private TRAYDATA has no documented uVersion offset.
            // Leave both reserved words opaque. Zero selects compatibility dispatch.
            version: 0,
        };
        target.is_valid_for(exe_path).then_some(target)
    }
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
    let mut apps = enumerate_shell_tray_apps();
    attach_proxy_targets(&mut apps);
    apps
}

fn enumerate_shell_tray_apps() -> Vec<TrayAppItem> {
    let win11_candidates = read_notify_icon_settings();
    if !win11_candidates.is_empty() {
        let apps = candidates_to_tray_apps(win11_candidates);
        if apps.is_empty() {
            return apps;
        }
        return enumerate_win10_toolbar_tray_apps(Some(apps));
    }

    let live_win10 = enumerate_win10_toolbar_tray_apps(None);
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
            native_target: None,
        });
    }

    apps.sort_by_key(|a| a.name.to_ascii_lowercase());
    apps
}

/// Returns true when all callbacks were queued. The app decides whether to show a menu.
pub fn invoke_native_tray_context_menu(
    target: &NativeTrayTarget,
    expected_exe_path: &str,
    screen_x: i32,
    screen_y: i32,
) -> bool {
    if !target.is_valid_for(expected_exe_path) {
        return false;
    }
    let hwnd = HWND(target.hwnd as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return false;
        }
        let mut pid = 0;
        let thread_id = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if thread_id == 0 || pid == 0 {
            return false;
        }
        let Some(path) = query_exe_for_pid(pid) else {
            return false;
        };
        if !path.eq_ignore_ascii_case(expected_exe_path) {
            return false;
        }

        // Focus is best effort: many tray icons use hidden callback windows.
        let _ = AllowSetForegroundWindow(pid);
        let _ = SetForegroundWindow(hwnd);
        let invoked = GetTickCount64();
        LAST_NATIVE_MENU.store(invoked, Ordering::Relaxed);
        for (wp, lp) in callback_messages_for_context_menu(target, screen_x, screen_y) {
            // A previous callback may have destroyed or replaced the window.
            let mut current_pid = 0;
            if GetWindowThreadProcessId(hwnd, Some(&mut current_pid)) != thread_id
                || current_pid != pid
                || PostMessageW(hwnd, target.callback_msg, wp, lp).is_err()
            {
                LAST_NATIVE_MENU.store(0, Ordering::Relaxed);
                return false;
            }
        }
    }
    true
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

// On hybrid taskbars keep the registry's app list, order, names and icons intact.
fn enumerate_win10_toolbar_tray_apps(registry_apps: Option<Vec<TrayAppItem>>) -> Vec<TrayAppItem> {
    let targets_only = registry_apps.is_some();
    let mut apps = registry_apps.unwrap_or_default();
    let (primary, overflow) =
        unsafe { (find_primary_tray_toolbar(), find_overflow_tray_toolbar()) };
    if let Some(toolbar) = primary {
        collect_toolbar_tray_apps(toolbar, true, targets_only, &mut apps);
    }
    if let Some(toolbar) = overflow {
        collect_toolbar_tray_apps(toolbar, false, targets_only, &mut apps);
    }
    if !targets_only {
        apps.sort_by_key(|a| a.name.to_ascii_lowercase());
    }
    apps
}

unsafe fn find_primary_tray_toolbar() -> Option<HWND> {
    let shell = find_explorer_shell_tray_wnd()?;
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

fn attach_toolbar_target(apps: &mut [TrayAppItem], exe_path: &str, data: &TrayData) -> bool {
    let Some(app) = apps
        .iter_mut()
        .find(|a| a.exe_path.eq_ignore_ascii_case(exe_path))
    else {
        return false;
    };
    // Multiple icons can share an executable. Prefer the first usable callback.
    if app.native_target.is_none() {
        app.native_target = data.native_target(exe_path);
    }
    true
}

fn collect_toolbar_tray_apps(
    toolbar_hwnd: HWND,
    skip_hidden: bool,
    targets_only: bool,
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
            PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            explorer_pid,
        ) else {
            return;
        };
        let proc_guard = ProcessGuard(proc_handle);

        // The remote TBBUTTON buffer and TRAYDATA must use our pointer width.
        let mut local_wow64 = BOOL::default();
        let mut remote_wow64 = BOOL::default();
        if IsWow64Process(GetCurrentProcess(), &mut local_wow64).is_err()
            || IsWow64Process(proc_guard.0, &mut remote_wow64).is_err()
            || local_wow64.as_bool() != remote_wow64.as_bool()
        {
            return;
        }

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
            if attach_toolbar_target(apps, &exe_path, &tray_data) || targets_only {
                continue;
            }
            let fname = Path::new(&exe_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if fname.is_empty() || is_excluded_tray_exe(&fname) {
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
                id: exe_path.to_ascii_lowercase(),
                native_target: tray_data.native_target(&exe_path),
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

    const APP_PATH: &str = r"C:\Apps\Example.exe";
    const BUTTON: TrayData = TrayData {
        hwnd: 123,
        u_id: 0xF123_4567,
        u_callback_message: WM_USER,
        reserved: [4, 4],
        h_icon: 0,
    };

    fn tray_packet(message: NOTIFY_ICON_MESSAGE, flags: u32) -> [u8; 964] {
        let mut packet = [0; 964];
        for (i, word) in [
            TRAY_SIGNATURE,
            message.0,
            956,
            0xFFFF_0123,
            17,
            flags,
            WM_USER + 12,
        ]
        .into_iter()
        .enumerate()
        {
            packet[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        packet[808] = 4;
        packet[944..960].fill(9);
        packet
    }

    #[test]
    fn tray_add_version_modify_and_delete_preserve_partial_fields() {
        let mut icons = IconTable::new();
        let add = parse_tray_update(&tray_packet(NIM_ADD, NIF_MESSAGE.0)).unwrap();
        let key = IconKey::Window(-65245, 17);
        assert_eq!(add.key, key);
        apply_tray_update(&mut icons, add, 7, |_| Some(APP_PATH.into()));
        assert_eq!(icons[&key].target.version, 0);
        let version = parse_tray_update(&tray_packet(NIM_SETVERSION, 0)).unwrap();
        apply_tray_update(&mut icons, version, 7, |_| unreachable!());
        let mut tip = tray_packet(NIM_MODIFY, NIF_TIP.0);
        tip[24..28].fill(0);
        tip[32..36].copy_from_slice(&[65, 0, 66, 0]);
        let modify = parse_tray_update(&tip).unwrap();
        apply_tray_update(&mut icons, modify, 7, |_| unreachable!());
        let icon = &icons[&key];
        assert_eq!(icon.target.version, 4);
        assert_eq!(icon.target.callback_msg, WM_USER + 12);
        assert_eq!(icon.exe_path, APP_PATH);
        assert_eq!(icon.tooltip, "AB");
        let delete = parse_tray_update(&tray_packet(NIM_DELETE, 0)).unwrap();
        apply_tray_update(&mut icons, delete, 0, |_| unreachable!());
        assert!(icons.is_empty());
    }

    #[test]
    fn tray_guid_deletion_ignores_hwnd_and_id_and_respects_state_mask() {
        let mut icons = IconTable::new();
        let mut add = tray_packet(NIM_ADD, NIF_GUID.0 | NIF_STATE.0);
        add[288] = 1;
        add[292] = 1;
        let update = parse_tray_update(&add).unwrap();
        let key = IconKey::Guid([9; 16]);
        apply_tray_update(&mut icons, update, 7, |_| Some(APP_PATH.into()));
        assert!(icons[&key].hidden);
        let mut modify = tray_packet(NIM_MODIFY, NIF_GUID.0 | NIF_STATE.0);
        apply_tray_update(
            &mut icons,
            parse_tray_update(&modify).unwrap(),
            7,
            |_| unreachable!(),
        );
        assert!(icons[&key].hidden);
        modify[292] = 1;
        modify[12..16].copy_from_slice(&123_u32.to_le_bytes());
        apply_tray_update(
            &mut icons,
            parse_tray_update(&modify).unwrap(),
            7,
            |_| unreachable!(),
        );
        assert!(!icons[&key].hidden);
        assert_eq!(icons[&key].target.hwnd, 123);
        let mut delete = tray_packet(NIM_DELETE, NIF_GUID.0);
        delete[12..20].fill(0);
        apply_tray_update(
            &mut icons,
            parse_tray_update(&delete).unwrap(),
            0,
            |_| unreachable!(),
        );
        assert!(icons.is_empty());
    }

    #[test]
    fn tray_parser_checks_both_sizes_and_signature() {
        for message in [NIM_ADD, NIM_MODIFY, NIM_DELETE, NIM_SETVERSION] {
            let mut bytes = tray_packet(message, NIF_GUID.0);
            for size in 0..bytes.len() {
                assert!(parse_tray_update(&bytes[..size]).is_none());
            }
            bytes[0] ^= 1;
            assert!(parse_tray_update(&bytes).is_none());
        }
        for (msg, flags, short) in [
            (NIM_ADD, 0, 23_u32),
            (NIM_SETVERSION, 0, 803),
            (NIM_ADD, NIF_STATE.0, 287),
            (NIM_DELETE, NIF_GUID.0, 951),
        ] {
            let mut bytes = tray_packet(msg, flags);
            bytes[8..12].copy_from_slice(&short.to_le_bytes());
            assert!(parse_tray_update(&bytes).is_none());
        }
    }

    #[test]
    fn icon_rect_uses_signed_non_inverted_corners_only_during_menu_window() {
        let cursor = POINT { x: -1920, y: -201 };
        let unpack = |msg| {
            let bits = pack_icon_rect_reply(msg, cursor).unwrap().0;
            (bits as i16, (bits >> 16) as i16)
        };
        let (left, top) = unpack(1);
        let (width, height) = unpack(2);
        let (right, bottom) = (left + width, top + height);
        assert_eq!((left, top), (-1920, -201));
        assert_eq!((right, bottom), (-1919, -200));
        assert!(left < right && top < bottom);
        assert!(pack_icon_rect_reply(0, cursor).is_none());
        assert!(!menu_recently_invoked(1, 0));
        assert!(menu_recently_invoked(2099, 100));
        assert!(!menu_recently_invoked(2100, 100));
    }

    #[test]
    fn proxy_forwards_commands_and_private_messages_only() {
        use windows::Win32::UI::WindowsAndMessaging::WM_ACTIVATEAPP;

        assert!(should_forward_proxy_message(WM_COMMAND));
        assert!((WM_USER..0xC000).all(should_forward_proxy_message));
        assert!(!should_forward_proxy_message(WM_ACTIVATEAPP));
        assert!((0..WM_USER)
            .filter(|&msg| msg != WM_COMMAND)
            .all(|msg| !should_forward_proxy_message(msg)));
        assert!((0xC000..=0xFFFF).all(|msg| !should_forward_proxy_message(msg)));
    }

    #[test]
    fn live_proxy_excludes_itself_and_releases_window_and_class() {
        // Avoid requesting desktop-wide re-registration during routine tests.
        let explorer = find_explorer_shell_tray_wnd();
        for attempt in 0..2 {
            let discover =
                attempt == 0 && std::env::var_os("CHALZDOCK_TEST_TRAY_DISCOVERY").is_some();
            let proxy = if discover {
                TrayProxyService::start()
            } else {
                TrayProxyService::spawn(false)
            }
            .expect("start tray proxy");
            let hwnd = proxy.hwnd;
            assert_eq!(window_pid(hwnd.0 as isize), std::process::id());
            assert!(!unsafe { IsWindowVisible(hwnd).as_bool() });
            assert_eq!(find_explorer_shell_tray_wnd(), explorer);
            assert_ne!(explorer, Some(hwnd));
            unsafe {
                let expected = explorer
                    .map(|real| GetPropW(real, TASKBAND_PROP))
                    .unwrap_or_default();
                assert_eq!(GetPropW(hwnd, TASKBAND_PROP), expected);
                // Exercise restart handling on the proxy alone, without restarting Explorer.
                let _ = RemovePropW(hwnd, TASKBAND_PROP);
                assert_ne!(
                    SendMessageTimeoutW(
                        hwnd,
                        *TASKBAR_CREATED,
                        WPARAM(0),
                        LPARAM(0),
                        SMTO_ABORTIFHUNG,
                        1000,
                        None
                    ),
                    LRESULT(0)
                );
                assert_eq!(GetPropW(hwnd, TASKBAND_PROP), expected);
                eprintln!(
                    "Explorer taskband mirrored (present: {})",
                    !expected.0.is_null()
                );
            }
            if discover {
                thread::sleep(Duration::from_millis(1500));
                let apps = enumerate_running_tray_apps();
                let targets = apps
                    .iter()
                    .filter(|app| app.native_target.is_some())
                    .count();
                eprintln!(
                    "discovery {} native targets in {} apps",
                    targets,
                    apps.len()
                );
                let icons = PROXY_ICONS.lock().unwrap();
                let unmatched = apps
                    .iter()
                    .filter(|app| {
                        !icons
                            .values()
                            .any(|icon| icon.exe_path.eq_ignore_ascii_case(&app.exe_path))
                    })
                    .count();
                eprintln!("{unmatched} listed apps without a captured registration");
            }
            if std::env::var_os("CHALZDOCK_TEST_LIVE_TRAY").is_some() {
                unsafe { exercise_shell_icon(hwnd) };
            }
            LAST_NATIVE_MENU.store(1, Ordering::Relaxed);
            let start = std::time::Instant::now();
            drop(proxy);
            assert!(!unsafe { IsWindow(hwnd).as_bool() });
            assert!(start.elapsed() < Duration::from_millis(500));
            assert!(PROXY_ICONS.lock().unwrap().is_empty());
            assert_eq!(LAST_NATIVE_MENU.load(Ordering::Relaxed), 0);
            eprintln!("proxy shutdown {:?}", start.elapsed());
        }
    }

    unsafe fn exercise_shell_icon(proxy: HWND) {
        use windows::Win32::UI::Shell::{
            Shell_NotifyIconGetRect, Shell_NotifyIconW, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
        };
        assert_eq!(FindWindowW(TRAY_CLASS, None).unwrap(), proxy);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 79,
            uCallbackMessage: WM_USER + 17,
            uFlags: NIF_MESSAGE | NIF_STATE,
            dwState: NIS_HIDDEN,
            dwStateMask: NIS_HIDDEN,
            ..Default::default()
        };
        let key = IconKey::Window(hwnd.0 as isize, 79);
        let added = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
        data.Anonymous.uVersion = 4;
        let versioned = Shell_NotifyIconW(NIM_SETVERSION, &data).as_bool();
        let captured = PROXY_ICONS.lock().unwrap().get(&key).cloned();
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: 79,
            ..Default::default()
        };
        let dispatched = captured.as_ref().is_some_and(|icon| {
            invoke_native_tray_context_menu(&icon.target, &icon.exe_path, -150, 50)
        });
        use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PM_REMOVE};
        let mut received = MSG::default();
        let mut events = Vec::new();
        while PeekMessageW(&mut received, hwnd, WM_USER + 17, WM_USER + 17, PM_REMOVE).as_bool() {
            events.push((received.wParam, received.lParam));
        }
        let rect = Shell_NotifyIconGetRect(&identifier);
        LAST_NATIVE_MENU.store(0, Ordering::Relaxed);
        let deleted = Shell_NotifyIconW(NIM_DELETE, &data).as_bool();
        let _ = DestroyWindow(hwnd);
        assert!(
            added && versioned && deleted,
            "Explorer results {added} {versioned} {deleted}"
        );
        let icon = captured.expect("Shell_NotifyIconW registration");
        assert!(icon.hidden);
        assert_eq!(icon.target.callback_msg, WM_USER + 17);
        assert_eq!(icon.target.version, 4);
        assert!(dispatched);
        assert!(callback_messages_for_context_menu(&icon.target, -150, 50).eq(events));
        assert!(!PROXY_ICONS.lock().unwrap().contains_key(&key));
        let rect = rect.unwrap();
        eprintln!("Shell_NotifyIconGetRect returned {rect:?}");
        assert_eq!((rect.right - rect.left, rect.bottom - rect.top), (1, 1));
    }

    #[test]
    fn proxy_targets_prefer_live_valid_callbacks_and_only_append_visible_apps() {
        let capture = |path: &str, msg: u32, version: u32, hidden: bool| CapturedIcon {
            target: NativeTrayTarget {
                hwnd: 123,
                u_id: 1,
                callback_msg: msg,
                version,
            },
            pid: 5,
            exe_path: path.into(),
            tooltip: "Captured".into(),
            hidden,
        };
        let mut apps = vec![TrayAppItem {
            id: APP_PATH.to_ascii_lowercase(),
            name: "Registry name".into(),
            exe_path: APP_PATH.into(),
            icon_png: None,
            icon_raw: None,
            native_target: BUTTON.native_target(APP_PATH),
        }];
        let valid = capture(r"c:\APPS\EXAMPLE.exe", WM_USER + 1, 4, false);
        merge_proxy_targets(
            &mut apps,
            vec![
                capture(APP_PATH, WM_USER, 3, false),
                valid.clone(),
                capture(APP_PATH, WM_CLOSE, 5, false),
                capture(r"C:\Windows\explorer.exe", WM_USER, 4, false),
                capture(r"C:\Apps\Hidden.exe", WM_USER, 4, true),
                capture(r"C:\Apps\New.exe", WM_USER, 4, false),
            ],
        );
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].native_target, Some(valid.target));
        assert_eq!(apps[0].name, "Registry name");
        assert_eq!(apps[1].id, r"c:\apps\new.exe");
        assert_eq!(apps[1].name, "Captured");
    }

    #[test]
    fn native_target_rejects_invalid_handles_messages_and_paths() {
        let mut target = BUTTON.native_target(APP_PATH).unwrap();
        assert!(target.is_valid_for(APP_PATH));
        assert!(!target.is_valid_for(""));
        assert!(!target.is_valid_for("  "));
        for msg in [0, WM_CLOSE, WM_USER - 1, 0x10000, u32::MAX] {
            target.callback_msg = msg;
            assert!(!target.is_valid_for(APP_PATH));
        }
        target.callback_msg = 0xFFFF;
        assert!(target.is_valid_for(APP_PATH));
        target.version = NOTIFYICON_VERSION_4 + 1;
        assert!(target.is_valid_for(APP_PATH));
        target.hwnd = 0;
        assert!(!target.is_valid_for(APP_PATH));
    }

    #[test]
    fn unknown_version_posts_legacy_events_then_a_positioned_context_menu() {
        let target = BUTTON.native_target(APP_PATH).unwrap();
        assert_eq!(target.version, 0);
        let messages = callback_messages_for_context_menu(&target, -1920, 100);
        assert!(messages.eq([
            (WPARAM(0xF123_4567), LPARAM(WM_RBUTTONDOWN as isize)),
            (WPARAM(0xF123_4567), LPARAM(WM_RBUTTONUP as isize)),
            (WPARAM(0xF123_4567), LPARAM(WM_CONTEXTMENU as isize)),
            (WPARAM(0x0064_F880), LPARAM(0x4567_007B)),
        ]));
    }

    #[test]
    fn unknown_version_zero_id_posts_only_one_positioned_context_menu() {
        let mut target = BUTTON.native_target(APP_PATH).unwrap();
        target.u_id = 0;
        let messages = callback_messages_for_context_menu(&target, -1, -2);
        assert!(messages.eq([
            (WPARAM(0), LPARAM(WM_RBUTTONDOWN as isize)),
            (WPARAM(0), LPARAM(WM_RBUTTONUP as isize)),
            (WPARAM(0xFFFE_FFFF), LPARAM(WM_CONTEXTMENU as isize)),
        ]));
    }

    #[test]
    fn version_three_posts_only_legacy_events_with_the_full_id() {
        let mut target = BUTTON.native_target(APP_PATH).unwrap();
        target.version = 3;
        let messages = callback_messages_for_context_menu(&target, -1920, 100);
        assert!(messages.eq([
            (WPARAM(0xF123_4567), LPARAM(WM_RBUTTONDOWN as isize)),
            (WPARAM(0xF123_4567), LPARAM(WM_RBUTTONUP as isize)),
            (WPARAM(0xF123_4567), LPARAM(WM_CONTEXTMENU as isize)),
        ]));
    }

    #[test]
    fn version_four_and_later_pack_signed_coordinates_and_low_word_of_id() {
        let mut target = BUTTON.native_target(APP_PATH).unwrap();
        for version in [NOTIFYICON_VERSION_4, NOTIFYICON_VERSION_4 + 1] {
            target.version = version;
            let messages = callback_messages_for_context_menu(&target, -1, -2);
            assert!(messages.eq([
                (WPARAM(0xFFFE_FFFF), LPARAM(0x4567_0204)),
                (WPARAM(0xFFFE_FFFF), LPARAM(0x4567_0205)),
                (WPARAM(0xFFFE_FFFF), LPARAM(0x4567_007B)),
            ]));
        }
    }

    #[test]
    fn registry_item_gets_only_the_first_valid_target_matching_its_full_path() {
        let mut apps = [TrayAppItem {
            id: APP_PATH.to_ascii_lowercase(),
            name: "Example".into(),
            exe_path: APP_PATH.into(),
            icon_png: None,
            icon_raw: None,
            native_target: None,
        }];
        assert!(!attach_toolbar_target(
            &mut apps,
            r"D:\Apps\Example.exe",
            &BUTTON
        ));
        let invalid = TrayData {
            u_callback_message: WM_CLOSE,
            ..BUTTON
        };
        assert!(attach_toolbar_target(&mut apps, APP_PATH, &invalid));
        assert_eq!(apps[0].native_target, None);

        assert!(attach_toolbar_target(
            &mut apps,
            r"c:\APPS\example.EXE",
            &BUTTON
        ));
        let other = TrayData {
            hwnd: 456,
            ..BUTTON
        };
        assert!(attach_toolbar_target(&mut apps, APP_PATH, &other));
        assert_eq!(apps[0].native_target, BUTTON.native_target(APP_PATH));
    }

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
    fn tbbutton_and_traydata_layouts_match_native_abi() {
        #[cfg(target_pointer_width = "32")]
        {
            assert_eq!(std::mem::size_of::<TbButton>(), 20);
            assert_eq!(std::mem::offset_of!(TbButton, dw_data), 12);
            assert_eq!(std::mem::offset_of!(TbButton, i_string), 16);
            assert_eq!(std::mem::size_of::<TrayData>(), 24);
            assert_eq!(std::mem::offset_of!(TrayData, hwnd), 0);
            assert_eq!(std::mem::offset_of!(TrayData, u_id), 4);
            assert_eq!(std::mem::offset_of!(TrayData, u_callback_message), 8);
        }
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

    #[test]
    fn unknown_version_nonzero_id_with_zero_low16_deduplicates_context_menu() {
        let target = NativeTrayTarget {
            hwnd: 0x1234,
            u_id: 65536, // 0x1_0000: nonzero full ID, zero low-16 bits
            callback_msg: WM_USER + 7,
            version: 0,
        };
        let msgs: Vec<(WPARAM, LPARAM)> =
            callback_messages_for_context_menu(&target, 0, 1).collect();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0], (WPARAM(65536), LPARAM(WM_RBUTTONDOWN as isize)));
        assert_eq!(msgs[1], (WPARAM(65536), LPARAM(WM_RBUTTONUP as isize)));
        assert_eq!(msgs[2], (WPARAM(1 << 16), LPARAM(WM_CONTEXTMENU as isize)));
    }
}
