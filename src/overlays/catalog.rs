use crate::shell::icons::{extract_icon, RawIcon};
use crate::shell::windows::DockAppItem;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, INFINITE};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem,
    KF_FLAG_DEFAULT, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    QS_ALLINPUT, WM_QUIT,
};

fn next_catalog_version() -> u64 {
    static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone)]
pub struct AppEntry {
    #[allow(dead_code)]
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub target: String,
    pub is_pinned: bool,
    pub is_system: bool,
    name_lower: String,
    subtitle_lower: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RecentFile {
    #[serde(default)]
    recent: Vec<String>,
}

#[derive(Default)]
struct IconCache {
    icons: HashMap<String, Option<RawIcon>>,
    in_flight: HashSet<String>,
}

struct IconWakeEvent(HANDLE);

// The kernel event supports concurrent waits and signals. Arc keeps it open for both.
unsafe impl Send for IconWakeEvent {}
unsafe impl Sync for IconWakeEvent {}

impl IconWakeEvent {
    fn signal(&self) {
        if let Err(error) = unsafe { SetEvent(self.0) } {
            eprintln!("Failed to signal catalog icon worker: {error}");
        }
    }
}

impl Drop for IconWakeEvent {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct IconWorker {
    queue: Sender<String>,
    wake_event: Arc<IconWakeEvent>,
    shutdown: Arc<AtomicBool>,
    #[cfg(test)]
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for IconWorker {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.wake_event.signal();
    }
}

pub struct AppCatalog {
    entries: Arc<Mutex<Vec<AppEntry>>>,
    entries_version: Arc<AtomicU64>,
    recent: Vec<String>,
    icon_cache: Arc<Mutex<IconCache>>,
    icons_version: Arc<AtomicU64>,
    icon_worker: Mutex<Option<IconWorker>>,
}

impl Default for AppCatalog {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            entries_version: Arc::new(AtomicU64::new(next_catalog_version())),
            recent: Vec::new(),
            icon_cache: Arc::default(),
            icons_version: Arc::new(AtomicU64::new(next_catalog_version())),
            icon_worker: Mutex::default(),
        }
    }
}

impl AppCatalog {
    pub fn start(pinned: &[DockAppItem]) -> Self {
        let mut initial = Vec::new();
        let mut seen = HashSet::new();

        for p in pinned {
            let key = p.name.to_ascii_lowercase();
            if seen.insert(key.clone()) {
                initial.push(AppEntry {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    subtitle: tr!("Pinned app").to_string(),
                    target: p.launch_target.clone(),
                    is_pinned: true,
                    is_system: false,
                    name_lower: key,
                    subtitle_lower: "pinned app".to_string(),
                });
            }
        }

        for b in builtin_entries() {
            if seen.insert(b.name_lower.clone()) {
                initial.push(b);
            }
        }

        let catalog = Self {
            entries: Arc::new(Mutex::new(initial)),
            recent: load_recent(),
            ..Self::default()
        };
        catalog.spawn_scan(scan_installed_apps);
        catalog
    }

    fn spawn_scan(
        &self,
        scan: impl FnOnce() -> Vec<AppEntry> + Send + 'static,
    ) -> thread::JoinHandle<()> {
        let bg_entries = Arc::clone(&self.entries);
        let version = Arc::clone(&self.entries_version);
        thread::spawn(move || {
            let scanned = scan();
            if let Ok(mut list) = bg_entries.lock() {
                let mut existing: HashSet<String> =
                    list.iter().map(|e| e.name_lower.clone()).collect();
                for item in scanned {
                    if existing.insert(item.name_lower.clone()) {
                        list.push(item);
                    }
                }
                list.sort_by(|a, b| {
                    b.is_pinned
                        .cmp(&a.is_pinned)
                        .then_with(|| a.name_lower.cmp(&b.name_lower))
                });
            }
            version.store(next_catalog_version(), Ordering::Release);
        })
    }

    pub fn entries_version(&self) -> u64 {
        self.entries_version.load(Ordering::Acquire)
    }

    pub fn icons_version(&self) -> u64 {
        self.icons_version.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> Vec<AppEntry> {
        self.entries.lock().map(|v| v.clone()).unwrap_or_default()
    }

    pub fn pinned_entries(&self) -> Vec<AppEntry> {
        self.snapshot()
            .into_iter()
            .filter(|e| e.is_pinned)
            .collect()
    }

    pub fn recent_entries(&self, limit: usize) -> Vec<AppEntry> {
        let all = self.snapshot();
        let mut out = Vec::new();
        for name in &self.recent {
            if let Some(found) = all
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(name) || e.target.eq_ignore_ascii_case(name))
            {
                out.push(found.clone());
                if out.len() >= limit {
                    break;
                }
            }
        }
        if out.is_empty() {
            out = all.into_iter().take(limit).collect();
        }
        out
    }

    pub fn record_launch(&mut self, name: &str) {
        self.recent.retain(|x| !x.eq_ignore_ascii_case(name));
        self.recent.insert(0, name.to_string());
        self.recent.truncate(12);
        save_recent(&self.recent);
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<AppEntry> {
        let q = query.trim();
        if q.is_empty() {
            return self.recent_entries(limit);
        }
        let q = q.to_ascii_lowercase();
        let Ok(all) = self.entries.lock() else {
            return Vec::new();
        };
        let mut scored: Vec<(i32, &AppEntry)> = all
            .iter()
            .filter_map(|e| {
                let s = fuzzy_score_lower(&q, &e.name_lower)
                    .max(fuzzy_score_lower(&q, &e.subtitle_lower) - 18)
                    + if e.is_pinned { 8 } else { 0 };
                if s > 0 {
                    Some((s, e))
                } else {
                    None
                }
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.name_lower.cmp(&b.1.name_lower))
        });
        scored
            .into_iter()
            .take(limit)
            .map(|(_, e)| e.clone())
            .collect()
    }

    pub fn get_icon_async(&self, target: &str) -> Option<RawIcon> {
        let mut cache = self.icon_cache.try_lock().ok()?;
        if let Some(icon) = cache.icons.get(target) {
            return icon.clone();
        }
        if target.is_empty()
            || target.starts_with("ms-settings:")
            || target.starts_with("action:")
            || target.starts_with("https://")
        {
            cache.icons.insert(target.to_owned(), None);
            return None;
        }
        if cache.in_flight.contains(target) {
            return None;
        }
        let mut worker = self.icon_worker.try_lock().ok()?;
        if worker.is_none() {
            let (send, receive) = mpsc::channel::<String>();
            let wake_event = Arc::new(IconWakeEvent(
                unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok()?,
            ));
            let shutdown = Arc::new(AtomicBool::new(false));
            let worker_event = Arc::clone(&wake_event);
            let worker_shutdown = Arc::clone(&shutdown);
            let icon_cache = Arc::clone(&self.icon_cache);
            let version = Arc::clone(&self.icons_version);
            let _thread = thread::Builder::new()
                .name("catalog-icons".to_owned())
                .spawn(move || {
                    let initialized =
                        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                    'worker: loop {
                        // Read shutdown before draining so the final pass sees all sends.
                        let stopping = worker_shutdown.load(Ordering::Acquire);
                        if !pump_icon_messages() {
                            break;
                        }
                        for target in receive.try_iter() {
                            let icon = initialized.then(|| extract_icon(&target, 48)).flatten();
                            finish_icon(&icon_cache, &version, target, icon);
                            if !pump_icon_messages() {
                                break 'worker;
                            }
                        }
                        if stopping {
                            break;
                        }
                        let result = unsafe {
                            MsgWaitForMultipleObjects(
                                Some(&[worker_event.0]),
                                false,
                                INFINITE,
                                QS_ALLINPUT,
                            )
                        };
                        if result == WAIT_FAILED {
                            eprintln!(
                                "Catalog icon worker wait failed: {}",
                                windows::core::Error::from_win32()
                            );
                            break;
                        }
                    }
                    if let Ok(mut cache) = icon_cache.lock() {
                        drop(receive);
                        cache.in_flight.clear();
                    }
                    if initialized {
                        unsafe { CoUninitialize() };
                    }
                })
                .ok()?;
            *worker = Some(IconWorker {
                queue: send,
                wake_event,
                shutdown,
                #[cfg(test)]
                thread: Some(_thread),
            });
        }
        let active_worker = worker.as_ref()?;
        if active_worker.queue.send(target.to_owned()).is_ok() {
            cache.in_flight.insert(target.to_owned());
            active_worker.wake_event.signal();
        } else {
            *worker = None;
        }
        None
    }
}

fn pump_icon_messages() -> bool {
    let mut message = MSG::default();
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            if message.message == WM_QUIT {
                return false;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    true
}

fn finish_icon(
    cache: &Mutex<IconCache>,
    version: &AtomicU64,
    target: String,
    icon: Option<RawIcon>,
) {
    if let Ok(mut cache) = cache.lock() {
        cache.in_flight.remove(&target);
        cache.icons.insert(target, icon);
    }
    // A redraw triggered by this version must be able to acquire the cache.
    version.store(next_catalog_version(), Ordering::Release);
}

fn builtin_entries() -> Vec<AppEntry> {
    let user_profile = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".to_string());
    let specs = [
        ("Windows Settings", "System settings", "ms-settings:"),
        (
            "Windows Update",
            "Check for Windows updates",
            "ms-settings:windowsupdate",
        ),
        ("File Explorer", "Browse files and folders", "explorer.exe"),
        (
            "Task Manager",
            "Monitor processes and performance",
            "taskmgr.exe",
        ),
        ("Calculator", "Standard & scientific calculator", "calc.exe"),
        ("Notepad", "Quick plain text editor", "notepad.exe"),
        ("Paint", "Drawing and image editor", "mspaint.exe"),
        ("Snipping Tool", "Screen capture utility", "ms-screenclip:"),
        ("Downloads", "Open Downloads folder", ""),
        ("Documents", "Open Documents folder", ""),
        ("Lock PC", "Lock Windows session", "action:lock"),
        ("Restart PC", "Reboot computer", "action:restart"),
        ("Shut Down", "Power off computer", "action:shutdown"),
        (
            "Color Picker",
            "Pick any screen color to Clipboard & Shelf (Ctrl+Alt+P)",
            "action:color_picker",
        ),
        (
            "Snip to Shelf",
            "Capture screen region to Clipboard & Shelf (Ctrl+Alt+S)",
            "action:region_snip",
        ),
        (
            "Do Not Disturb",
            "Silence Dynamic Island notification alerts",
            "action:toggle_dnd",
        ),
        (
            "Text Extractor (OCR)",
            "Extract offline text from screen to Clipboard & Shelf (Ctrl+Alt+O)",
            "action:text_extract",
        ),
        (
            "Keep Awake (Caffeine)",
            "Prevent display and system sleep (30m / 1h / \u{221e})",
            "action:cycle_awake",
        ),
        (
            "Check for ChalzDock Updates",
            "Check and install the latest ChalzDock update",
            "action:check_updates",
        ),
    ];

    specs
        .into_iter()
        .map(|(name, sub, tgt)| {
            let target = if name == "Downloads" {
                format!("{}\\Downloads", user_profile)
            } else if name == "Documents" {
                format!("{}\\Documents", user_profile)
            } else {
                tgt.to_string()
            };
            AppEntry {
                id: format!("sys:{}", name.to_ascii_lowercase()),
                name: tr!(name).to_string(),
                subtitle: tr!(sub).to_string(),
                target,
                is_pinned: false,
                is_system: true,
                name_lower: name.to_ascii_lowercase(),
                subtitle_lower: sub.to_ascii_lowercase(),
            }
        })
        .collect()
}

fn is_noise_app_name(lower: &str) -> bool {
    lower.is_empty()
        || lower.contains("uninstall")
        || lower.contains("readme")
        || lower.contains("help")
        || lower.contains("manual")
        || lower.contains("license")
}

struct ComApartmentGuard(bool);

impl ComApartmentGuard {
    fn enter() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn shell_item_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let name = item.GetDisplayName(kind).ok()?;
        let result = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        result
    }
}

fn is_packaged_aumid(aumid: &str) -> bool {
    let Some((family, app_id)) = aumid.split_once('!') else {
        return false;
    };
    family.contains('_')
        && !app_id.is_empty()
        && aumid
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "._-!".contains(ch))
}

fn scan_installed_apps() -> Vec<AppEntry> {
    let mut out = scan_start_menu_shortcuts();
    let mut seen_names: HashSet<String> = out.iter().map(|e| e.name_lower.clone()).collect();
    let mut seen_targets: HashSet<String> =
        out.iter().map(|e| e.target.to_ascii_lowercase()).collect();

    for entry in scan_apps_folder() {
        let target_lower = entry.target.to_ascii_lowercase();
        if !seen_names.contains(&entry.name_lower) && !seen_targets.contains(&target_lower) {
            seen_names.insert(entry.name_lower.clone());
            seen_targets.insert(target_lower);
            out.push(entry);
        }
    }
    out
}

fn scan_apps_folder() -> Vec<AppEntry> {
    let _com = ComApartmentGuard::enter();
    let mut out = Vec::new();
    unsafe {
        let Ok(folder): windows::core::Result<IShellItem> =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, HANDLE::default())
        else {
            return out;
        };
        let Ok(items): windows::core::Result<IEnumShellItems> =
            folder.BindToHandler(None, &BHID_EnumItems)
        else {
            return out;
        };
        loop {
            let mut slot = [None];
            let mut fetched = 0;
            if items.Next(&mut slot, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = slot[0].take() else {
                break;
            };
            let Some(aumid) = shell_item_name(&item, SIGDN_PARENTRELATIVEPARSING) else {
                continue;
            };
            let aumid = aumid.trim();
            if aumid.is_empty()
                || aumid
                    .chars()
                    .any(|c| matches!(c, '&' | '|' | '^' | '%' | '<' | '>' | ';' | '"' | '\r' | '\n' | '\0'))
            {
                continue;
            }
            let Some(name) = shell_item_name(&item, SIGDN_NORMALDISPLAY) else {
                continue;
            };
            let name = name.trim().to_string();
            let lower = name.to_ascii_lowercase();
            if is_noise_app_name(&lower) {
                continue;
            }
            let subtitle = if is_packaged_aumid(aumid) {
                tr!("Microsoft Store app")
            } else {
                tr!("Application")
            };
            out.push(AppEntry {
                id: format!("apps:{}", aumid.to_ascii_lowercase()),
                name,
                subtitle: subtitle.to_string(),
                target: format!("shell:AppsFolder\\{aumid}"),
                is_pinned: false,
                is_system: false,
                name_lower: lower,
                subtitle_lower: subtitle.to_ascii_lowercase(),
            });
        }
    }
    out
}

fn scan_start_menu_shortcuts() -> Vec<AppEntry> {
    let mut roots = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        roots.push(
            PathBuf::from(pd)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        roots.push(
            PathBuf::from(ad)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }

    let mut out = Vec::new();
    for root in roots {
        walk_links(&root, &mut out, 0);
    }
    out
}

fn walk_links(dir: &Path, out: &mut Vec<AppEntry>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_links(&path, out, depth + 1);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            == Some(true)
        {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let lower = name.to_ascii_lowercase();
            if is_noise_app_name(&lower) {
                continue;
            }
            let target = path.to_string_lossy().to_string();
            out.push(AppEntry {
                id: format!("lnk:{}", lower),
                name,
                subtitle: tr!("Application").to_string(),
                target,
                is_pinned: false,
                is_system: false,
                name_lower: lower,
                subtitle_lower: "application".to_string(),
            });
        }
    }
}

fn recent_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("OpenTaskbar")
        .join("recent_launches.json")
}

fn load_recent() -> Vec<String> {
    let Ok(raw) = fs::read_to_string(recent_path()) else {
        return Vec::new();
    };
    let clean = raw.trim_start_matches('\u{feff}');
    if let Ok(v) = serde_json::from_str::<Vec<String>>(clean) {
        return v;
    }
    if let Ok(f) = serde_json::from_str::<RecentFile>(clean) {
        return f.recent;
    }
    Vec::new()
}

fn save_recent(recent: &[String]) {
    let path = recent_path();
    if let Some(p) = path.parent() {
        let _ = fs::create_dir_all(p);
    }
    if let Ok(json) = serde_json::to_string_pretty(recent) {
        let _ = fs::write(path, json);
    }
}

#[cfg(test)]
fn fuzzy_score(query: &str, candidate: &str) -> i32 {
    fuzzy_score_lower(
        &query.trim().to_ascii_lowercase(),
        &candidate.to_ascii_lowercase(),
    )
}

fn fuzzy_score_lower(q: &str, c: &str) -> i32 {
    if q.is_empty() || c.is_empty() {
        return 0;
    }
    if c == q {
        return 100;
    }
    if c.starts_with(q) {
        return 85;
    }
    for word in c.split(|ch: char| !ch.is_alphanumeric()) {
        if word.starts_with(q) {
            return 72;
        }
    }
    if c.contains(q) {
        return 54;
    }
    // Ordered subsequence check
    let mut qi = q.chars();
    let mut cur = qi.next();
    for ch in c.chars() {
        if Some(ch) == cur {
            cur = qi.next();
            if cur.is_none() {
                return 32;
            }
        }
    }
    0
}

/// Safe pure-Rust arithmetic evaluator for Spotlight (`+ - * / % ( )` and decimals).
/// Returns `Some(formatted_result)` only when the input actually contains an operator.
pub fn evaluate_math(expr: &str) -> Option<String> {
    let s = expr.trim();
    if s.len() < 3 || s.len() > 80 {
        return None;
    }
    let has_op = s
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | 'x' | 'X'));
    let has_digit = s.chars().any(|c| c.is_ascii_digit());
    if !has_op || !has_digit {
        return None;
    }
    // Reject anything outside math characters
    if !s.chars().all(|c| {
        c.is_ascii_digit()
            || matches!(
                c,
                '+' | '-' | '*' | '/' | '%' | '(' | ')' | '.' | ' ' | 'x' | 'X'
            )
    }) {
        return None;
    }
    let normalized = s.replace(['x', 'X'], "*");
    let mut parser = MathParser {
        bytes: normalized.as_bytes(),
        pos: 0,
    };
    let val = parser.parse_expr()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() || !val.is_finite() {
        return None;
    }
    if (val - val.round()).abs() < 1e-9 && val.abs() < 1e15 {
        Some(format!("{}", val.round() as i64))
    } else {
        let s = format!("{:.6}", val);
        Some(s.trim_end_matches('0').trim_end_matches('.').to_string())
    }
}

struct MathParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> MathParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut left = self.parse_term()?;
        loop {
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    left += self.parse_term()?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    left -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut left = self.parse_unary()?;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    left *= self.parse_unary()?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let r = self.parse_unary()?;
                    if r.abs() < 1e-15 {
                        return None;
                    }
                    left /= r;
                }
                Some(b'%') => {
                    self.pos += 1;
                    let r = self.parse_unary()?;
                    if r.abs() < 1e-15 {
                        return None;
                    }
                    left %= r;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let val = self.parse_expr()?;
            if self.peek() != Some(b')') {
                return None;
            }
            self.pos += 1;
            return Some(val);
        }
        self.skip_ws();
        let start = self.pos;
        let mut dot = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() {
                self.pos += 1;
            } else if b == b'.' && !dot {
                dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse::<f64>()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn entries_version_advances_after_scan_even_when_empty() {
        let catalog = AppCatalog::default();
        let initial = catalog.entries_version();

        catalog.spawn_scan(builtin_entries).join().unwrap();
        let scanned = catalog.entries_version();
        assert!(scanned > initial);
        assert!(!catalog.snapshot().is_empty());
        catalog.spawn_scan(Vec::new).join().unwrap();
        assert!(catalog.entries_version() > scanned);
    }

    #[test]
    fn icons_version_advances_for_positive_and_negative_completions() {
        let catalog = AppCatalog::default();
        let mut previous = catalog.icons_version();

        let icon = RawIcon {
            width: 1,
            height: 1,
            bgra: vec![0; 4],
        };
        for (target, icon) in [("example.exe", Some(icon)), ("missing.exe", None)] {
            catalog
                .icon_cache
                .lock()
                .unwrap()
                .in_flight
                .insert(target.to_owned());
            finish_icon(
                &catalog.icon_cache,
                &catalog.icons_version,
                target.to_owned(),
                icon,
            );
            let updated = catalog.icons_version();
            assert!(updated > previous);
            previous = updated;
        }

        assert!(catalog.icon_cache.lock().unwrap().in_flight.is_empty());
        assert_eq!(catalog.get_icon_async("example.exe").unwrap().width, 1);
        assert!(catalog.get_icon_async("missing.exe").is_none());
        assert!(catalog.icon_worker.lock().unwrap().is_none());
    }

    #[test]
    fn skips_targets_without_spawning_an_icon_worker() {
        let catalog = AppCatalog::default();
        let initial = catalog.icons_version();
        for target in ["ms-settings:wifi", "https://example.org", "action:lock", ""] {
            assert!(catalog.get_icon_async(target).is_none());
            assert!(matches!(
                catalog.icon_cache.lock().unwrap().icons.get(target),
                Some(None)
            ));
        }
        assert!(catalog.icon_worker.lock().unwrap().is_none());
        assert_eq!(catalog.icons_version(), initial);
    }

    #[test]
    fn icon_worker_processes_new_requests_and_exits_when_catalog_drops() {
        fn wait_until(mut ready: impl FnMut() -> bool, failure: &str) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ready() {
                assert!(Instant::now() < deadline, "{failure}");
                thread::sleep(Duration::from_millis(1));
            }
        }

        let catalog = AppCatalog::default();
        let cache = Arc::clone(&catalog.icon_cache);
        for target in ["chalzdock-test-first.exe", "chalzdock-test-second.exe"] {
            let version = catalog.icons_version();
            catalog.get_icon_async(target);
            wait_until(
                || catalog.icons_version() > version,
                "icon worker did not process the queued target",
            );
            assert!(cache.lock().unwrap().icons.contains_key(target));
        }
        let worker_thread = catalog
            .icon_worker
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .thread
            .take()
            .unwrap();
        assert!(!worker_thread.is_finished());

        let last_target = "chalzdock-test-final.exe";
        catalog.get_icon_async(last_target);
        drop(catalog);
        wait_until(
            || worker_thread.is_finished(),
            "icon worker did not exit after catalog drop",
        );
        worker_thread.join().unwrap();
        assert!(cache.lock().unwrap().icons.contains_key(last_target));
    }

    #[test]
    fn replacement_versions_are_newer_and_late_updates_do_not_collide() {
        let old = AppCatalog::default();
        old.spawn_scan(Vec::new).join().unwrap();
        finish_icon(&old.icon_cache, &old.icons_version, "old.exe".into(), None);

        let replacement = AppCatalog::default();
        assert!(replacement.entries_version() > old.entries_version());
        assert!(replacement.icons_version() > old.icons_version());
        finish_icon(&old.icon_cache, &old.icons_version, "late.exe".into(), None);
        finish_icon(
            &replacement.icon_cache,
            &replacement.icons_version,
            "new.exe".into(),
            None,
        );
        assert!(replacement.icons_version() > old.icons_version());
    }

    #[test]
    fn precomputed_search_preserves_scores_and_order() {
        let catalog = AppCatalog::default();
        let mut entries = builtin_entries();
        entries[0].is_pinned = true;
        *catalog.entries.lock().unwrap() = entries.clone();
        for query in ["  S  ", "Sys", " CALC ", "pro perf", "eXpl", "xyz"] {
            let mut expected: Vec<_> = entries
                .iter()
                .filter_map(|entry| {
                    let score = fuzzy_score(query, &entry.name)
                        .max(fuzzy_score(query, &entry.subtitle) - 18)
                        + if entry.is_pinned { 8 } else { 0 };
                    (score > 0).then_some((score, entry.name.to_ascii_lowercase(), &entry.id))
                })
                .collect();
            expected.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            let actual = catalog.search(query, 4);
            assert_eq!(
                actual.iter().map(|entry| &entry.id).collect::<Vec<_>>(),
                expected
                    .into_iter()
                    .take(4)
                    .map(|(_, _, id)| id)
                    .collect::<Vec<_>>(),
            );
        }
    }

    #[test]
    fn evaluates_spotlight_math_safely() {
        assert_eq!(evaluate_math("2 + 2"), Some("4".into()));
        assert_eq!(evaluate_math("(1366 * 2) + 48 / 4"), Some("2744".into()));
        assert_eq!(evaluate_math("10 / 4"), Some("2.5".into()));
        assert_eq!(evaluate_math("10 / 0"), None);
        assert_eq!(evaluate_math("spotify"), None);
    }

    #[test]
    fn fuzzy_matcher_ranks_prefix_above_subsequence() {
        assert!(fuzzy_score("spo", "Spotify") > fuzzy_score("sft", "Spotify"));
        assert_eq!(fuzzy_score("discord", "Discord"), 100);
        assert_eq!(fuzzy_score("xyz", "Spotify"), 0);
    }

    #[test]
    fn searching_update_finds_windows_update_entry() {
        let catalog = AppCatalog::default();
        *catalog.entries.lock().unwrap() = builtin_entries();
        let results = catalog.search("update", 8);
        assert!(
            results
                .iter()
                .any(|entry| entry.name == "Windows Update" && entry.target == "ms-settings:windowsupdate"),
            "expected Windows Update in search results for 'update', got: {:?}",
            results.iter().map(|e| (&e.name, &e.target)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn apps_folder_scan_finds_store_apps_and_extracts_icon() {
        let _com = ComApartmentGuard::enter();
        let apps = scan_apps_folder();
        assert!(!apps.is_empty(), "FOLDERID_AppsFolder should enumerate apps");
        for entry in &apps {
            assert!(entry.target.starts_with("shell:AppsFolder\\"));
            assert!(entry.target.len() > "shell:AppsFolder\\".len());
            assert!(
                !entry
                    .target
                    .chars()
                    .any(|c| matches!(c, '&' | '|' | '^' | '%' | '<' | '>' | ';' | '"' | '\r' | '\n')),
                "unsafe cmd metacharacter in target: {}",
                entry.target
            );
        }
        if let Some(store) = apps
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case("Microsoft Store"))
        {
            let icon = extract_icon(&store.target, 48).expect("Microsoft Store icon should extract");
            assert!(icon.width > 0 && icon.height > 0);
            assert_eq!(icon.bgra.len(), (icon.width * icon.height * 4) as usize);
        }
    }

    #[test]
    fn store_search_ranks_microsoft_store_above_subsequence_matches() {
        let catalog = AppCatalog::default();
        let entries = vec![
            AppEntry {
                id: "lnk:steps recorder".into(),
                name: "Steps Recorder".into(),
                subtitle: "Application".into(),
                target: "psr.exe".into(),
                is_pinned: false,
                is_system: false,
                name_lower: "steps recorder".into(),
                subtitle_lower: "application".into(),
            },
            AppEntry {
                id: "lnk:install additional".into(),
                name: "Install Additional...".into(),
                subtitle: "Application".into(),
                target: "setup.exe".into(),
                is_pinned: false,
                is_system: false,
                name_lower: "install additional...".into(),
                subtitle_lower: "application".into(),
            },
            AppEntry {
                id: "apps:yappity".into(),
                name: "Yappity".into(),
                subtitle: "Microsoft Store app".into(),
                target: "shell:AppsFolder\\Yappity_example!App".into(),
                is_pinned: false,
                is_system: false,
                name_lower: "yappity".into(),
                subtitle_lower: "microsoft store app".into(),
            },
            AppEntry {
                id: "apps:microsoft.windowsstore".into(),
                name: "Microsoft Store".into(),
                subtitle: "Microsoft Store app".into(),
                target: "shell:AppsFolder\\Microsoft.WindowsStore_8wekyb3d8bbwe!App".into(),
                is_pinned: false,
                is_system: false,
                name_lower: "microsoft store".into(),
                subtitle_lower: "microsoft store app".into(),
            },
        ];
        *catalog.entries.lock().unwrap() = entries;

        let results = catalog.search("store", 6);
        assert!(!results.is_empty());
        assert_eq!(results[0].name, "Microsoft Store");
    }

    #[test]
    fn searching_focus_and_tools_entries_finds_exact_targets() {
        let catalog = AppCatalog::default();
        *catalog.entries.lock().unwrap() = builtin_entries();

        for (query, expected_name, expected_target) in [
            ("color", "Color Picker", "action:color_picker"),
            ("snip", "Snip to Shelf", "action:region_snip"),
            ("disturb", "Do Not Disturb", "action:toggle_dnd"),
            ("ocr", "Text Extractor (OCR)", "action:text_extract"),
            ("text extractor", "Text Extractor (OCR)", "action:text_extract"),
            ("awake", "Keep Awake (Caffeine)", "action:cycle_awake"),
            ("caffeine", "Keep Awake (Caffeine)", "action:cycle_awake"),
            (
                "chalzdock update",
                "Check for ChalzDock Updates",
                "action:check_updates",
            ),
            (
                "check for chalzdock updates",
                "Check for ChalzDock Updates",
                "action:check_updates",
            ),
        ] {
            let results = catalog.search(query, 8);
            assert!(
                results
                    .iter()
                    .any(|entry| entry.name == expected_name && entry.target == expected_target),
                "expected {expected_name} ({expected_target}) for query '{query}', got: {:?}",
                results.iter().map(|e| (&e.name, &e.target)).collect::<Vec<_>>()
            );
        }
    }
}
