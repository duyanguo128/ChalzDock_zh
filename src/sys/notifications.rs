use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::{Interface, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, BOOL, HMODULE, HWND, LPARAM, WAIT_FAILED, WPARAM,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumWindows, GetAncestor, GetClassNameW, GetWindowLongPtrW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, MsgWaitForMultipleObjectsEx, PeekMessageW,
    PostThreadMessageW, ShowWindowAsync, CHILDID_SELF, EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW,
    GA_ROOT, GWL_EXSTYLE, MSG, MWMO_INPUTAVAILABLE, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE,
    QS_ALLINPUT, SW_HIDE, SW_SHOWNOACTIVATE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_APP, WM_QUIT, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
};

const DB_NAME: &str = "wpndatabase.db";
const QUEUE_LIMIT: usize = 16;
const AVATAR_SIZE: u32 = 64;
const MAX_AVATAR_CANDIDATES: usize = 4;
const MAX_SOURCE_IMAGE_SIZE: u32 = 4096;
const HIDDEN_WINDOW_LIMIT: usize = 16;
const ASYNC_HIDE_GRACE: Duration = Duration::from_millis(500);
const IMAGE_LIMIT: u64 = 2 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const WM_NOTIFICATION_WAKE: u32 = WM_APP;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemNotification {
    pub id: i64,
    pub event_id: u64,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub avatar_bgra: Option<(u32, u32, Vec<u8>)>,
    pub received_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedToast {
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub image_paths: Vec<PathBuf>,
}

pub struct NotificationService {
    state: Arc<ServiceState>,
    worker: Option<JoinHandle<()>>,
}

struct ServiceState {
    enabled: AtomicBool,
    suppress_native: AtomicBool,
    stopping: AtomicBool,
    ingestion_healthy: AtomicBool,
    needs_rebaseline: AtomicBool,
    restore_requested: AtomicBool,
    worker_thread_id: AtomicU32,
    queue: Mutex<VecDeque<SystemNotification>>,
}

impl ServiceState {
    fn new(enabled: bool, suppress_native: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            suppress_native: AtomicBool::new(suppress_native),
            stopping: AtomicBool::new(false),
            ingestion_healthy: AtomicBool::new(false),
            needs_rebaseline: AtomicBool::new(true),
            restore_requested: AtomicBool::new(false),
            worker_thread_id: AtomicU32::new(0),
            queue: Mutex::new(VecDeque::with_capacity(QUEUE_LIMIT)),
        }
    }

    fn set_enabled(&self, enabled: bool) {
        let Ok(mut queue) = self.queue.lock() else {
            return;
        };
        if enabled != self.enabled.load(SeqCst) {
            self.ingestion_healthy.store(false, SeqCst);
            self.needs_rebaseline.store(true, SeqCst);
            queue.clear();
            if !enabled {
                self.restore_requested.store(true, SeqCst);
            }
            self.enabled.store(enabled, SeqCst);
        }
    }

    fn can_suppress(&self) -> bool {
        self.enabled.load(SeqCst)
            && self.suppress_native.load(SeqCst)
            && self.ingestion_healthy.load(SeqCst)
            && !self.stopping.load(SeqCst)
            && !self.restore_requested.load(SeqCst)
    }
}

impl NotificationService {
    pub fn start(enabled: bool, suppress_native: bool) -> Self {
        let state = Arc::new(ServiceState::new(enabled, suppress_native));
        let worker_state = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("windows-notifications".into())
            .spawn(move || watch_notifications(worker_state))
            .ok();
        Self { state, worker }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.state.set_enabled(enabled);
        self.wake_worker();
    }

    pub fn set_suppress_native(&self, suppress: bool) {
        self.state.suppress_native.store(suppress, SeqCst);
        if !suppress {
            self.state.restore_requested.store(true, SeqCst);
        }
        self.wake_worker();
    }

    fn wake_worker(&self) {
        let thread_id = self.state.worker_thread_id.load(SeqCst);
        if thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(thread_id, WM_NOTIFICATION_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn drain(&self) -> Vec<SystemNotification> {
        self.state
            .queue
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
    }
}

impl Drop for NotificationService {
    fn drop(&mut self) {
        self.state.stopping.store(true, SeqCst);
        self.wake_worker();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct ComApartment;

impl ComApartment {
    fn initialize() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()? };
        Some(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn watch_notifications(state: Arc<ServiceState>) {
    // Create the message queue before publishing the thread ID so settings changes can wake it.
    unsafe {
        let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
        state.worker_thread_id.store(GetCurrentThreadId(), SeqCst);
    }
    TOAST_WINDOWS.with(|windows| {
        windows.replace(Some(ToastWindows::new(Arc::clone(&state))));
    });
    let apartment = ComApartment::initialize();
    let wic = apartment.as_ref().and_then(|_| unsafe {
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()
    });
    let sqlite = Sqlite::load();
    let source = std::env::var_os("LOCALAPPDATA").map(|path| {
        PathBuf::from(path)
            .join(r"Microsoft\Windows\Notifications")
            .join(DB_NAME)
    });
    let mut watermark = 0;
    let mut next_poll = Instant::now();

    while !state.stopping.load(SeqCst) {
        service_toast_messages(&state, false);
        let now = Instant::now();
        if now >= next_poll {
            next_poll = now + POLL_INTERVAL;
            if state.enabled.load(SeqCst) {
                if let (Some(sqlite), Some(source)) = (&sqlite, &source) {
                    poll(sqlite, source, &state, &mut watermark, wic.as_ref());
                }
            }
            service_toast_messages(&state, true);
        }
        if !state.stopping.load(SeqCst) {
            let remaining = next_poll.saturating_duration_since(Instant::now());
            // Round up to avoid spinning over the sub-millisecond remainder.
            let timeout = remaining.as_micros().div_ceil(1_000) as u32;
            let result = unsafe {
                MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            };
            if result == WAIT_FAILED {
                thread::sleep(remaining);
            }
        }
    }
    state.worker_thread_id.store(0, SeqCst);
    TOAST_WINDOWS.with(|windows| drop(windows.take()));
}

fn poll(
    sqlite: &Sqlite,
    source: &Path,
    state: &ServiceState,
    watermark: &mut i64,
    wic: Option<&IWICImagingFactory>,
) {
    if !state.enabled.load(SeqCst) {
        return;
    }
    let rebaseline = state.needs_rebaseline.swap(false, SeqCst);
    let Some((new_id, toasts)) = query_poll(sqlite, source, *watermark, rebaseline) else {
        state.ingestion_healthy.store(false, SeqCst);
        if rebaseline {
            state.needs_rebaseline.store(true, SeqCst);
        }
        return;
    };

    // Decode after closing SQLite so filesystem or codec latency never holds a read transaction.
    let received_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut notifications = Vec::with_capacity(toasts.len());
    for (id, toast) in toasts {
        if state.stopping.load(SeqCst) {
            break;
        }
        service_toast_messages(state, false);
        notifications.push(SystemNotification {
            id,
            event_id: 0,
            app_name: toast.app_name,
            title: toast.title,
            body: toast.body,
            received_unix,
            avatar_bgra: wic.and_then(|wic| load_avatar(wic, &toast.image_paths, state)),
        });
    }

    if let Ok(mut queue) = state.queue.lock() {
        if state.stopping.load(SeqCst)
            || !state.enabled.load(SeqCst)
            || state.needs_rebaseline.load(SeqCst)
        {
            return;
        }
        if rebaseline {
            queue.clear();
        }
        for notification in notifications {
            if queue.len() == QUEUE_LIMIT {
                queue.pop_front();
            }
            queue.push_back(notification);
        }
        *watermark = new_id;
        state.ingestion_healthy.store(true, SeqCst);
    }
}

fn query_poll(
    sqlite: &Sqlite,
    source: &Path,
    watermark: i64,
    rebaseline: bool,
) -> Option<(i64, Vec<(i64, ParsedToast)>)> {
    let db = sqlite.open(source)?;
    if rebaseline {
        let mut stmt = db.prepare(c"SELECT COALESCE(MAX(Id), 0) FROM Notification")?;
        return (stmt.step() == SQLITE_ROW).then(|| (stmt.int64(0), Vec::new()));
    }

    const QUERY: &CStr = c"SELECT n.Id, n.ArrivalTime, h.PrimaryId, n.Payload \
        FROM Notification n LEFT JOIN NotificationHandler h ON n.HandlerId = h.RecordId \
        WHERE n.Type IN ('toast', 'toastCondensed') AND n.Id > ?1 ORDER BY n.Id ASC LIMIT 16";
    let mut stmt = db.prepare(QUERY)?;
    if !stmt.bind_id(watermark) {
        return None;
    }
    let mut newest_id = watermark;
    let mut toasts = Vec::new();
    loop {
        match stmt.step() {
            SQLITE_DONE => return Some((newest_id, toasts)),
            SQLITE_ROW => {}
            _ => return None,
        }
        newest_id = stmt.int64(0);
        let primary_id = stmt.text(2);
        let xml = payload_xml(&stmt.blob(3));
        if let Some(toast) = parse_toast_xml(&xml, &primary_id) {
            toasts.push((newest_id, toast));
        }
    }
}

fn payload_xml(bytes: &[u8]) -> String {
    let xml = if let Some(utf16) = bytes
        .strip_prefix(&[0xff, 0xfe])
        .or_else(|| (bytes.starts_with(&[b'<', 0])).then_some(bytes))
    {
        let units: Vec<_> = utf16
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    xml.replace('\0', " ")
}

fn read_image(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > IMAGE_LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(IMAGE_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() as u64 <= IMAGE_LIMIT).then_some(bytes)
}

fn load_avatar(
    wic: &IWICImagingFactory,
    paths: &[PathBuf],
    state: &ServiceState,
) -> Option<(u32, u32, Vec<u8>)> {
    for path in paths.iter().take(MAX_AVATAR_CANDIDATES) {
        if state.stopping.load(SeqCst) {
            return None;
        }
        service_toast_messages(state, false);
        if let Some(avatar) = read_image(path).and_then(|bytes| decode_avatar(wic, &bytes)) {
            return Some(avatar);
        }
    }
    None
}

fn decode_avatar(wic: &IWICImagingFactory, bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).ok()?;
        if width == 0
            || height == 0
            || width > MAX_SOURCE_IMAGE_SIZE
            || height > MAX_SOURCE_IMAGE_SIZE
        {
            return None;
        }
        let longest = width.max(height);
        let source: IWICBitmapSource = if longest > AVATAR_SIZE {
            let scale = |pixels: u32| {
                ((u64::from(pixels) * u64::from(AVATAR_SIZE)) / u64::from(longest)).max(1) as u32
            };
            (width, height) = (scale(width), scale(height));
            let scaler = wic.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&frame, width, height, WICBitmapInterpolationModeFant)
                .ok()?;
            scaler.cast().ok()?
        } else {
            frame.cast().ok()?
        };

        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let stride = width * 4;
        let mut pixels = vec![0; (stride * height) as usize];
        converter
            .CopyPixels(ptr::null(), stride, &mut pixels)
            .ok()?;
        Some((width, height, pixels))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct HiddenToast {
    hwnd: isize,
    pid: u32,
    hidden_at: Instant,
    observed_hidden: bool,
}

impl HiddenToast {
    fn new(window: HWND, pid: u32, now: Instant) -> Self {
        Self {
            hwnd: window.0 as isize,
            pid,
            hidden_at: now,
            observed_hidden: false,
        }
    }

    fn window(self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    fn matches(self, other: Self) -> bool {
        self.hwnd == other.hwnd && self.pid == other.pid
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastWindowProbe {
    Closed,
    Hidden,
    Visible,
}

fn reconcile_hidden_toasts(
    hidden: &mut Vec<HiddenToast>,
    now: Instant,
    mut probe: impl FnMut(HiddenToast) -> ToastWindowProbe,
) {
    hidden.retain_mut(|toast| match probe(*toast) {
        ToastWindowProbe::Closed => false,
        ToastWindowProbe::Hidden => {
            toast.observed_hidden = true;
            true
        }
        ToastWindowProbe::Visible => {
            !toast.observed_hidden && now.saturating_duration_since(toast.hidden_at) < ASYNC_HIDE_GRACE
        }
    });
}

const TOAST_CLASS: &str = "Windows.UI.Core.CoreWindow";
const TOAST_STYLES: u32 = WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0;

fn is_toast_title(title: &[u16]) -> bool {
    // Match complete titles so other notification and shell surfaces are left alone.
    matches!(
        String::from_utf16_lossy(title).to_lowercase().as_str(),
        "new notification"
            | "toast"
            | "neue benachrichtigung"
            | "nouvelle notification"
            | "nueva notificación"
            | "nuova notifica"
            | "nova notificação"
            | "新しい通知"
            | "새 알림"
            | "新通知"
    )
}

fn toast_window_pid(window: HWND) -> Option<u32> {
    unsafe {
        let mut class = [0; 64];
        let class_len = GetClassNameW(window, &mut class) as usize;
        if !class[..class_len]
            .iter()
            .copied()
            .eq(TOAST_CLASS.encode_utf16())
            || GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & TOAST_STYLES != TOAST_STYLES
            || GetAncestor(window, GA_ROOT) != window
        {
            return None;
        }
        let mut title = [0; 64];
        let title_len = GetWindowTextW(window, &mut title) as usize;
        if !is_toast_title(&title[..title_len]) {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        (pid != 0).then_some(pid)
    }
}

fn matching_toast(window: HWND) -> Option<HiddenToast> {
    let pid = toast_window_pid(window)?;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0; 1024];
        let mut len = path.len() as u32;
        let found = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(process);
        if !found
            || !String::from_utf16_lossy(&path[..len as usize])
                .rsplit('\\')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("ShellExperienceHost.exe"))
            || toast_window_pid(window) != Some(pid)
        {
            return None;
        }
        Some(HiddenToast::new(window, pid, Instant::now()))
    }
}

struct ToastHook(HWINEVENTHOOK);

impl ToastHook {
    fn install() -> Self {
        // The range also includes DESTROY, which the callback filters out.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_SHOW,
                None,
                Some(on_toast_window_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        Self(hook)
    }
}

impl Drop for ToastHook {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(self.0);
            }
        }
    }
}

struct ToastWindows {
    state: Arc<ServiceState>,
    hook: Option<ToastHook>,
    hidden: Vec<HiddenToast>,
}

thread_local! {
    // WinEvent delivery and the sweep run on the same thread. The fallible mutable borrow
    // lets a reentrant Win32 callback defer its work to the next event or fallback sweep.
    static TOAST_WINDOWS: RefCell<Option<ToastWindows>> = const { RefCell::new(None) };
}

unsafe extern "system" fn on_toast_window_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
        && matches!(event, EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW)
    {
        let _ = TOAST_WINDOWS.try_with(|slot| {
            if let Ok(mut slot) = slot.try_borrow_mut() {
                if let Some(windows) = slot.as_mut() {
                    windows.hide_if_toast(window);
                }
            }
        });
    }
}

fn service_toast_messages(state: &ServiceState, sweep: bool) {
    let mut message = MSG::default();
    // Bound the batch so a busy message queue cannot postpone ingestion or shutdown.
    for _ in 0..64 {
        if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            break;
        }
        if message.message == WM_QUIT {
            state.stopping.store(true, SeqCst);
            break;
        }
        unsafe { DispatchMessageW(&message) };
    }
    TOAST_WINDOWS.with(|slot| {
        if let Some(windows) = slot.borrow_mut().as_mut() {
            windows.sync(sweep);
        }
    });
}

impl ToastWindows {
    fn new(state: Arc<ServiceState>) -> Self {
        Self {
            state,
            hook: None,
            hidden: Vec::new(),
        }
    }

    fn reconcile_hidden(&mut self) {
        let now = Instant::now();
        reconcile_hidden_toasts(&mut self.hidden, now, |toast| {
            let window = toast.window();
            if !unsafe { IsWindow(window) }.as_bool() || toast_window_pid(window) != Some(toast.pid) {
                ToastWindowProbe::Closed
            } else if unsafe { IsWindowVisible(window) }.as_bool() {
                ToastWindowProbe::Visible
            } else {
                ToastWindowProbe::Hidden
            }
        });
    }

    fn sync(&mut self, sweep: bool) {
        self.reconcile_hidden();
        if self.state.restore_requested.swap(false, SeqCst) || !self.state.can_suppress() {
            self.restore();
        }
        if !self.state.can_suppress() {
            drop(self.hook.take());
            return;
        }
        let hook_needed = self.hook.is_none();
        self.hook.get_or_insert_with(ToastHook::install);
        if !self.hidden.is_empty() && crate::shell::taskbar::is_any_true_fullscreen_on_primary() {
            self.restore();
        } else if hook_needed || sweep {
            self.sweep();
        }
    }

    fn hide_if_toast(&mut self, window: HWND) {
        if !self.state.can_suppress() || !unsafe { IsWindowVisible(window) }.as_bool() {
            return;
        }
        let Some(toast) = matching_toast(window) else {
            return;
        };
        if crate::shell::taskbar::is_any_true_fullscreen_on_primary() {
            self.restore();
            return;
        }
        let existing = self.hidden.iter().position(|h| h.matches(toast));
        if existing.is_none() && self.hidden.len() >= HIDDEN_WINDOW_LIMIT {
            self.reconcile_hidden();
        }
        if (existing.is_none() && self.hidden.len() >= HIDDEN_WINDOW_LIMIT)
            || !self.state.can_suppress()
        {
            return;
        }
        // Non-blocking async hide so a hung ShellExperienceHost can never stall this worker.
        let posted = unsafe { ShowWindowAsync(window, SW_HIDE) }.as_bool();
        if posted {
            if let Some(idx) = existing {
                self.hidden[idx].hidden_at = toast.hidden_at;
                self.hidden[idx].observed_hidden = false;
            } else {
                self.hidden.push(toast);
            }
        }
    }

    fn sweep(&mut self) {
        unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
            let windows = unsafe { &mut *(data.0 as *mut ToastWindows) };
            if !windows.state.can_suppress() {
                return BOOL(0);
            }
            windows.hide_if_toast(window);
            BOOL(1)
        }

        self.reconcile_hidden();
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM((self as *mut Self) as isize));
        }
    }

    fn restore(&mut self) {
        self.reconcile_hidden();
        for toast in self.hidden.drain(..) {
            let window = toast.window();
            // The executable was verified when the window was hidden. Recheck its
            // identity and signature before showing anything on a potentially reused HWND.
            if unsafe { IsWindow(window) }.as_bool() && toast_window_pid(window) == Some(toast.pid) {
                unsafe {
                    let _ = ShowWindowAsync(window, SW_SHOWNOACTIVATE);
                }
            }
        }
    }
}

impl Drop for ToastWindows {
    fn drop(&mut self) {
        drop(self.hook.take());
        self.restore();
    }
}

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READONLY: c_int = 1;
type RawSqlite = *mut c_void;
type Open = unsafe extern "C" fn(*const c_char, *mut RawSqlite, c_int, *const c_char) -> c_int;
type Prepare = unsafe extern "C" fn(
    RawSqlite,
    *const c_char,
    c_int,
    *mut RawSqlite,
    *mut *const c_char,
) -> c_int;
type BindInt64 = unsafe extern "C" fn(RawSqlite, c_int, i64) -> c_int;
type StatementStatus = unsafe extern "C" fn(RawSqlite) -> c_int;
type ColumnInt64 = unsafe extern "C" fn(RawSqlite, c_int) -> i64;
type ColumnText = unsafe extern "C" fn(RawSqlite, c_int) -> *const u8;
type ColumnBlob = unsafe extern "C" fn(RawSqlite, c_int) -> *const c_void;
type ColumnBytes = unsafe extern "C" fn(RawSqlite, c_int) -> c_int;

struct SqliteLibrary(HMODULE);

impl Drop for SqliteLibrary {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

struct Sqlite {
    _library: SqliteLibrary,
    open_v2: Open,
    prepare_v2: Prepare,
    bind_int64: BindInt64,
    step: StatementStatus,
    column_int64: ColumnInt64,
    column_text: ColumnText,
    column_blob: ColumnBlob,
    column_bytes: ColumnBytes,
    finalize: StatementStatus,
    close: StatementStatus,
}

impl Sqlite {
    fn load() -> Option<Self> {
        unsafe {
            let mut directory = [0; 260];
            let len = GetSystemDirectoryW(Some(&mut directory)) as usize;
            if len == 0 || len >= directory.len() {
                return None;
            }
            let mut path = directory[..len].to_vec();
            path.extend(r"\winsqlite3.dll".encode_utf16());
            path.push(0);
            let library = SqliteLibrary(LoadLibraryW(PCWSTR(path.as_ptr())).ok()?);
            macro_rules! resolve {
                ($name:literal, $signature:ty) => {{
                    let address = GetProcAddress(library.0, PCSTR(concat!($name, "\0").as_ptr()))?;
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $signature>(address)
                }};
            }
            Some(Self {
                open_v2: resolve!("sqlite3_open_v2", Open),
                prepare_v2: resolve!("sqlite3_prepare_v2", Prepare),
                bind_int64: resolve!("sqlite3_bind_int64", BindInt64),
                step: resolve!("sqlite3_step", StatementStatus),
                column_int64: resolve!("sqlite3_column_int64", ColumnInt64),
                column_text: resolve!("sqlite3_column_text", ColumnText),
                column_blob: resolve!("sqlite3_column_blob", ColumnBlob),
                column_bytes: resolve!("sqlite3_column_bytes", ColumnBytes),
                finalize: resolve!("sqlite3_finalize", StatementStatus),
                close: resolve!("sqlite3_close", StatementStatus),
                _library: library,
            })
        }
    }

    fn open(&self, path: &Path) -> Option<Database<'_>> {
        let db = self.open_with_flags(path, SQLITE_OPEN_READONLY)?;
        db.execute(c"PRAGMA busy_timeout = 100")?;
        db.execute(c"PRAGMA query_only = ON")?;
        Some(db)
    }

    fn open_with_flags(&self, path: &Path, flags: c_int) -> Option<Database<'_>> {
        let path = CString::new(path.to_str()?).ok()?;
        let mut handle = ptr::null_mut();
        let result = unsafe { (self.open_v2)(path.as_ptr(), &mut handle, flags, ptr::null()) };
        // SQLite can return a handle even when opening fails.
        if handle.is_null() {
            return None;
        }
        let db = Database {
            sqlite: self,
            handle,
        };
        (result == SQLITE_OK).then_some(db)
    }
}

struct Database<'a> {
    sqlite: &'a Sqlite,
    handle: RawSqlite,
}

impl Database<'_> {
    fn execute(&self, sql: &CStr) -> Option<()> {
        let mut stmt = self.prepare(sql)?;
        loop {
            match stmt.step() {
                SQLITE_ROW => {}
                SQLITE_DONE => return Some(()),
                _ => return None,
            }
        }
    }

    fn prepare(&self, sql: &CStr) -> Option<Statement<'_>> {
        let mut handle = ptr::null_mut();
        let result = unsafe {
            (self.sqlite.prepare_v2)(self.handle, sql.as_ptr(), -1, &mut handle, ptr::null_mut())
        };
        if handle.is_null() {
            return None;
        }
        let stmt = Statement { db: self, handle };
        (result == SQLITE_OK).then_some(stmt)
    }
}

impl Drop for Database<'_> {
    fn drop(&mut self) {
        unsafe { (self.sqlite.close)(self.handle) };
    }
}

struct Statement<'a> {
    db: &'a Database<'a>,
    handle: RawSqlite,
}

impl Statement<'_> {
    fn bind_id(&mut self, id: i64) -> bool {
        unsafe { (self.db.sqlite.bind_int64)(self.handle, 1, id) == SQLITE_OK }
    }

    fn step(&mut self) -> c_int {
        unsafe { (self.db.sqlite.step)(self.handle) }
    }

    fn int64(&self, column: c_int) -> i64 {
        unsafe { (self.db.sqlite.column_int64)(self.handle, column) }
    }

    fn text(&self, column: c_int) -> String {
        unsafe {
            let data = (self.db.sqlite.column_text)(self.handle, column);
            String::from_utf8_lossy(self.column_data(data, column)).replace('\0', " ")
        }
    }

    fn blob(&self, column: c_int) -> Vec<u8> {
        unsafe {
            let data = (self.db.sqlite.column_blob)(self.handle, column);
            self.column_data(data.cast(), column).to_vec()
        }
    }

    unsafe fn column_data(&self, data: *const u8, column: c_int) -> &[u8] {
        unsafe {
            let len = (self.db.sqlite.column_bytes)(self.handle, column);
            if data.is_null() || len <= 0 {
                return &[];
            }
            std::slice::from_raw_parts(data.cast(), len as usize)
        }
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        unsafe { (self.db.sqlite.finalize)(self.handle) };
    }
}

pub fn parse_toast_xml(xml: &str, primary_id: &str) -> Option<ParsedToast> {
    let mut xml = XmlTokens(xml);
    let mut texts = Vec::new();
    let mut text = None::<String>;
    let [mut logos, mut heroes, mut others] = [Vec::new(), Vec::new(), Vec::new()];
    while let Some(token) = xml.next() {
        match token {
            XmlToken::Open("text", _, false) if text.is_none() => text = Some(String::new()),
            XmlToken::Close("text") => {
                if let Some(value) = text.take() {
                    let value = value.trim();
                    if !value.is_empty() {
                        texts.push(value.to_owned());
                    }
                }
            }
            XmlToken::Text(value) => {
                if let Some(text) = &mut text {
                    text.push_str(&unescape_xml(value));
                }
            }
            XmlToken::Cdata(value) => {
                if let Some(text) = &mut text {
                    text.push_str(value);
                }
            }
            XmlToken::Open("image", attributes, _) => {
                if let Some((path, placement)) = image_candidate(attributes) {
                    let candidates = match placement {
                        "appLogoOverride" => &mut logos,
                        "hero" => &mut heroes,
                        _ => &mut others,
                    };
                    if candidates.len() < MAX_AVATAR_CANDIDATES {
                        candidates.push(path);
                    }
                }
            }
            _ => {}
        }
    }
    let mut texts = texts.into_iter();
    Some(ParsedToast {
        app_name: friendly_app_name(primary_id),
        title: texts.next()?,
        body: texts.collect::<Vec<_>>().join(" · "),
        image_paths: logos
            .into_iter()
            .chain(heroes)
            .chain(others)
            .take(MAX_AVATAR_CANDIDATES)
            .collect(),
    })
}

fn image_candidate(mut attributes: &str) -> Option<(PathBuf, &str)> {
    let (mut src, mut placement) = (None, "");
    while let Some((key, value, rest)) = next_attribute(attributes.trim_start()) {
        match key {
            "src" => src = image_path(&unescape_xml(value)),
            "placement" => placement = value,
            _ => {}
        }
        attributes = rest;
    }
    Some((src?, placement))
}

enum XmlToken<'a> {
    Text(&'a str),
    Cdata(&'a str),
    Open(&'a str, &'a str, bool),
    Close(&'a str),
}

struct XmlTokens<'a>(&'a str);

impl<'a> XmlTokens<'a> {
    fn next(&mut self) -> Option<XmlToken<'a>> {
        while !self.0.is_empty() {
            let Some(markup) = self.0.strip_prefix('<') else {
                let end = self.0.find('<').unwrap_or(self.0.len());
                let (text, rest) = self.0.split_at(end);
                self.0 = rest;
                return Some(XmlToken::Text(text));
            };
            if let Some(comment) = markup.strip_prefix("!--") {
                self.0 = comment.split_once("-->")?.1;
                continue;
            }
            if let Some(cdata) = markup.strip_prefix("![CDATA[") {
                let (text, rest) = cdata.split_once("]]>")?;
                self.0 = rest;
                return Some(XmlToken::Cdata(text));
            }
            if let Some(instruction) = markup.strip_prefix('?') {
                self.0 = instruction.split_once("?>")?.1;
                continue;
            }
            // Toast documents do not contain DTDs.
            if markup.starts_with('!') {
                return None;
            }
            let end = tag_end(markup)?;
            self.0 = &markup[end + 1..];
            let tag = markup[..end].trim_end();
            if let Some(closing) = tag.strip_prefix('/') {
                return Some(XmlToken::Close(closing));
            }
            let empty = tag.ends_with('/');
            let tag = tag.strip_suffix('/').unwrap_or(tag);
            let end = tag.find(char::is_whitespace).unwrap_or(tag.len());
            let (name, attributes) = tag.split_at(end);
            return Some(XmlToken::Open(name, attributes, empty));
        }
        None
    }
}

fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (index, byte) in tag.bytes().enumerate() {
        match (quote, byte) {
            (None, b'>') => return Some(index),
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(open), close) if open == close => quote = None,
            _ => {}
        }
    }
    None
}

fn next_attribute(attributes: &str) -> Option<(&str, &str, &str)> {
    let (key, value) = attributes.split_once('=')?;
    let value = value.trim_start();
    let quote = value.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let (value, rest) = value[1..].split_once(quote)?;
    Some((key.trim_end(), value, rest))
}

fn unescape_xml(mut value: &str) -> String {
    let mut unescaped = String::with_capacity(value.len());
    while let Some((prefix, tail)) = value.split_once('&') {
        unescaped.push_str(prefix);
        let entity = tail.split_once(';').and_then(|(entity, rest)| {
            let decoded = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = if let Some(hex) = entity.strip_prefix("#x") {
                        u32::from_str_radix(hex, 16).ok()?
                    } else {
                        entity.strip_prefix('#')?.parse().ok()?
                    };
                    char::from_u32(number)?
                }
            };
            Some((decoded, rest))
        });
        if let Some((decoded, rest)) = entity {
            unescaped.push(decoded);
            value = rest;
        } else {
            unescaped.push('&');
            value = tail;
        }
    }
    unescaped.push_str(value);
    unescaped
}

fn image_path(src: &str) -> Option<PathBuf> {
    let mut path = src.trim();
    let decoded;
    if let Some(encoded) = path.strip_prefix("file:///") {
        let mut bytes = Vec::with_capacity(encoded.len());
        let mut rest = encoded.as_bytes();
        while let Some((&byte, tail)) = rest.split_first() {
            if byte == b'%' {
                let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
                bytes.push(u8::from_str_radix(hex, 16).ok()?);
                rest = &tail[2..];
            } else {
                bytes.push(byte);
                rest = tail;
            }
        }
        decoded = String::from_utf8(bytes).ok()?;
        path = &decoded;
    }
    let path = path.replace('/', "\\");
    // Only drive-qualified local paths can supply avatar bytes.
    if !matches!(
        path.as_bytes(),
        [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]
    ) || path[2..].contains([':', '\0'])
    {
        return None;
    }
    Some(PathBuf::from(path))
}

pub fn friendly_app_name(primary_id: &str) -> String {
    let primary_id = primary_id.trim();
    let name = primary_id.split('!').next().unwrap_or(primary_id);
    let filename = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let name = filename
        .rsplit_once('.')
        .filter(|(_, extension)| extension.eq_ignore_ascii_case("exe"))
        .map_or(name, |(stem, _)| stem);
    let name = name
        .rsplit_once('_')
        .filter(|(_, suffix)| {
            suffix.len() == 13 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        .map_or(name, |(family, _)| family);
    let name = name.strip_prefix("com.squirrel.").unwrap_or(name);
    match name {
        "Discord.Discord" | "Discord" => "Discord",
        "Microsoft.ScreenSketch" => "Snipping Tool",
        "Windows.Defender.SecurityCenter" | "Microsoft.SecHealthUI" => "Windows Security",
        "Microsoft.Windows.Explorer" => "Explorer",
        "Chrome" | "Google.Chrome" => "Chrome",
        shell if shell.eq_ignore_ascii_case("powershell") => "PowerShell",
        "" => "Windows",
        other => other.rsplit('.').next().unwrap_or(other),
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn create() -> Self {
            use std::sync::atomic::AtomicUsize;

            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let serial = NEXT.fetch_add(1, SeqCst);
                let path = std::env::temp_dir().join(format!(
                    "chalzdock-wpn-test-{}-{serial}",
                    std::process::id()
                ));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(err) => panic!("{err}"),
                }
            }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open_test_db<'a>(sqlite: &'a Sqlite, db_path: &Path) -> Database<'a> {
        const SQLITE_OPEN_READWRITE: c_int = 2;
        const SQLITE_OPEN_CREATE: c_int = 4;
        let db = sqlite
            .open_with_flags(db_path, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE)
            .unwrap();
        for sql in [
            c"PRAGMA journal_mode = WAL",
            c"CREATE TABLE NotificationHandler (RecordId INTEGER PRIMARY KEY, PrimaryId TEXT)",
            c"CREATE TABLE Notification (Id INTEGER PRIMARY KEY, HandlerId INTEGER, Type TEXT, Payload BLOB, ArrivalTime INTEGER)",
            c"INSERT INTO NotificationHandler VALUES (1, 'Chrome')",
        ] {
            db.execute(sql).unwrap();
        }
        db
    }

    #[test]
    fn captured_notification_records_unix_seconds() {
        let sqlite = Sqlite::load().unwrap();
        let source = TestDirectory::create();
        let db_path = source.0.join(DB_NAME);
        let writer = open_test_db(&sqlite, &db_path);
        let state = ServiceState::new(true, false);
        let mut watermark = 0;
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        writer
            .execute(c"INSERT INTO Notification VALUES (1, 1, 'toast', '<text>Live</text>', 1)")
            .unwrap();

        let before = UNIX_EPOCH.elapsed().unwrap().as_secs();
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        let after = UNIX_EPOCH.elapsed().unwrap().as_secs();

        let received = state.queue.lock().unwrap().pop_front().unwrap();
        assert!((before..=after).contains(&received.received_unix));
    }

    #[test]
    fn toast_titles_exclude_interactive_shell_surfaces() {
        for title in [
            "New Notification",
            "TOAST",
            "NUEVA NOTIFICACIÓN",
            "新しい通知",
        ] {
            assert!(is_toast_title(&title.encode_utf16().collect::<Vec<_>>()));
        }
        for title in [
            "",
            "Start",
            "Action Center",
            "Notification Center",
            "Quick Settings",
            "Clock",
            "Toast settings",
            "New notification settings",
        ] {
            assert!(!is_toast_title(&title.encode_utf16().collect::<Vec<_>>()));
        }
    }

    #[test]
    fn restores_hidden_toast_on_disable_and_worker_cleanup() {
        use windows::core::w;
        use windows::Win32::Foundation::LRESULT;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WINDOW_EX_STYLE,
            WNDCLASSW, WS_POPUP,
        };

        unsafe extern "system" fn test_window_proc(
            window: HWND,
            message: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }

        let service = NotificationService {
            state: Arc::new(ServiceState::new(true, true)),
            worker: None,
        };
        service.state.ingestion_healthy.store(true, SeqCst);
        let class = w!("Windows.UI.Core.CoreWindow");
        let instance = unsafe { GetModuleHandleW(None).unwrap() }.into();
        unsafe {
            assert_ne!(
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(test_window_proc),
                    hInstance: instance,
                    lpszClassName: class,
                    ..Default::default()
                }),
                0
            );
        }
        struct TestWindow(HWND);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0).unwrap() };
            }
        }
        let create_window = |style| unsafe {
            CreateWindowExW(
                style,
                class,
                w!("Toast"),
                WS_POPUP,
                -20_000,
                -20_000,
                1,
                1,
                None,
                None,
                instance,
                None,
            )
            .map(TestWindow)
            .unwrap()
        };
        let window = create_window(WINDOW_EX_STYLE(TOAST_STYLES));

        let pid = toast_window_pid(window.0).unwrap();
        assert!(matching_toast(window.0).is_none());
        for style in [WS_EX_TOPMOST, WS_EX_NOACTIVATE] {
            assert!(toast_window_pid(create_window(style).0).is_none());
        }
        let mut windows = ToastWindows::new(Arc::clone(&service.state));
        let hidden = HiddenToast::new(window.0, pid, Instant::now());
        windows.hidden.push(hidden);

        let pump_messages = || {
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&msg) };
            }
        };

        service.set_suppress_native(false);
        windows.sync(false);
        // ShowWindowAsync posts to the owning thread's queue; drain it for this same-thread test window.
        pump_messages();
        assert!(unsafe { IsWindowVisible(window.0) }.as_bool());
        assert!(windows.hidden.is_empty());

        unsafe {
            assert!(
                windows::Win32::UI::WindowsAndMessaging::ShowWindow(window.0, SW_HIDE).as_bool()
            );
        }
        windows.hidden.push(hidden);
        drop(windows);
        pump_messages();
        assert!(unsafe { IsWindowVisible(window.0) }.as_bool());
    }

    #[test]
    fn wal_poll_skips_history_and_fetches_bursts_across_ticks() {
        let sqlite = Sqlite::load().unwrap();
        let source = TestDirectory::create();
        let db_path = source.0.join(DB_NAME);
        let writer = open_test_db(&sqlite, &db_path);
        writer.execute(c"INSERT INTO Notification VALUES (1, 1, 'toast', '<toast><text>Old</text></toast>', 100)").unwrap();
        let state = ServiceState::new(true, false);
        let mut watermark = 0;

        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert!(state.queue.lock().unwrap().is_empty());
        assert_eq!(watermark, 1);

        writer.execute(c"WITH RECURSIVE ids(id) AS (VALUES(2) UNION ALL SELECT id + 1 FROM ids WHERE id < 21)
            INSERT INTO Notification SELECT id, 1, 'toastCondensed', CAST('<toast><text>New</text></toast>' AS BLOB), 99 FROM ids").unwrap();
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert_eq!(watermark, 17);
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        let notifications: Vec<_> = state.queue.lock().unwrap().drain(..).collect();
        assert_eq!(notifications.len(), 16);
        assert_eq!(notifications.first().unwrap().id, 6);
        assert_eq!(notifications.last().unwrap().id, 21);
        assert!(notifications
            .iter()
            .all(|item| item.title == "New" && item.app_name == "Chrome"));

        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert!(state.queue.lock().unwrap().is_empty());
    }

    #[test]
    fn reenabling_skips_disabled_history_and_delivers_subsequent_toasts() {
        let sqlite = Sqlite::load().unwrap();
        let source = TestDirectory::create();
        let db_path = source.0.join(DB_NAME);
        let writer = open_test_db(&sqlite, &db_path);
        let state = ServiceState::new(true, true);
        let mut watermark = 0;
        poll(&sqlite, &db_path, &state, &mut watermark, None);

        writer
            .execute(c"INSERT INTO Notification VALUES (1, 1, 'toast', '<text>Queued</text>', 1)")
            .unwrap();
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert_eq!(state.queue.lock().unwrap().len(), 1);
        state.set_enabled(false);
        writer
            .execute(c"INSERT INTO Notification VALUES (2, 1, 'toast', '<text>Disabled</text>', 2)")
            .unwrap();
        state.set_enabled(true);
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert_eq!(watermark, 2);
        assert!(state.queue.lock().unwrap().is_empty());

        writer
            .execute(c"INSERT INTO Notification VALUES (3, 1, 'toast', '<text>Live</text>', 3)")
            .unwrap();
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        let queue = state.queue.lock().unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].title, "Live");
    }

    #[test]
    fn native_suppression_is_gated_on_ingestion_health() {
        let sqlite = Sqlite::load().unwrap();
        let source = TestDirectory::create();
        let db_path = source.0.join(DB_NAME);
        let state = ServiceState::new(true, true);
        let mut watermark = 0;
        assert!(!state.can_suppress());
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert!(!state.can_suppress());

        let writer = open_test_db(&sqlite, &db_path);
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert!(state.can_suppress());

        writer.execute(c"DROP TABLE NotificationHandler").unwrap();
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert!(!state.can_suppress());
        writer
            .execute(
                c"CREATE TABLE NotificationHandler (RecordId INTEGER PRIMARY KEY, PrimaryId TEXT)",
            )
            .unwrap();
        poll(&sqlite, &db_path, &state, &mut watermark, None);
        assert!(state.can_suppress());
    }

    #[test]
    fn sqlite_text_and_payload_preserve_content_after_embedded_nuls() {
        let sqlite = Sqlite::load().unwrap();
        let source = TestDirectory::create();
        let db_path = source.0.join(DB_NAME);
        let writer = open_test_db(&sqlite, &db_path);
        let mut stmt = writer.prepare(c"SELECT 'Named' || char(0) || 'App', CAST('<text>Hi' || char(0) || 'there</text>' AS BLOB)").unwrap();

        assert_eq!(stmt.step(), SQLITE_ROW);
        let payload = stmt.blob(1);
        let primary_id = stmt.text(0);
        assert_eq!(stmt.step(), SQLITE_DONE);
        let toast = parse_toast_xml(&payload_xml(&payload), &primary_id).unwrap();

        assert_eq!(toast.app_name, "Named App");
        assert_eq!(toast.title, "Hi there");

        let utf16: Vec<_> = "\u{feff}<text>Hi\0there</text>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(payload_xml(&utf16), "<text>Hi there</text>");
    }

    #[test]
    fn xml_tokens_skip_comments_and_read_cdata_literally() {
        let xml = r#"<?xml version="1.0"?>
            <toast><!-- <text>other</text> -->
            <text > A &amp; <![CDATA[<sender> &gt; </text>]]><!-- hidden --> ! </text >
            <text>Body</text   >
            </toast>"#;

        let toast = parse_toast_xml(xml, "Chrome").unwrap();

        assert_eq!(toast.title, "A & <sender> &gt; </text> !");
        assert_eq!(toast.body, "Body");
    }

    #[test]
    fn toast_keeps_only_the_first_four_images_in_priority_order() {
        let xml = r#"<toast><text>Toast</text>
            <image src="C:\first.png"/>
            <image placement="hero" src="C:\hero1.png"/>
            <image src="C:\second.png"/>
            <image placement="appLogoOverride" src="C:\logo1.png"/>
            <image placement="hero" src="C:\hero2.png"/>
            <image placement="appLogoOverride" src="C:\logo2.png"/>
            <image placement="hero" src="C:\hero3.png"/>
            </toast>"#;

        let toast = parse_toast_xml(xml, "").unwrap();

        assert_eq!(
            toast.image_paths,
            [
                r"C:\logo1.png",
                r"C:\logo2.png",
                r"C:\hero1.png",
                r"C:\hero2.png"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn avatar_falls_back_from_corrupt_logo_to_hero_and_scales_it() {
        let _apartment = ComApartment::initialize().unwrap();
        let wic = unsafe {
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap()
        };
        let dir = TestDirectory::create();
        let logo = dir.0.join("logo.bmp");
        let hero = dir.0.join("hero.bmp");
        let other = dir.0.join("other.bmp");
        std::fs::write(&logo, b"invalid image").unwrap();
        std::fs::write(&hero, test_bmp(128, 64, [0, 0, 255])).unwrap();
        std::fs::write(&other, test_bmp(128, 64, [255, 0, 0])).unwrap();
        let xml = format!(
            r#"<toast><text>Toast</text><image src="{}"/><image src="{}" placement="hero"/>
            <image src="{}" placement="appLogoOverride"/></toast>"#,
            other.display(),
            hero.display(),
            logo.display()
        );
        let parsed = parse_toast_xml(&xml, "").unwrap();

        assert_eq!(parsed.image_paths, [logo, hero, other]);
        let state = ServiceState::new(true, false);
        let (width, height, pixels) = load_avatar(&wic, &parsed.image_paths, &state).unwrap();
        assert_eq!((width, height), (64, 32));
        assert_eq!(pixels.len(), 64 * 32 * 4);
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0, 0, 255, 255]));

        state.stopping.store(true, SeqCst);
        assert!(load_avatar(&wic, &parsed.image_paths, &state).is_none());
    }

    #[test]
    fn avatar_rejects_source_dimensions_above_4096() {
        let _apartment = ComApartment::initialize().unwrap();
        let wic = unsafe {
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap()
        };

        assert!(decode_avatar(&wic, &test_bmp(4096, 1, [0; 3])).is_some());
        assert!(decode_avatar(&wic, &test_bmp(4100, 1, [0; 3])).is_none());
        assert!(decode_avatar(&wic, &test_bmp(4, 4097, [0; 3])).is_none());
    }

    fn test_bmp(width: u32, height: u32, bgr: [u8; 3]) -> Vec<u8> {
        const HEADER_SIZE: u32 = 54;
        assert_eq!(width % 4, 0, "test BMP rows use no padding");
        let image_size = width * height * 3;
        let mut bmp = vec![0; HEADER_SIZE as usize];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[2..6].copy_from_slice(&(HEADER_SIZE + image_size).to_le_bytes());
        bmp[10..14].copy_from_slice(&HEADER_SIZE.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&width.to_le_bytes());
        bmp[22..26].copy_from_slice(&height.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[34..38].copy_from_slice(&image_size.to_le_bytes());
        for _ in 0..width * height {
            bmp.extend_from_slice(&bgr);
        }
        bmp
    }

    #[test]
    fn discord_toast_prefers_logo_and_decodes_xml_entities() {
        let xml = r#"<toast launch="a>b"><visual><binding>
            <image placement="hero" src="C:\Temp\hero.png"/>
            <text hint-wrap="true"> Amy &amp; Ben </text>
            <text>It&#39;s &#x41; &lt;test&gt;</text>
            <text> </text><text>&quot;yes&quot; &apos;ok&apos;</text>
            <image placement='appLogoOverride' src="C:\Temp\a&amp;b.png"/>
            </binding></visual></toast>"#;

        let toast = parse_toast_xml(xml, "com.squirrel.Discord.Discord").unwrap();

        assert_eq!(toast.app_name, "Discord");
        assert_eq!(toast.title, "Amy & Ben");
        assert_eq!(toast.body, "It's A <test> · \"yes\" 'ok'");
        assert_eq!(
            toast.image_paths,
            [
                PathBuf::from(r"C:\Temp\a&b.png"),
                PathBuf::from(r"C:\Temp\hero.png")
            ]
        );
    }

    #[test]
    fn snipping_tool_toast_decodes_file_urls() {
        for src in [
            "file:///C%3A%5CUsers%5CMy%20Name%5CSnip.png",
            "file:///C:/Users/My%20Name/Snip.png",
        ] {
            let xml = format!(
                r#"<toast><image placement="hero" src="{src}"/><text>Screenshot</text></toast>"#
            );

            let toast = parse_toast_xml(&xml, "Microsoft.ScreenSketch_8wekyb3d8bbwe!App").unwrap();

            assert_eq!(toast.title, "Screenshot");
            assert_eq!(toast.app_name, "Snipping Tool");
            assert_eq!(
                toast.image_paths,
                [PathBuf::from(r"C:\Users\My Name\Snip.png")]
            );
        }
    }

    #[test]
    fn executable_app_ids_use_the_filename_without_the_extension() {
        assert_eq!(
            friendly_app_name(
                r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe"
            ),
            "PowerShell"
        );
        assert_eq!(friendly_app_name(r"C:\Tools\Chrome.EXE"), "Chrome");
    }

    #[test]
    fn app_names_remove_package_suffixes_and_map_known_ids() {
        for (id, name) in [
            ("com.squirrel.Discord.Discord", "Discord"),
            ("Microsoft.ScreenSketch_8wekyb3d8bbwe!App", "Snipping Tool"),
            ("Windows.Defender.SecurityCenter", "Windows Security"),
            ("Microsoft.Windows.Explorer", "Explorer"),
            ("Chrome", "Chrome"),
            ("Vendor.CustomApp_123456789abcd!App", "CustomApp"),
        ] {
            assert_eq!(friendly_app_name(id), name);
        }
    }

    #[test]
    fn payloads_without_visible_text_are_skipped() {
        for xml in [
            "",
            " \t ",
            "<toast><text> \n &#32; </text></toast>",
            "<toast><!-- <text>ignored</text> --><text/></toast>",
        ] {
            assert_eq!(parse_toast_xml(xml, ""), None);
        }
    }

    #[test]
    fn reconcile_hidden_toasts_prunes_closed_and_reshown_windows() {
        let t0 = Instant::now();
        let make = |hwnd: isize| HiddenToast {
            hwnd,
            pid: 42,
            hidden_at: t0,
            observed_hidden: false,
        };
        let mut hidden = vec![make(1), make(2), make(3), make(4)];

        // Within async-hide grace window: closed (1) is dropped, hidden (2) marked observed,
        // still-visible (3 & 4) stay tracked briefly while ShowWindowAsync is in flight.
        reconcile_hidden_toasts(&mut hidden, t0 + Duration::from_millis(50), |t| match t.hwnd {
            1 => ToastWindowProbe::Closed,
            2 => ToastWindowProbe::Hidden,
            _ => ToastWindowProbe::Visible,
        });
        let ids: Vec<isize> = hidden.iter().map(|t| t.hwnd).collect();
        assert_eq!(ids, vec![2, 3, 4]);
        assert!(hidden[0].observed_hidden);

        // Once observed-hidden window (2) becomes visible again, it is immediately pruned;
        // once grace window elapses, never-hidden window (4) is also pruned while hidden (3) stays.
        reconcile_hidden_toasts(
            &mut hidden,
            t0 + ASYNC_HIDE_GRACE + Duration::from_millis(10),
            |t| match t.hwnd {
                2 => ToastWindowProbe::Visible,
                3 => ToastWindowProbe::Hidden,
                _ => ToastWindowProbe::Visible,
            },
        );
        let ids: Vec<isize> = hidden.iter().map(|t| t.hwnd).collect();
        assert_eq!(ids, vec![3]);
        assert!(hidden[0].observed_hidden);
    }
}
