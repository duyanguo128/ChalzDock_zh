use crate::config::DockPosition;
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, ERROR_ACCESS_DENIED, HANDLE, HWND, LPARAM, POINT, RECT, WAIT_OBJECT_0,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, GetRgnBox,
    GetWindowRgn, MonitorFromPoint, MonitorFromRect, MonitorFromWindow, SetWindowRgn, HDC,
    HMONITOR, HRGN, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY, NULLREGION, RGN_COPY, RGN_ERROR,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, OpenEventW, OpenProcess, QueryFullProcessImageNameW,
    ResetEvent, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_ACCESS_RIGHTS,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    IsZoomed, ShowWindow, GA_ROOTOWNER, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, MONITORINFOF_PRIMARY,
    SW_HIDE, SW_SHOW, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_THICKFRAME,
};

/// Shell_TrayWnd is also used by tray listeners. Never change their regions or forward to them.
pub fn find_explorer_shell_tray_wnd() -> Option<HWND> {
    let mut previous = HWND::default();
    let mut fallback = None;
    unsafe {
        let own_pid = GetCurrentProcessId();
        for _ in 0..32 {
            let Ok(hwnd) = FindWindowExW(None, previous, w!("Shell_TrayWnd"), None) else {
                break;
            };
            previous = hwnd;
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == own_pid {
                continue;
            }
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(process) => {
                    let mut path = [0u16; 520];
                    let mut len = path.len() as u32;
                    let queried = QueryFullProcessImageNameW(
                        process,
                        PROCESS_NAME_FORMAT(0),
                        PWSTR(path.as_mut_ptr()),
                        &mut len,
                    );
                    let _ = CloseHandle(process);
                    if queried.is_ok()
                        && String::from_utf16_lossy(&path[..len as usize])
                            .to_ascii_lowercase()
                            .ends_with(r"\explorer.exe")
                    {
                        return Some(hwnd);
                    }
                }
                Err(err) if err.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                    if fallback.is_none()
                        && FindWindowExW(hwnd, None, w!("TrayNotifyWnd"), None).is_ok()
                    {
                        fallback = Some(hwnd);
                    }
                }
                Err(_) => {}
            }
        }
    }
    fallback
}

#[derive(Debug, Clone, Copy)]
pub struct MonitorMetrics {
    pub bounds: RECT,
    #[allow(dead_code)]
    pub work: RECT,
}

fn monitor_info(hmon: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(hmon, &mut info) }
        .as_bool()
        .then_some(info)
}

impl From<MONITORINFO> for MonitorMetrics {
    fn from(info: MONITORINFO) -> Self {
        Self {
            bounds: info.rcMonitor,
            work: info.rcWork,
        }
    }
}

pub fn primary_monitor() -> MonitorMetrics {
    let hmon = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    monitor_info(hmon)
        .map(MonitorMetrics::from)
        .unwrap_or_else(|| {
            let r = RECT {
                left: 0,
                top: 0,
                right: 1366,
                bottom: 768,
            };
            MonitorMetrics { bounds: r, work: r }
        })
}

pub fn enumerate_monitors() -> Vec<MonitorMetrics> {
    unsafe extern "system" fn collect(hmon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let Some(info) = monitor_info(hmon) else {
            return BOOL(0);
        };
        // EnumDisplayMonitors invokes this callback synchronously while the vector is live.
        let monitors = unsafe { &mut *(data.0 as *mut Vec<MonitorMetrics>) };
        if info.dwFlags & MONITORINFOF_PRIMARY != 0 {
            monitors.insert(0, info.into());
        } else {
            monitors.push(info.into());
        }
        BOOL(1)
    }

    let mut monitors = Vec::new();
    let data = LPARAM(std::ptr::addr_of_mut!(monitors) as isize);
    if !unsafe { EnumDisplayMonitors(None, None, Some(collect), data) }.as_bool()
        || monitors.is_empty()
    {
        return vec![primary_monitor()];
    }
    monitors
}

pub fn monitor_dpi_for_rect(bounds: RECT) -> f32 {
    let hmon = unsafe { MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL) };
    let (mut x, mut y) = (0, 0);
    if hmon.0.is_null()
        || unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.is_err()
    {
        return 96.0;
    }
    x.clamp(96, 384) as f32
}

pub fn monitor_at_dock_edge(
    pt: POINT,
    pos: DockPosition,
    monitors: &[MonitorMetrics],
    edge_px: i32,
) -> Option<MonitorMetrics> {
    if edge_px <= 0 {
        return None;
    }
    monitors.iter().copied().find(|monitor| {
        let r = monitor.bounds;
        // Win32 rectangles exclude right and bottom, including at shared display seams.
        if !(r.left..r.right).contains(&pt.x) || !(r.top..r.bottom).contains(&pt.y) {
            return false;
        }
        match pos {
            DockPosition::Bottom => pt.y >= r.bottom.saturating_sub(edge_px),
            DockPosition::Left => pt.x < r.left.saturating_add(edge_px),
            DockPosition::Right => pt.x >= r.right.saturating_sub(edge_px),
            DockPosition::Top => pt.y < r.top.saturating_add(edge_px),
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeepHiddenAction {
    Paused,
    ApplyDeferredHide(bool),
    KeepHidden,
}

#[derive(Default)]
struct TaskbarPauseState {
    pause_until: Option<Instant>,
    pending_release_work_area: Option<bool>,
}

impl TaskbarPauseState {
    fn is_paused(&self, now: Instant) -> bool {
        self.pause_until.map(|until| now < until).unwrap_or(false)
    }

    fn pause_for(&mut self, duration: Duration, now: Instant) {
        self.pause_until = Some(now + duration);
    }

    fn clear(&mut self) {
        self.pause_until = None;
        self.pending_release_work_area = None;
    }

    fn request_hide(&mut self, release_work_area: bool, now: Instant) -> Option<bool> {
        if self.is_paused(now) {
            self.pending_release_work_area = Some(release_work_area);
            None
        } else {
            self.pause_until = None;
            self.pending_release_work_area = None;
            Some(release_work_area)
        }
    }

    fn poll_keep_hidden(&mut self, now: Instant) -> KeepHiddenAction {
        if self.is_paused(now) {
            return KeepHiddenAction::Paused;
        }
        self.pause_until = None;
        if let Some(rel) = self.pending_release_work_area.take() {
            KeepHiddenAction::ApplyDeferredHide(rel)
        } else {
            KeepHiddenAction::KeepHidden
        }
    }
}

/// Manages hiding Explorer's native taskbar while `smoked-dock` runs and guarantees restoration on drop/crash.
pub struct NativeTaskbarGuard {
    active: bool,
    watchdog_armed: bool,
    original_appbar_state: Option<usize>,
    saved_tray_rgn: Option<HRGN>,
    changed_appbar_state: bool,
    appbar_dirty_ev: Option<HANDLE>,
    clean_exit_ev: Option<HANDLE>,
    pause: TaskbarPauseState,
}

impl NativeTaskbarGuard {
    pub fn acquire(smart_auto_hide: bool) -> Self {
        let original_appbar_state = query_original_appbar_state();
        let saved_tray_rgn = capture_original_primary_tray_region();
        let (watchdog_armed, appbar_dirty_ev, clean_exit_ev) =
            spawn_watchdog(original_appbar_state);
        let mut guard = Self {
            active: true,
            watchdog_armed,
            original_appbar_state,
            saved_tray_rgn,
            changed_appbar_state: false,
            appbar_dirty_ev,
            clean_exit_ev,
            pause: TaskbarPauseState::default(),
        };
        guard.hide_native(smart_auto_hide);
        guard
    }

    pub fn hide_native(&mut self, release_work_area: bool) {
        if !self.watchdog_armed {
            return;
        }
        let Some(release_work_area) = self.pause.request_hide(release_work_area, Instant::now())
        else {
            return;
        };
        unsafe {
            if let Some(tray) = find_explorer_shell_tray_wnd() {
                if release_work_area {
                    if self.original_appbar_state.is_some() {
                        let mut abd = APPBARDATA {
                            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                            hWnd: tray,
                            lParam: LPARAM(ABS_AUTOHIDE as isize),
                            ..Default::default()
                        };
                        SHAppBarMessage(ABM_SETSTATE, &mut abd);
                        self.changed_appbar_state = true;
                        if let Some(ev) = self.appbar_dirty_ev {
                            let _ = SetEvent(ev);
                        }
                    }
                } else if self.changed_appbar_state {
                    if let Some(orig) = self.original_appbar_state {
                        let mut abd = APPBARDATA {
                            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                            hWnd: tray,
                            lParam: LPARAM(orig as isize),
                            ..Default::default()
                        };
                        SHAppBarMessage(ABM_SETSTATE, &mut abd);
                    }
                    self.changed_appbar_state = false;
                    if let Some(ev) = self.appbar_dirty_ev {
                        let _ = ResetEvent(ev);
                    }
                }
                hide_taskbar_window(tray);
            }
            let _ = EnumWindows(Some(hide_secondary_proc), LPARAM(1));
        }
    }

    /// Re-applies the empty window region to Explorer's taskbar if Windows resurrected or reset it
    /// (e.g. display changes or explorer restart), unless temporarily paused for `Win+B` tray overflow.
    pub fn keep_hidden(&mut self) {
        if !self.active || !self.watchdog_armed {
            return;
        }
        match self.pause.poll_keep_hidden(Instant::now()) {
            KeepHiddenAction::Paused => return,
            KeepHiddenAction::ApplyDeferredHide(rel) => {
                self.hide_native(rel);
                return;
            }
            KeepHiddenAction::KeepHidden => {}
        }
        unsafe {
            if let Some(tray) = find_explorer_shell_tray_wnd() {
                ensure_taskbar_window_hidden(tray);
            }
            let _ = EnumWindows(Some(keep_hidden_secondary_proc), LPARAM(1));
        }
    }

    /// Temporarily restores `Shell_TrayWnd` so native `Win+B` tray overflow can open,
    /// automatically resuming suppression once `duration` elapses.
    pub fn pause_hide_for(&mut self, duration: Duration) {
        if !self.watchdog_armed {
            return;
        }
        self.pause.pause_for(duration, Instant::now());
        unsafe {
            if let Some(tray) = find_explorer_shell_tray_wnd() {
                restore_taskbar_window(tray, self.saved_tray_rgn);
            }
        }
    }

    pub fn restore_native(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.pause.clear();
        if !self.watchdog_armed {
            return;
        }
        unsafe {
            if let Some(tray) = find_explorer_shell_tray_wnd() {
                if self.changed_appbar_state {
                    if let Some(orig) = self.original_appbar_state {
                        let mut abd = APPBARDATA {
                            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                            hWnd: tray,
                            lParam: LPARAM(orig as isize),
                            ..Default::default()
                        };
                        SHAppBarMessage(ABM_SETSTATE, &mut abd);
                    }
                    self.changed_appbar_state = false;
                    if let Some(ev) = self.appbar_dirty_ev {
                        let _ = ResetEvent(ev);
                    }
                }
                restore_taskbar_window(tray, self.saved_tray_rgn);
            }
            let _ = EnumWindows(Some(show_secondary_proc), LPARAM(0));
            if let Some(ev) = self.clean_exit_ev {
                let _ = SetEvent(ev);
            }
        }
    }
}

impl Drop for NativeTaskbarGuard {
    fn drop(&mut self) {
        self.restore_native();
        unsafe {
            if let Some(ev) = self.appbar_dirty_ev.take() {
                let _ = CloseHandle(ev);
            }
            if let Some(ev) = self.clean_exit_ev.take() {
                let _ = CloseHandle(ev);
            }
            if let Some(rgn) = self.saved_tray_rgn.take() {
                let _ = DeleteObject(rgn);
            }
        }
    }
}

fn capture_original_primary_tray_region() -> Option<HRGN> {
    unsafe {
        let tray = find_explorer_shell_tray_wnd()?;
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if rgn.0.is_null() {
            return None;
        }
        let kind = GetWindowRgn(tray, rgn);
        if kind == RGN_ERROR || kind == NULLREGION {
            let _ = DeleteObject(rgn);
            return None;
        }
        let mut r = RECT::default();
        let box_kind = GetRgnBox(rgn, &mut r);
        if box_kind == NULLREGION || r.right <= r.left || r.bottom <= r.top {
            let _ = DeleteObject(rgn);
            return None;
        }
        Some(rgn)
    }
}

fn query_original_appbar_state() -> Option<usize> {
    unsafe {
        if let Some(tray) = find_explorer_shell_tray_wnd() {
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: tray,
                ..Default::default()
            };
            return Some(SHAppBarMessage(ABM_GETSTATE, &mut abd));
        }
    }
    None
}

unsafe fn is_taskbar_owned_tooltip(hwnd: HWND, cls: &str) -> bool {
    if !IsWindowVisible(hwnd).as_bool() || !cls.eq_ignore_ascii_case("tooltips_class32") {
        return false;
    }
    let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
    if owner.0.is_null() {
        return false;
    }
    let owner_cls = window_class_name(owner);
    owner_cls == "Shell_TrayWnd" || owner_cls == "Shell_SecondaryTrayWnd"
}

/// Checks whether `hwnd` already has an empty window region (`NULLREGION` or zero-area box).
unsafe fn is_window_region_empty(hwnd: HWND) -> bool {
    let probe = CreateRectRgn(0, 0, 0, 0);
    if probe.0.is_null() {
        return false;
    }
    let kind = GetWindowRgn(hwnd, probe);
    let empty = if kind == NULLREGION {
        true
    } else if kind != RGN_ERROR {
        let mut r = RECT::default();
        let box_kind = GetRgnBox(probe, &mut r);
        box_kind == NULLREGION || r.right <= r.left || r.bottom <= r.top
    } else {
        false
    };
    let _ = DeleteObject(probe);
    empty
}

/// Hides a native Windows taskbar window visually & from mouse hit-testing via an empty
/// `0×0` window region while keeping `WS_VISIBLE` and `IsWindowEnabled` true.
/// On Windows 11 24H2, calling `ShowWindow(Shell_TrayWnd, SW_HIDE)` breaks mouse input on
/// File Explorer's WinUI 3 XAML header (`Microsoft.UI.Content.DesktopChildSiteBridge`).
unsafe fn hide_taskbar_window(hwnd: HWND) {
    if !IsWindowEnabled(hwnd).as_bool() {
        let _ = EnableWindow(hwnd, true);
    }
    if !IsWindowVisible(hwnd).as_bool() {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    let empty = CreateRectRgn(0, 0, 0, 0);
    if !empty.0.is_null() && SetWindowRgn(hwnd, empty, true) == 0 {
        let _ = DeleteObject(empty);
    }
}

unsafe fn ensure_taskbar_window_hidden(hwnd: HWND) {
    let need_enable = !IsWindowEnabled(hwnd).as_bool();
    let need_show = !IsWindowVisible(hwnd).as_bool();
    let need_rgn = !is_window_region_empty(hwnd);
    if need_enable || need_show || need_rgn {
        hide_taskbar_window(hwnd);
    }
}

unsafe fn restore_taskbar_window(hwnd: HWND, saved_rgn: Option<HRGN>) {
    if let Some(orig) = saved_rgn {
        let copy = CreateRectRgn(0, 0, 0, 0);
        if !copy.0.is_null() {
            if CombineRgn(copy, orig, HRGN::default(), RGN_COPY) != RGN_ERROR
                && SetWindowRgn(hwnd, copy, true) != 0
            {
                // Ownership of `copy` transferred to Windows.
            } else {
                let _ = DeleteObject(copy);
                if is_window_region_empty(hwnd) {
                    let _ = SetWindowRgn(hwnd, HRGN::default(), true);
                }
            }
        }
    } else if is_window_region_empty(hwnd) {
        let _ = SetWindowRgn(hwnd, HRGN::default(), true);
    }
    let _ = EnableWindow(hwnd, true);
    let _ = ShowWindow(hwnd, SW_SHOW);
}

unsafe extern "system" fn hide_secondary_proc(hwnd: HWND, _armed_lparam: LPARAM) -> BOOL {
    let cls = window_class_name(hwnd);
    if cls == "Shell_SecondaryTrayWnd" {
        hide_taskbar_window(hwnd);
    } else if is_taskbar_owned_tooltip(hwnd, &cls) {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    BOOL(1)
}

unsafe extern "system" fn keep_hidden_secondary_proc(hwnd: HWND, _armed_lparam: LPARAM) -> BOOL {
    let cls = window_class_name(hwnd);
    if cls == "Shell_SecondaryTrayWnd" {
        ensure_taskbar_window_hidden(hwnd);
    } else if is_taskbar_owned_tooltip(hwnd, &cls) {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    BOOL(1)
}

unsafe extern "system" fn show_secondary_proc(hwnd: HWND, _: LPARAM) -> BOOL {
    if window_class_name(hwnd) == "Shell_SecondaryTrayWnd" {
        restore_taskbar_window(hwnd, None);
    }
    BOOL(1)
}

fn create_named_manual_event(name: &str) -> Option<HANDLE> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { CreateEventW(None, true, false, PCWSTR(wide.as_ptr())).ok() }
}

fn spawn_watchdog(
    original_appbar_state: Option<usize>,
) -> (bool, Option<HANDLE>, Option<HANDLE>) {
    let Ok(exe) = std::env::current_exe() else {
        return (false, None, None);
    };
    let pid = std::process::id();
    let ready_name = format!("Local\\ChalzDock_WatchdogReady_{pid}");
    let dirty_name = format!("Local\\ChalzDock_AppBarDirty_{pid}");
    let clean_name = format!("Local\\ChalzDock_CleanExit_{pid}");

    let Some(ready_ev) = create_named_manual_event(&ready_name) else {
        return (false, None, None);
    };
    let Some(dirty_ev) = create_named_manual_event(&dirty_name) else {
        unsafe {
            let _ = CloseHandle(ready_ev);
        }
        return (false, None, None);
    };
    let Some(clean_ev) = create_named_manual_event(&clean_name) else {
        unsafe {
            let _ = CloseHandle(ready_ev);
            let _ = CloseHandle(dirty_ev);
        }
        return (false, None, None);
    };

    let orig_arg = original_appbar_state
        .map(|s| s.to_string())
        .unwrap_or_else(|| "none".to_string());

    unsafe {
        let spawned = Command::new(exe)
            .arg("--watchdog")
            .arg(pid.to_string())
            .arg(orig_arg)
            .arg(&ready_name)
            .arg(&dirty_name)
            .arg(&clean_name)
            .spawn()
            .is_ok();
        let armed = if spawned {
            WaitForSingleObject(ready_ev, 1500) == WAIT_OBJECT_0
        } else {
            false
        };
        let _ = CloseHandle(ready_ev);
        if armed {
            (true, Some(dirty_ev), Some(clean_ev))
        } else {
            let _ = CloseHandle(dirty_ev);
            let _ = CloseHandle(clean_ev);
            (false, None, None)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct WatchdogArgs {
    pid: u32,
    orig_state: Option<usize>,
    ready_event: Option<String>,
    dirty_event: Option<String>,
    clean_event: Option<String>,
}

fn parse_watchdog_args<I>(args: I) -> Option<WatchdogArgs>
where
    I: IntoIterator<Item = String>,
{
    let mut it = args.into_iter();
    if it.next().as_deref() != Some("--watchdog") {
        return None;
    }
    let pid: u32 = it.next().and_then(|s| s.parse().ok()).filter(|&p| p > 0)?;
    let orig_state = it.next().and_then(|s| s.parse().ok());
    Some(WatchdogArgs {
        pid,
        orig_state,
        ready_event: it.next(),
        dirty_event: it.next(),
        clean_event: it.next(),
    })
}

const SYNCHRONIZE_RIGHT: SYNCHRONIZATION_ACCESS_RIGHTS = SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000);

fn open_sync_event(name: &str) -> Option<HANDLE> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { OpenEventW(SYNCHRONIZE_RIGHT, false, PCWSTR(wide.as_ptr())).ok() }
}

fn is_event_signaled(ev: Option<HANDLE>) -> bool {
    let Some(h) = ev else {
        return false;
    };
    unsafe { WaitForSingleObject(h, 0) == WAIT_OBJECT_0 }
}

fn signal_ready_event(event_name: &str) {
    let wide: Vec<u16> = event_name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(wide.as_ptr())) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
}

fn restore_native_taskbar_on_crash(restore_appbar_state: Option<usize>) {
    unsafe {
        if let Some(tray) = find_explorer_shell_tray_wnd() {
            if let Some(orig_state) = restore_appbar_state {
                let mut abd = APPBARDATA {
                    cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                    hWnd: tray,
                    lParam: LPARAM(orig_state as isize),
                    ..Default::default()
                };
                SHAppBarMessage(ABM_SETSTATE, &mut abd);
            }
            restore_taskbar_window(tray, None);
        }
        let _ = EnumWindows(Some(show_secondary_proc), LPARAM(0));
    }
}

/// Runs lightweight crash-recovery watchdog mode when invoked with `--watchdog`.
/// Returns `true` if the current process ran as watchdog and should exit immediately.
pub fn maybe_run_watchdog_mode() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|s| s.as_str()) != Some("--watchdog") {
        return false;
    }
    let Some(cfg) = parse_watchdog_args(args) else {
        return true;
    };
    let (dirty_handle, clean_handle) = unsafe {
        let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, cfg.pid) else {
            return true;
        };
        let dirty = cfg.dirty_event.as_deref().and_then(open_sync_event);
        let clean = cfg.clean_event.as_deref().and_then(open_sync_event);
        if let Some(ref ev_name) = cfg.ready_event {
            signal_ready_event(ev_name);
        }
        WaitForSingleObject(handle, INFINITE);
        let _ = CloseHandle(handle);
        (dirty, clean)
    };

    if !is_event_signaled(clean_handle) {
        let restore_state = if is_event_signaled(dirty_handle) {
            cfg.orig_state
        } else {
            None
        };
        restore_native_taskbar_on_crash(restore_state);
    }

    unsafe {
        if let Some(h) = dirty_handle {
            let _ = CloseHandle(h);
        }
        if let Some(h) = clean_handle {
            let _ = CloseHandle(h);
        }
    }
    true
}

pub fn window_class_name(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut buf);
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

pub fn is_window_cloaked(hwnd: HWND) -> bool {
    unsafe {
        let mut cloaked: u32 = 0;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

fn has_taskbar_button(hwnd: HWND) -> bool {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let app = (ex & WS_EX_APPWINDOW.0) != 0;
        let no_act = (ex & WS_EX_NOACTIVATE.0) != 0;
        let tool = (ex & WS_EX_TOOLWINDOW.0) != 0;
        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
        if owner.0.is_null() {
            (!no_act || app) && !tool
        } else {
            app
        }
    }
}

/// Pure testable geometry rule: zoomed/maximized desktop windows (including custom-chrome apps
/// like Zeron/Spotify/Discord whose maximized DWM border extends ~8px past the monitor edges)
/// are NEVER treated as exclusive fullscreen games.
pub fn is_fullscreen_bounds(
    rect: RECT,
    is_zoomed: bool,
    style: u32,
    monitor: RECT,
    work: RECT,
) -> bool {
    let covers_monitor = rect.left <= monitor.left + 2
        && rect.top <= monitor.top + 2
        && rect.right >= monitor.right - 2
        && rect.bottom >= monitor.bottom - 2;
    if !covers_monitor {
        return false;
    }
    let work_near_monitor = (work.left - monitor.left).abs() <= 2
        && (work.top - monitor.top).abs() <= 2
        && (work.right - monitor.right).abs() <= 2
        && (work.bottom - monitor.bottom).abs() <= 2;

    if work_near_monitor && is_zoomed {
        return false;
    }
    let has_maximized_frame = rect.left <= monitor.left - 4
        && rect.top <= monitor.top - 4
        && rect.right >= monitor.right + 4;
    let has_window_chrome = (style & WS_THICKFRAME.0) != 0 || (style & WS_CAPTION.0) != 0;
    if has_maximized_frame || has_window_chrome {
        return false;
    }
    true
}

/// Returns true only when a true fullscreen app (game / F11 video) covers the primary monitor.
pub fn is_any_true_fullscreen_on_primary() -> bool {
    is_any_true_fullscreen_on_monitor(primary_monitor().bounds, &[])
}

pub fn is_any_true_fullscreen_on_monitor(bounds: RECT, ignore_hwnds: &[HWND]) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null()
            || ignore_hwnds.contains(&fg)
            || !IsWindowVisible(fg).as_bool()
            || IsIconic(fg).as_bool()
        {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        let root = GetAncestor(fg, GA_ROOTOWNER);
        let target = if !root.0.is_null() { root } else { fg };
        if ignore_hwnds.contains(&target)
            || is_window_cloaked(target)
            || !has_taskbar_button(target)
        {
            return false;
        }
        let ex = GetWindowLongPtrW(target, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TRANSPARENT.0) != 0 {
            return false;
        }
        let cls = window_class_name(target);
        if matches!(
            cls.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow"
        ) {
            return false;
        }
        let hmon = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
        let Some(info) = monitor_info(hmon) else {
            return false;
        };
        if info.rcMonitor != bounds {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(target, &mut rect).is_err() {
            return false;
        }
        let style = GetWindowLongPtrW(target, GWL_STYLE) as u32;
        is_fullscreen_bounds(
            rect,
            IsZoomed(target).as_bool(),
            style,
            info.rcMonitor,
            info.rcWork,
        )
    }
}

/// Checks if any visible, non-minimized foreign app window on the primary monitor is maximized
/// (for Smart Auto-Hide). Restored/floating windows and minimized apps keep the Dock & Island visible.
#[allow(dead_code)]
pub fn any_maximized_app_on_primary() -> bool {
    struct Ctx {
        primary_hmon: isize,
        mon: RECT,
        own_pid: u32,
        maximized: bool,
    }
    unsafe extern "system" fn proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if ctx.maximized {
            return BOOL(0);
        }
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || is_window_cloaked(hwnd) {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.own_pid || !has_taskbar_button(hwnd) {
            return BOOL(1);
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TRANSPARENT.0) != 0 {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        if matches!(
            cls.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow"
        ) {
            return BOOL(1);
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.0 as isize != ctx.primary_hmon {
            return BOOL(1);
        }
        if IsZoomed(hwnd).as_bool() {
            ctx.maximized = true;
            return BOOL(0);
        }
        // Also recognize custom-chrome maximized windows (e.g., Electron/Zeron with -8px DWM frame)
        let mut r = RECT::default();
        let got_dwm = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok();
        if !got_dwm && GetWindowRect(hwnd, &mut r).is_err() {
            return BOOL(1);
        }
        let mon_w = (ctx.mon.right - ctx.mon.left).max(1);
        let mon_h = (ctx.mon.bottom - ctx.mon.top).max(1);
        let win_w = r.right - r.left;
        let win_h = r.bottom - r.top;
        if win_w * 100 >= mon_w * 96 && win_h * 100 >= mon_h * 92 {
            ctx.maximized = true;
            return BOOL(0);
        }
        BOOL(1)
    }

    let primary_hmon = unsafe {
        MonitorFromPoint(
            windows::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    let mon = primary_monitor().bounds;
    let mut ctx = Ctx {
        primary_hmon: primary_hmon.0 as isize,
        mon,
        own_pid: std::process::id(),
        maximized: false,
    };
    unsafe {
        let _ = EnumWindows(Some(proc), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.maximized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_tray_never_belongs_to_this_process() {
        if let Some(hwnd) = find_explorer_shell_tray_wnd() {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            assert_ne!(pid, 0);
            assert_ne!(pid, std::process::id());
        }
    }

    fn monitor(left: i32, top: i32) -> MonitorMetrics {
        let bounds = RECT {
            left,
            top,
            right: left + 100,
            bottom: top + 80,
        };
        MonitorMetrics {
            bounds,
            work: bounds,
        }
    }

    fn check_all_edges(monitors: &[MonitorMetrics]) {
        for monitor in monitors {
            let r = monitor.bounds;
            let (x, y) = (r.left + 50, r.top + 40);
            for (pos, edge, inward) in [
                (DockPosition::Bottom, (x, r.bottom - 1), (0, -1)),
                (DockPosition::Top, (x, r.top), (0, 1)),
                (DockPosition::Left, (r.left, y), (1, 0)),
                (DockPosition::Right, (r.right - 1, y), (-1, 0)),
            ] {
                for offset in [-1, 0, 1, 2] {
                    let pt = POINT {
                        x: edge.0 + inward.0 * offset,
                        y: edge.1 + inward.1 * offset,
                    };
                    let hit = monitor_at_dock_edge(pt, pos, monitors, 2);
                    assert_eq!(
                        hit.map(|m| m.bounds),
                        (0..2).contains(&offset).then_some(r),
                        "{pos:?} at {pt:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn dock_edges_respect_side_by_side_monitor_spans() {
        check_all_edges(&[monitor(0, 0), monitor(-100, 0)]);
    }

    #[test]
    fn dock_edges_respect_stacked_monitor_spans() {
        check_all_edges(&[monitor(0, 0), monitor(0, -80)]);
    }

    #[test]
    fn dock_edges_ignore_gaps_and_nonpositive_bands() {
        let monitors = [monitor(0, 0), monitor(100, 30)];
        let gap = POINT { x: 110, y: 0 };
        assert!(monitor_at_dock_edge(gap, DockPosition::Top, &monitors, 2).is_none());
        for width in [0, -1] {
            assert!(
                monitor_at_dock_edge(POINT::default(), DockPosition::Left, &monitors, width)
                    .is_none()
            );
        }
    }

    #[test]
    fn zoomed_borderless_window_is_not_fullscreen_under_smart_autohide() {
        let mon = RECT { left: 0, top: 0, right: 1366, bottom: 768 };
        let work = mon; // Smart Auto-Hide
        // Maximized Spotify / Chrome (IsZoomed = true)
        assert!(!is_fullscreen_bounds(mon, true, 0, mon, work));
        // Maximized custom-chrome window like Zeron (-8px DWM border, IsZoomed = false)
        let zeron_max = RECT { left: -8, top: -8, right: 1374, bottom: 776 };
        assert!(!is_fullscreen_bounds(zeron_max, false, 0, mon, work));
        // True fullscreen game / F11 video (exact monitor bounds, no frame/caption, not zoomed)
        assert!(is_fullscreen_bounds(mon, false, 0, mon, work));
    }

    #[test]
    fn deferred_hide_waits_for_pause_expiry_then_applies_once() {
        let t0 = Instant::now();
        let mut pause = TaskbarPauseState::default();
        assert!(!pause.is_paused(t0));
        assert_eq!(pause.request_hide(true, t0), Some(true));
        assert_eq!(pause.poll_keep_hidden(t0), KeepHiddenAction::KeepHidden);

        // Start 6-second Win+B pause
        pause.pause_for(Duration::from_secs(6), t0);
        assert!(pause.is_paused(t0 + Duration::from_secs(2)));
        assert_eq!(
            pause.poll_keep_hidden(t0 + Duration::from_secs(2)),
            KeepHiddenAction::Paused
        );

        // User toggles Smart Auto-Hide during pause -> deferred cleanly
        assert_eq!(pause.request_hide(true, t0 + Duration::from_secs(3)), None);
        assert_eq!(
            pause.poll_keep_hidden(t0 + Duration::from_secs(4)),
            KeepHiddenAction::Paused
        );

        // Pause expires -> deferred hide applies once, subsequent polls return KeepHidden
        assert_eq!(
            pause.poll_keep_hidden(t0 + Duration::from_secs(6)),
            KeepHiddenAction::ApplyDeferredHide(true)
        );
        assert_eq!(
            pause.poll_keep_hidden(t0 + Duration::from_secs(7)),
            KeepHiddenAction::KeepHidden
        );
    }

    #[test]
    fn immediate_toggle_after_pause_expiry_clears_stale_deferred_toggle() {
        let t0 = Instant::now();
        let mut pause = TaskbarPauseState::default();
        pause.pause_for(Duration::from_secs(6), t0);

        // Toggle true during pause -> deferred
        assert_eq!(pause.request_hide(true, t0 + Duration::from_secs(2)), None);

        // Pause expires, then immediate toggle false happens BEFORE keep_hidden polls
        assert_eq!(
            pause.request_hide(false, t0 + Duration::from_secs(7)),
            Some(false)
        );

        // Subsequent poll must NOT reapply stale deferred true
        assert_eq!(
            pause.poll_keep_hidden(t0 + Duration::from_secs(8)),
            KeepHiddenAction::KeepHidden
        );
    }

    #[test]
    fn parses_self_hosted_watchdog_arguments_cleanly() {
        assert_eq!(parse_watchdog_args(Vec::<String>::new()), None);
        assert_eq!(parse_watchdog_args(["--settings".into()]), None);
        assert_eq!(parse_watchdog_args(["--watchdog".into(), "0".into()]), None);
        assert_eq!(
            parse_watchdog_args([
                "--watchdog".into(),
                "4242".into(),
                "1".into(),
                "rdy".into(),
                "drt".into(),
                "cln".into(),
            ]),
            Some(WatchdogArgs {
                pid: 4242,
                orig_state: Some(1),
                ready_event: Some("rdy".into()),
                dirty_event: Some("drt".into()),
                clean_event: Some("cln".into()),
            })
        );
    }
}
