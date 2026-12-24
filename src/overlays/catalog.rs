use crate::config::StartPinnedApp;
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

#[derive(Debug, Clone, Default)]
struct StartPinRules {
    pinned: Vec<StartPinnedApp>,
    unpinned: Vec<String>,
}

/// Normalizes a launch target path/URI for stable cross-reload Start pin identity.
pub fn canonical_target_key(target: &str) -> String {
    let trimmed = target.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.replace('/', "\\").to_ascii_lowercase()
}

/// Returns the best canonical target string for a Dock item (`launch_target` preferred over `exe_path`).
pub fn canonical_item_target(item: &DockAppItem) -> String {
    let raw = if !item.launch_target.trim().is_empty() {
        item.launch_target.as_str()
    } else {
        item.exe_path.as_str()
    };
    raw.trim().trim_matches('"').trim().to_string()
}

/// Produces a stable Start pin/unpin key that distinguishes same-name shortcuts with different targets.
pub fn stable_start_pin_key(id: &str, target: &str, name: &str) -> String {
    let norm_target = canonical_target_key(target);
    if !norm_target.is_empty() {
        return format!("target:{norm_target}");
    }
    let norm_id = id.trim().to_ascii_lowercase();
    if !norm_id.is_empty() {
        return format!("id:{norm_id}");
    }
    format!("name:{}", name.trim().to_ascii_lowercase())
}

fn entry_dedupe_key(id: &str, target: &str, name_lower: &str) -> String {
    stable_start_pin_key(id, target, name_lower)
}

fn same_app_identity(
    a_id: &str,
    a_target: &str,
    a_name_lower: &str,
    b_id: &str,
    b_target: &str,
    b_name_lower: &str,
) -> bool {
    let at = canonical_target_key(a_target);
    let bt = canonical_target_key(b_target);
    if !at.is_empty() && !bt.is_empty() {
        return at == bt;
    }
    if !a_id.is_empty() && !b_id.is_empty() && a_id.eq_ignore_ascii_case(b_id) {
        return true;
    }
    at.is_empty() && bt.is_empty() && a_name_lower == b_name_lower
}

fn is_legacy_unpin_unambiguous(
    key_lower: &str,
    name_counts: &HashMap<String, usize>,
    id_counts: &HashMap<String, usize>,
) -> bool {
    let by_name = name_counts.get(key_lower).copied().unwrap_or(0);
    let by_id = id_counts.get(key_lower).copied().unwrap_or(0);
    (by_name == 1 && by_id <= 1) || (by_id == 1 && by_name <= 1)
}

fn matches_unpin_rule(
    id: &str,
    target: &str,
    name_lower: &str,
    unpinned: &[String],
    name_counts: &HashMap<String, usize>,
    id_counts: &HashMap<String, usize>,
) -> bool {
    let target_norm = canonical_target_key(target);
    let id_lower = id.trim().to_ascii_lowercase();
    for raw in unpinned {
        let key = raw.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        if let Some(t) = key.strip_prefix("target:") {
            if !target_norm.is_empty() && target_norm == t {
                return true;
            }
        } else if let Some(rule_id) = key.strip_prefix("id:") {
            if !id_lower.is_empty() && id_lower == rule_id {
                return true;
            }
        } else if let Some(rule_name) = key.strip_prefix("name:") {
            if target_norm.is_empty()
                && name_lower == rule_name
                && name_counts.get(name_lower).copied().unwrap_or(0) <= 1
            {
                return true;
            }
        } else {
            // Legacy bare string (name or id): only apply when unambiguous across distinct apps
            if (name_lower == key || id_lower == key)
                && is_legacy_unpin_unambiguous(&key, name_counts, id_counts)
            {
                return true;
            }
        }
    }
    false
}

pub struct AppCatalog {
    entries: Arc<Mutex<Vec<AppEntry>>>,
    entries_version: Arc<AtomicU64>,
    pin_rules: Arc<Mutex<StartPinRules>>,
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
            pin_rules: Arc::default(),
            recent: Vec::new(),
            icon_cache: Arc::default(),
            icons_version: Arc::new(AtomicU64::new(next_catalog_version())),
            icon_worker: Mutex::default(),
        }
    }
}

impl AppCatalog {
    #[allow(dead_code)]
    pub fn start(pinned: &[DockAppItem]) -> Self {
        Self::start_with_pins(pinned, &[], &[])
    }

    pub fn start_with_pins(
        pinned: &[DockAppItem],
        start_pinned: &[StartPinnedApp],
        start_unpinned: &[String],
    ) -> Self {
        let catalog = Self::build_initial(pinned, start_pinned, start_unpinned);
        catalog.spawn_scan(scan_installed_apps);
        catalog
    }

    fn build_initial(
        pinned: &[DockAppItem],
        start_pinned: &[StartPinnedApp],
        start_unpinned: &[String],
    ) -> Self {
        let mut name_counts: HashMap<String, usize> = HashMap::new();
        let mut id_counts: HashMap<String, usize> = HashMap::new();
        let mut seen_for_count: HashSet<String> = HashSet::new();
        for sp in start_pinned {
            let nl = sp.name.to_ascii_lowercase();
            let dk = entry_dedupe_key(&sp.id, &sp.target, &nl);
            if seen_for_count.insert(dk) {
                *name_counts.entry(nl).or_insert(0) += 1;
                *id_counts.entry(sp.id.to_ascii_lowercase()).or_insert(0) += 1;
            }
        }
        for p in pinned {
            let nl = p.name.to_ascii_lowercase();
            let tgt = canonical_item_target(p);
            let dk = entry_dedupe_key(&p.id, &tgt, &nl);
            if seen_for_count.insert(dk) {
                *name_counts.entry(nl).or_insert(0) += 1;
                *id_counts.entry(p.id.to_ascii_lowercase()).or_insert(0) += 1;
            }
        }

        let mut initial = Vec::new();
        let mut seen = HashSet::new();

        for sp in start_pinned {
            let name_lower = sp.name.to_ascii_lowercase();
            if matches_unpin_rule(
                &sp.id,
                &sp.target,
                &name_lower,
                start_unpinned,
                &name_counts,
                &id_counts,
            ) {
                continue;
            }
            let dedupe = entry_dedupe_key(&sp.id, &sp.target, &name_lower);
            if seen.insert(dedupe) {
                initial.push(AppEntry {
                    id: sp.id.clone(),
                    name: sp.name.clone(),
                    subtitle: "Pinned app".to_string(),
                    target: sp.target.clone(),
                    is_pinned: true,
                    is_system: false,
                    name_lower,
                    subtitle_lower: "pinned app".to_string(),
                });
            }
        }

        for p in pinned {
            let name_lower = p.name.to_ascii_lowercase();
            let target = canonical_item_target(p);
            if matches_unpin_rule(
                &p.id,
                &target,
                &name_lower,
                start_unpinned,
                &name_counts,
                &id_counts,
            ) {
                continue;
            }
            let dedupe = entry_dedupe_key(&p.id, &target, &name_lower);
            if seen.insert(dedupe) {
                initial.push(AppEntry {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    subtitle: "Pinned app".to_string(),
                    target,
                    is_pinned: true,
                    is_system: false,
                    name_lower,
                    subtitle_lower: "pinned app".to_string(),
                });
            }
        }

        for b in builtin_entries() {
            let dedupe = entry_dedupe_key(&b.id, &b.target, &b.name_lower);
            if seen.insert(dedupe) {
                initial.push(b);
            }
        }

        Self {
            entries: Arc::new(Mutex::new(initial)),
            pin_rules: Arc::new(Mutex::new(StartPinRules {
                pinned: start_pinned.to_vec(),
                unpinned: start_unpinned.to_vec(),
            })),
            recent: load_recent(),
            ..Self::default()
        }
    }

    pub fn is_start_pinned(&self, item: &DockAppItem) -> bool {
        let name_l = item.name.to_ascii_lowercase();
        let target = canonical_item_target(item);
        let Ok(list) = self.entries.lock() else {
            return false;
        };
        list.iter().any(|e| {
            e.is_pinned && same_app_identity(&e.id, &e.target, &e.name_lower, &item.id, &target, &name_l)
        })
    }

    pub fn set_start_pinned(&self, item: &DockAppItem, pinned: bool) {
        let name_l = item.name.to_ascii_lowercase();
        let target = canonical_item_target(item);
        let stable_key = stable_start_pin_key(&item.id, &target, &item.name);

        if let Ok(mut rules) = self.pin_rules.lock() {
            if pinned {
                rules.unpinned.retain(|k| {
                    let kl = k.trim().to_ascii_lowercase();
                    kl != stable_key
                });
                if !rules.pinned.iter().any(|sp| {
                    same_app_identity(
                        &sp.id,
                        &sp.target,
                        &sp.name.to_ascii_lowercase(),
                        &item.id,
                        &target,
                        &name_l,
                    )
                }) {
                    rules.pinned.push(StartPinnedApp {
                        id: item.id.clone(),
                        name: item.name.clone(),
                        target: target.clone(),
                    });
                }
            } else {
                rules.pinned.retain(|sp| {
                    !same_app_identity(
                        &sp.id,
                        &sp.target,
                        &sp.name.to_ascii_lowercase(),
                        &item.id,
                        &target,
                        &name_l,
                    )
                });
                if !rules
                    .unpinned
                    .iter()
                    .any(|k| k.trim().eq_ignore_ascii_case(&stable_key))
                {
                    rules.unpinned.push(stable_key);
                }
            }
        }

        if let Ok(mut list) = self.entries.lock() {
            let mut matched = false;
            for entry in list.iter_mut() {
                if same_app_identity(
                    &entry.id,
                    &entry.target,
                    &entry.name_lower,
                    &item.id,
                    &target,
                    &name_l,
                ) {
                    entry.is_pinned = pinned;
                    if pinned && entry.subtitle.is_empty() {
                        entry.subtitle = "Pinned app".to_string();
                        entry.subtitle_lower = "pinned app".to_string();
                    }
                    matched = true;
                }
            }
            if !matched && pinned {
                list.push(AppEntry {
                    id: item.id.clone(),
                    name: item.name.clone(),
                    subtitle: "Pinned app".to_string(),
                    target,
                    is_pinned: true,
                    is_system: false,
                    name_lower: name_l,
                    subtitle_lower: "pinned app".to_string(),
                });
            }
            list.sort_by(|a, b| {
                b.is_pinned
                    .cmp(&a.is_pinned)
                    .then_with(|| a.name_lower.cmp(&b.name_lower))
                    .then_with(|| canonical_target_key(&a.target).cmp(&canonical_target_key(&b.target)))
            });
        }
        self.entries_version
            .store(next_catalog_version(), Ordering::Release);
    }

    fn spawn_scan(
        &self,
        scan: impl FnOnce() -> Vec<AppEntry> + Send + 'static,
    ) -> thread::JoinHandle<()> {
        let bg_entries = Arc::clone(&self.entries);
        let version = Arc::clone(&self.entries_version);
        let pin_rules = Arc::clone(&self.pin_rules);
        thread::spawn(move || {
            let scanned = scan();
            let rules_snap = pin_rules
                .lock()
                .map(|r| r.clone())
                .unwrap_or_default();
            if let Ok(mut list) = bg_entries.lock() {
                let mut existing: HashSet<String> = list
                    .iter()
                    .map(|e| entry_dedupe_key(&e.id, &e.target, &e.name_lower))
                    .collect();

                let mut name_counts: HashMap<String, usize> = HashMap::new();
                let mut id_counts: HashMap<String, usize> = HashMap::new();
                for e in list.iter().chain(scanned.iter()) {
                    *name_counts.entry(e.name_lower.clone()).or_insert(0) += 1;
                    *id_counts.entry(e.id.to_ascii_lowercase()).or_insert(0) += 1;
                }

                for mut item in scanned {
                    let dedupe = entry_dedupe_key(&item.id, &item.target, &item.name_lower);
                    if existing.insert(dedupe) {
                        let explicitly_unpinned = matches_unpin_rule(
                            &item.id,
                            &item.target,
                            &item.name_lower,
                            &rules_snap.unpinned,
                            &name_counts,
                            &id_counts,
                        );
                        let explicitly_pinned = !explicitly_unpinned
                            && rules_snap.pinned.iter().any(|sp| {
                                same_app_identity(
                                    &sp.id,
                                    &sp.target,
                                    &sp.name.to_ascii_lowercase(),
                                    &item.id,
                                    &item.target,
                                    &item.name_lower,
                                )
                            });
                        item.is_pinned = explicitly_pinned;
                        list.push(item);
                    }
                }
                list.sort_by(|a, b| {
                    b.is_pinned
                        .cmp(&a.is_pinned)
                        .then_with(|| a.name_lower.cmp(&b.name_lower))
                        .then_with(|| {
                            canonical_target_key(&a.target).cmp(&canonical_target_key(&b.target))
                        })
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
                name: name.to_string(),
                subtitle: sub.to_string(),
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
                "Microsoft Store app"
            } else {
                "Application"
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
            let norm_target = canonical_target_key(&target);
            out.push(AppEntry {
                id: format!("lnk:{norm_target}"),
                name,
                subtitle: "Application".to_string(),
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitConversion {
    pub display: String,
    pub copy_value: String,
    pub subtitle: String,
}

#[derive(PartialEq, Eq)]
enum UnitDomain {
    Length,
    Mass,
    Temperature,
    Storage,
    Typography,
}

struct Unit {
    domain: UnitDomain,
    symbol: &'static str,
    scale: f64,
    // Reading in this unit at zero in the domain's base unit (e.g. 32 °F at 0 °C).
    zero: f64,
}

fn lookup_unit(name: &str) -> Option<Unit> {
    use UnitDomain::*;
    let (domain, symbol, scale, zero) = match name {
        "mm" => (Length, "mm", 0.001, 0.0),
        "cm" => (Length, "cm", 0.01, 0.0),
        "m" => (Length, "m", 1.0, 0.0),
        "km" => (Length, "km", 1000.0, 0.0),
        "in" | "inch" | "inches" => (Length, "in", 0.0254, 0.0),
        "ft" | "foot" | "feet" => (Length, "ft", 0.3048, 0.0),
        "yd" | "yard" | "yards" => (Length, "yd", 0.9144, 0.0),
        "mi" | "mile" | "miles" => (Length, "mi", 1609.344, 0.0),
        "mg" => (Mass, "mg", 0.001, 0.0),
        "g" => (Mass, "g", 1.0, 0.0),
        "kg" => (Mass, "kg", 1000.0, 0.0),
        "oz" => (Mass, "oz", 28.349_523_125, 0.0),
        "lb" | "lbs" => (Mass, "lb", 453.592_37, 0.0),
        "c" | "celsius" => (Temperature, "°C", 1.0, 0.0),
        "f" | "fahrenheit" => (Temperature, "°F", 5.0 / 9.0, 32.0),
        "k" | "kelvin" => (Temperature, "K", 1.0, 273.15),
        "b" | "bytes" => (Storage, "B", 1.0, 0.0),
        "kb" => (Storage, "kB", 1e3, 0.0),
        "mb" => (Storage, "MB", 1e6, 0.0),
        "gb" => (Storage, "GB", 1e9, 0.0),
        "tb" => (Storage, "TB", 1e12, 0.0),
        "kib" => (Storage, "KiB", 1024.0, 0.0),
        "mib" => (Storage, "MiB", 1_048_576.0, 0.0),
        "gib" => (Storage, "GiB", 1_073_741_824.0, 0.0),
        "tib" => (Storage, "TiB", 1_099_511_627_776.0, 0.0),
        "px" => (Typography, "px", 1.0, 0.0),
        "rem" => (Typography, "rem", 16.0, 0.0),
        "em" => (Typography, "em", 16.0, 0.0),
        "pt" => (Typography, "pt", 4.0 / 3.0, 0.0),
        _ => return None,
    };
    Some(Unit {
        domain,
        symbol,
        scale,
        zero,
    })
}

pub fn evaluate_unit_conversion(query: &str) -> Option<UnitConversion> {
    let query = query.trim();
    let lower = query.to_ascii_lowercase();
    // Read word separators from the right so "12 in in ft" keeps the source inch.
    let (source, target) =
        if let Some(pair) = lower.split_once("->").or_else(|| lower.split_once('=')) {
            pair
        } else {
            let (head, target) = lower.rsplit_once(char::is_whitespace)?;
            let (source, separator) = head.trim_end().rsplit_once(char::is_whitespace)?;
            if !matches!(separator, "to" | "in") {
                return None;
            }
            (source, target)
        };
    let source = source.trim_end();
    let number = source.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let from = lookup_unit(&source[number.len()..])?;
    let to = lookup_unit(target.trim())?;
    let value = number.trim_end().parse::<f64>().ok()?;
    if from.domain != to.domain || !value.is_finite() {
        return None;
    }
    let converted = (value - from.zero) * (from.scale / to.scale) + to.zero;
    if !converted.is_finite() {
        return None;
    }
    let result = if converted == 0.0 {
        "0".to_owned()
    } else if converted.abs() < 0.0001 {
        let formatted = format!("{converted:.4e}");
        let (mantissa, exponent) = formatted.split_once('e')?;
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        format!("{mantissa}e{exponent}")
    } else {
        format!("{converted:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    };
    Some(UnitConversion {
        display: format!("{result} {}", to.symbol),
        copy_value: result,
        subtitle: format!("{query}  •  Press Enter to copy result"),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightCommandKind {
    Sleep,
    Lock,
    Restart,
    Shutdown,
    EmptyRecycleBin,
    OpenSettings,
    OpenControlCenter,
    OpenSystemMonitor,
    ToggleKeepAwake,
    ToggleDnd,
    StartColorPicker,
    StartRegionSnip,
    StartTextExtract,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotlightCommandMatch {
    pub kind: SpotlightCommandKind,
    pub title: String,
    pub subtitle: String,
}

pub fn match_spotlight_commands(query: &str) -> Vec<SpotlightCommandMatch> {
    use SpotlightCommandKind::*;
    let query = query.trim();
    if query.chars().nth(1).is_none() {
        return Vec::new();
    }
    let query = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let commands: &[(SpotlightCommandKind, &str, &str, &[&str])] = &[
        (Sleep, "Sleep", "Put this PC to sleep", &["sleep"]),
        (Lock, "Lock", "Lock this PC", &["lock", "lock pc"]),
        (
            Restart,
            "Restart",
            "Restart this PC",
            &["restart", "reboot"],
        ),
        (
            Shutdown,
            "Shut Down",
            "Turn off this PC",
            &["shutdown", "shut down", "power off"],
        ),
        (
            EmptyRecycleBin,
            "Empty Recycle Bin",
            "Permanently delete recycled items",
            &["empty bin", "empty recycle bin", "empty trash"],
        ),
        (
            OpenSettings,
            "Settings",
            "Open ChalzDock settings",
            &["settings"],
        ),
        (
            OpenControlCenter,
            "Control Center",
            "Open Control Center",
            &["control center"],
        ),
        (
            OpenSystemMonitor,
            "System Monitor",
            "View system performance",
            &["system monitor"],
        ),
        (
            ToggleKeepAwake,
            "Keep Awake",
            "Toggle Keep Awake",
            &["keep awake", "caffeine"],
        ),
        (
            ToggleDnd,
            "Do Not Disturb",
            "Toggle Do Not Disturb",
            &["dnd", "do not disturb", "focus"],
        ),
        (
            StartColorPicker,
            "Color Picker",
            "Pick a color from the screen",
            &["color picker"],
        ),
        (
            StartRegionSnip,
            "Region Snip",
            "Capture part of the screen",
            &["snip", "screenshot"],
        ),
        (
            StartTextExtract,
            "Extract Text",
            "Copy text from the screen",
            &["ocr", "extract text"],
        ),
    ];
    commands
        .iter()
        .filter(|(kind, _, _, aliases)| match kind {
            Sleep | Lock | Restart | Shutdown | EmptyRecycleBin => {
                aliases.contains(&query.as_str())
            }
            OpenSettings | OpenControlCenter | OpenSystemMonitor | ToggleKeepAwake | ToggleDnd
            | StartColorPicker | StartRegionSnip | StartTextExtract => {
                aliases.iter().any(|alias| alias.contains(&query))
            }
        })
        .map(|&(kind, title, subtitle, _)| SpotlightCommandMatch {
            kind,
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
        })
        .collect()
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

    fn assert_conversions(cases: &[(&str, &str)]) {
        for &(query, expected) in cases {
            let result = evaluate_unit_conversion(query).unwrap_or_else(|| panic!("{query}"));
            assert_eq!(result.display, expected, "{query}");
            assert_eq!(
                result.copy_value,
                expected.split_once(' ').unwrap().0,
                "{query}"
            );
            assert!(result.subtitle.contains(query.trim()));
        }
    }

    #[test]
    fn conversion_length_supports_aliases_and_unambiguous_inches() {
        assert_conversions(&[
            ("10km to mi", "6.2137 mi"),
            ("  1 MILE   IN   yards  ", "1760 yd"),
            ("3 feet -> inches", "36 in"),
            ("12 in in ft", "1 ft"),
            ("1inch=mm", "25.4 mm"),
            ("1 foot to cm", "30.48 cm"),
            ("1 yard to m", "0.9144 m"),
            ("1760 yd to miles", "1 mi"),
            ("-.00001m to km", "-1e-8 km"),
        ]);
    }

    #[test]
    fn conversion_mass_rounds_to_four_decimals_and_trims_zeroes() {
        assert_conversions(&[
            ("1kg to lbs", "2.2046 lb"),
            ("1 lb = g", "453.5924 g"),
            ("16oz->lb", "1 lb"),
            ("500mg in g", "0.5 g"),
            (".5 lbs to oz", "8 oz"),
        ]);
    }

    #[test]
    fn conversion_temperature_applies_offsets_in_both_directions() {
        assert_conversions(&[
            ("32 c in f", "89.6 °F"),
            ("-40 f to c", "-40 °C"),
            ("32 Fahrenheit to Kelvin", "273.15 K"),
            ("-273.15 Celsius = k", "0 K"),
            ("0K -> fahrenheit", "-459.67 °F"),
            ("273.15K to celsius", "0 °C"),
        ]);
    }

    #[test]
    fn conversion_storage_distinguishes_decimal_and_binary_prefixes() {
        assert_conversions(&[
            ("2048 mb to gb", "2.048 GB"),
            ("1TB to GB", "1000 GB"),
            ("1 TiB to GiB", "1024 GiB"),
            ("1 GiB to MB", "1073.7418 MB"),
            ("1 gb in mib", "953.6743 MiB"),
            ("1kib to bytes", "1024 B"),
            ("1000b to KB", "1 kB"),
        ]);
    }

    #[test]
    fn conversion_preserves_small_nonzero_display_and_copy_values() {
        assert_conversions(&[
            ("1 B to GB", "1e-9 GB"),
            ("1 B to TB", "1e-12 TB"),
            ("1 B to GiB", "9.3132e-10 GiB"),
            ("-1 B to GB", "-1e-9 GB"),
            ("0.0001 m to m", "0.0001 m"),
            ("-0 m to m", "0 m"),
        ]);
    }

    #[test]
    fn conversion_typography_uses_sixteen_pixel_em_and_rem() {
        assert_conversions(&[
            ("24 px to rem", "1.5 rem"),
            ("1em to pt", "12 pt"),
            ("12 pt in px", "16 px"),
            ("1rem=em", "1 em"),
        ]);
    }

    #[test]
    fn conversion_rejects_invalid_queries_and_nonfinite_results() {
        for query in [
            "",
            "to",
            "km to mi",
            "10 km",
            "10 km to kg",
            "1 px to mm",
            "1 gb to g",
            "1 c in cm",
            "10 km as mi",
            "1 ft to unknown",
            "1 in to in extra",
            "1..2m to cm",
            "1m=cm=mm",
            "1 km to 🐈",
            "NaN m to km",
            "-inf g to kg",
            "1e999 m to km",
            "1e308 tb to b",
        ] {
            assert_eq!(evaluate_unit_conversion(query), None, "{query}");
        }
    }

    #[test]
    fn spotlight_commands_match_each_alias_once() {
        use SpotlightCommandKind::*;
        for (query, kind) in [
            ("sleep", Sleep),
            ("lock", Lock),
            ("lock pc", Lock),
            ("restart", Restart),
            ("reboot", Restart),
            ("shutdown", Shutdown),
            ("shut down", Shutdown),
            ("power off", Shutdown),
            ("empty bin", EmptyRecycleBin),
            ("empty recycle bin", EmptyRecycleBin),
            ("empty trash", EmptyRecycleBin),
            ("  EMPTY  Recycle\tBIN  ", EmptyRecycleBin),
            ("settings", OpenSettings),
            ("control center", OpenControlCenter),
            ("system monitor", OpenSystemMonitor),
            ("keep awake", ToggleKeepAwake),
            ("caffeine", ToggleKeepAwake),
            ("dnd", ToggleDnd),
            ("do not disturb", ToggleDnd),
            ("focus", ToggleDnd),
            ("color picker", StartColorPicker),
            ("snip", StartRegionSnip),
            ("screenshot", StartRegionSnip),
            ("ocr", StartTextExtract),
            ("extract text", StartTextExtract),
        ] {
            let results = match_spotlight_commands(query);
            assert_eq!(results.len(), 1, "{query}");
            assert_eq!(results[0].kind, kind, "{query}");
            assert!(!results[0].title.is_empty() && !results[0].subtitle.is_empty());
        }
    }

    #[test]
    fn power_and_recycle_commands_reject_partial_aliases_and_extra_words() {
        use SpotlightCommandKind::*;
        for query in [
            "re",
            "em",
            "sh",
            "sl",
            "lo",
            "  REB  ",
            "recy",
            "bin",
            "empty recycle",
            "shut",
            "power",
            "sleep now",
            "restart later",
            "empty trash now",
        ] {
            assert!(
                !match_spotlight_commands(query).iter().any(|row| matches!(
                    row.kind,
                    Sleep | Lock | Restart | Shutdown | EmptyRecycleBin
                )),
                "{query}"
            );
        }
    }

    #[test]
    fn spotlight_commands_match_prefixes_and_words_without_one_letter_noise() {
        use SpotlightCommandKind::*;
        for (query, kind) in [
            ("  SET  ", OpenSettings),
            ("  SYSTEM   mo", OpenSystemMonitor),
            ("pick", StartColorPicker),
            ("awake", ToggleKeepAwake),
            ("ffei", ToggleKeepAwake),
            ("do", ToggleDnd),
            ("disturb", ToggleDnd),
        ] {
            let results = match_spotlight_commands(query);
            assert_eq!(results.len(), 1, "{query}");
            assert_eq!(results[0].kind, kind);
        }
        let shared = match_spotlight_commands("co");
        assert_eq!(shared.len(), 2);
        assert!(shared.iter().any(|row| row.kind == OpenControlCenter));
        assert!(shared.iter().any(|row| row.kind == StartColorPicker));
        for query in [
            "",
            " ",
            " s ",
            "é",
            "ocra",
            "boot",
            "reboot later",
            "kill app",
        ] {
            assert!(match_spotlight_commands(query).is_empty(), "{query}");
        }
    }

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

    #[test]
    fn distinct_same_name_shortcuts_persist_independent_start_pin_state_across_reload_reset_and_rescan() {
        let make_dock_item = |id: &str, name: &str, target: &str| DockAppItem {
            id: id.into(),
            name: name.into(),
            launch_target: target.into(),
            exe_path: target.into(),
            package_family: None,
            is_pinned: true,
            is_running: false,
            is_active: false,
            hwnds: Vec::new(),
            window_titles: Vec::new(),
            icon: None,
        };

        let term_a = make_dock_item("pin:term_a", "Terminal", r"C:\ToolsA\Terminal.exe");
        let term_b = make_dock_item("pin:term_b", "Terminal", r"C:\ToolsB\Terminal.exe");
        let dock_pinned = vec![term_a.clone(), term_b.clone()];

        // Both distinct same-name apps start pinned independently without conflation
        let cat = AppCatalog::build_initial(&dock_pinned, &[], &[]);
        assert!(cat.is_start_pinned(&term_a));
        assert!(cat.is_start_pinned(&term_b));

        // Unpin only Terminal A; Terminal B must remain pinned
        cat.set_start_pinned(&term_a, false);
        assert!(!cat.is_start_pinned(&term_a));
        assert!(cat.is_start_pinned(&term_b));

        // Reload with persisted target-scoped unpin key keeps A unpinned and B pinned
        let key_a = stable_start_pin_key(&term_a.id, &term_a.launch_target, &term_a.name);
        let reloaded = AppCatalog::build_initial(&dock_pinned, &[], std::slice::from_ref(&key_a));
        assert!(!reloaded.is_start_pinned(&term_a));
        assert!(reloaded.is_start_pinned(&term_b));

        // Background rescan returning both same-name shortcuts preserves both entries & pin states
        let handle = reloaded.spawn_scan(move || {
            vec![
                AppEntry {
                    id: r"lnk:c:\toolsa\terminal.exe".into(),
                    name: "Terminal".into(),
                    subtitle: "Application".into(),
                    target: r"C:\ToolsA\Terminal.exe".into(),
                    is_pinned: false,
                    is_system: false,
                    name_lower: "terminal".into(),
                    subtitle_lower: "application".into(),
                },
                AppEntry {
                    id: r"lnk:c:\toolsb\terminal.exe".into(),
                    name: "Terminal".into(),
                    subtitle: "Application".into(),
                    target: r"C:\ToolsB\Terminal.exe".into(),
                    is_pinned: false,
                    is_system: false,
                    name_lower: "terminal".into(),
                    subtitle_lower: "application".into(),
                },
            ]
        });
        handle.join().unwrap();
        assert!(!reloaded.is_start_pinned(&term_a));
        assert!(reloaded.is_start_pinned(&term_b));
        let terminals: Vec<_> = reloaded
            .snapshot()
            .into_iter()
            .filter(|e| e.name == "Terminal")
            .collect();
        assert_eq!(terminals.len(), 2, "both distinct same-name shortcuts must coexist");

        // Ambiguous legacy bare name ("terminal") does not conflate two distinct same-name apps
        let legacy_ambiguous = AppCatalog::build_initial(&dock_pinned, &[], &["terminal".into()]);
        assert!(legacy_ambiguous.is_start_pinned(&term_a));
        assert!(legacy_ambiguous.is_start_pinned(&term_b));

        // Unambiguous legacy bare name still works for a single unique app
        let single_dock = vec![term_a.clone()];
        let legacy_unique = AppCatalog::build_initial(&single_dock, &[], &["terminal".into()]);
        assert!(!legacy_unique.is_start_pinned(&term_a));

        // Reset clears custom overrides and restores both default Dock-pinned Start entries
        let reset = AppCatalog::build_initial(&dock_pinned, &[], &[]);
        assert!(reset.is_start_pinned(&term_a));
        assert!(reset.is_start_pinned(&term_b));
    }
}
