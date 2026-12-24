//! Local-only one-second foreground sampling. The worker owns all disk I/O.
use super::calendar::{self, MONTHS, WEEKDAYS};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            SystemInformation::GetTickCount64,
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
};

const DAYS: i32 = 35;
const FLUSH: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppCategory {
    Productivity,
    Social,
    Browsing,
    Entertainment,
    Other,
}

impl AppCategory {
    pub const ALL: [Self; 5] = [
        Self::Productivity,
        Self::Social,
        Self::Browsing,
        Self::Entertainment,
        Self::Other,
    ];

    pub fn label(&self) -> &'static str {
        [
            "Productivity",
            "Social",
            "Browsing",
            "Entertainment",
            "Other",
        ][*self as usize]
    }

    pub fn classify(exe: &str) -> Self {
        let name = exe
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "[productivity]" => Self::Productivity,
            "[social]" => Self::Social,
            "[browsing]" => Self::Browsing,
            "[entertainment]" => Self::Entertainment,
            "code" | "devenv" | "cursor" | "zed" | "rustrover" | "rustrover64" | "claude"
            | "codex" | "wt" | "windowsterminal" | "powershell" | "pwsh" | "cmd" | "obsidian"
            | "notion" | "excel" | "winword" | "figma" | "zeron" => Self::Productivity,
            "discord" | "slack" | "teams" | "ms-teams" | "whatsapp" | "telegram" | "messenger" => {
                Self::Social
            }
            "chrome" | "msedge" | "firefox" | "brave" | "arc" | "opera" | "vivaldi" => {
                Self::Browsing
            }
            "spotify" | "vlc" | "steam" | "epicgameslauncher" | "netflix" | "obs64" => {
                Self::Entertainment
            }
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenTimeRange {
    Day,
    Week,
    Month,
}

impl ScreenTimeRange {
    pub const ALL: [Self; 3] = [Self::Day, Self::Week, Self::Month];
    pub fn label(&self) -> &'static str {
        ["Day", "Week", "Month"][*self as usize]
    }
}

#[derive(Debug, Clone)]
pub struct AppUsageRow {
    pub exe_key: String,
    pub display_name: String,
    pub exe_path: String,
    pub category: AppCategory,
    pub seconds: u64,
}
#[derive(Debug, Clone)]
pub struct CategoryUsageRow {
    pub category: AppCategory,
    pub seconds: u64,
}
#[derive(Debug, Clone, Default)]
pub struct ScreenTimeBarBucket {
    pub label: String,
    pub by_category_secs: [u64; 5],
    pub total_secs: u64,
}
#[derive(Debug, Clone, Default)]
pub struct ScreenTimeViewData {
    pub date_label: String,
    pub can_go_next: bool,
    pub can_go_prev: bool,
    pub total_secs: u64,
    pub buckets: Vec<ScreenTimeBarBucket>,
    pub top_apps: Vec<AppUsageRow>,
    pub by_category: Vec<CategoryUsageRow>,
    pub unlocks: u32,
    pub first_unlock_label: String,
    pub app_switches: u32,
    pub switches_per_hour: f32,
    pub longest_focus_secs: u64,
    pub longest_focus_app: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Day {
    apps: BTreeMap<String, [u16; 24]>,
    unlocks: u32,
    first: Option<u16>,
    switches: u32,
    longest: (String, u32),
    // Portion of the first run carried in from the preceding day.
    carried: (String, u32, u32),
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct History {
    // Store the executable path only once across all 35 days.
    paths: BTreeMap<String, String>,
    days: BTreeMap<i32, Day>,
}

fn display(key: &str, path: &str) -> String {
    match key {
        "code" => "Visual Studio Code",
        "devenv" => "Visual Studio",
        "msedge" => "Microsoft Edge",
        "winword" => "Word",
        "windowsterminal" | "wt" => "Windows Terminal",
        "chrome" => "Chrome",
        "pwsh" | "powershell" => "PowerShell",
        "explorer" => "File Explorer",
        _ => {
            return Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(key)
                .to_owned()
        }
    }
    .into()
}

fn short_date(day: i32) -> String {
    let st = calendar::date(day);
    format!("{} {}", &MONTHS[st.wMonth as usize - 1][..3], st.wDay)
}

impl History {
    fn prune(&mut self, today: i32) -> bool {
        let before = self.days.len();
        self.days.retain(|&d, _| d > today - DAYS && d <= today);
        if before == self.days.len() {
            return false;
        }
        let used: HashSet<_> = self.days.values().flat_map(|d| d.apps.keys()).collect();
        self.paths.retain(|k, _| used.contains(k));
        true
    }

    fn query(&self, today: i32, range: ScreenTimeRange, offset: i32) -> ScreenTimeViewData {
        let oldest = today - DAYS + 1;
        let (start, end, date_label) = match range {
            ScreenTimeRange::Day => {
                let d = today + offset.clamp(1 - DAYS, 0);
                let label = match today - d {
                    0 => "Today".into(),
                    1 => "Yesterday".into(),
                    _ => short_date(d),
                };
                (d, d + 1, label)
            }
            ScreenTimeRange::Week => {
                let d = (today / 7 + offset.clamp(oldest / 7 - today / 7, 0)) * 7;
                (
                    d,
                    d + 7,
                    format!("{} \u{2013} {}", short_date(d), short_date(d + 6)),
                )
            }
            ScreenTimeRange::Month => {
                let current = calendar::month(today);
                let m = current + offset.clamp(calendar::month(oldest) - current, 0);
                (
                    calendar::month_start(m),
                    calendar::month_start(m + 1),
                    format!("{} {}", MONTHS[(m % 12) as usize], m / 12),
                )
            }
        };
        let n = if range == ScreenTimeRange::Day {
            24
        } else {
            end - start
        };
        let mut view = ScreenTimeViewData {
            date_label,
            can_go_next: end <= today,
            can_go_prev: start > oldest,
            first_unlock_label: "No unlocks yet".into(),
            buckets: (0..n)
                .map(|i| ScreenTimeBarBucket {
                    label: match range {
                        ScreenTimeRange::Day => format!("{i:02}"),
                        ScreenTimeRange::Week => WEEKDAYS[i as usize].into(),
                        ScreenTimeRange::Month => (i + 1).to_string(),
                    },
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut totals = BTreeMap::<&str, u64>::new();
        let mut categories = [0u64; 5];
        let mut focus_key = "";
        for (&d, stats) in self.days.range(start.max(oldest)..end.min(today + 1)) {
            if view.unlocks == 0 {
                if let Some(minute) = stats.first {
                    let h = minute / 60;
                    view.first_unlock_label = format!(
                        "First at {}:{:02} {}",
                        (h + 11) % 12 + 1,
                        minute % 60,
                        if h < 12 { "AM" } else { "PM" }
                    );
                }
            }
            view.unlocks = view.unlocks.saturating_add(stats.unlocks);
            view.app_switches = view.app_switches.saturating_add(stats.switches);
            let (key, prior, here) = &stats.carried;
            let carry = (*prior as u64).min((d - start.max(oldest)) as u64 * 86400);
            for (key, seconds) in [
                (&stats.longest.0, stats.longest.1 as u64),
                (key, carry + *here as u64),
            ] {
                if seconds > view.longest_focus_secs {
                    view.longest_focus_secs = seconds;
                    focus_key = key;
                }
            }
            for (key, hours) in &stats.apps {
                let cat = AppCategory::classify(key) as usize;
                let total = totals.entry(key).or_default();
                for (i, &seconds) in hours.iter().enumerate() {
                    let bucket = if range == ScreenTimeRange::Day {
                        i
                    } else {
                        (d - start) as usize
                    };
                    let secs = u64::from(seconds);
                    view.buckets[bucket].by_category_secs[cat] += secs;
                    view.buckets[bucket].total_secs += secs;
                    categories[cat] += secs;
                    view.total_secs += secs;
                    *total += secs;
                }
            }
        }
        if view.total_secs > 0 {
            view.switches_per_hour = view.app_switches as f32 * 3600.0 / view.total_secs as f32;
        }
        for (key, seconds) in totals {
            let exe_path = self.paths.get(key).cloned().unwrap_or_default();
            let display_name = display(key, &exe_path);
            if key == focus_key {
                view.longest_focus_app = display_name.clone();
            }
            view.top_apps.push(AppUsageRow {
                exe_key: key.to_owned(),
                display_name,
                exe_path,
                category: AppCategory::classify(key),
                seconds,
            });
        }
        view.top_apps.sort_by_key(|r| std::cmp::Reverse(r.seconds));
        view.by_category = AppCategory::ALL
            .into_iter()
            .map(|category| CategoryUsageRow {
                category,
                seconds: categories[category as usize],
            })
            .collect();
        view.by_category
            .sort_by_key(|r| std::cmp::Reverse(r.seconds));
        view
    }
}

#[derive(Default)]
struct ScreenTimeTracker {
    history: History,
    last: String,
    day: i32,
    run_secs: u32,
    today_secs: u32,
}

impl ScreenTimeTracker {
    fn pause(&mut self) {
        self.last.clear();
        self.run_secs = 0;
        self.today_secs = 0;
    }
    fn unlock(&mut self, day: i32, minute: u16) {
        self.pause();
        let stats = self.history.days.entry(day).or_default();
        stats.unlocks = stats.unlocks.saturating_add(1);
        stats.first.get_or_insert(minute);
    }
    fn sample(&mut self, day: i32, minute: u16, path: String) {
        let Some(stem) = Path::new(&path).file_stem().and_then(|s| s.to_str()) else {
            self.pause();
            return;
        };
        let key = stem.to_ascii_lowercase();
        if day != self.day {
            if day != self.day + 1 {
                self.pause();
            }
            self.day = day;
            self.today_secs = 0;
        }
        let stats = self.history.days.entry(day).or_default();
        if key != self.last {
            if !self.last.is_empty() {
                stats.switches = stats.switches.saturating_add(1);
            }
            self.run_secs = 0;
            self.today_secs = 0;
            self.last = key.clone();
        }
        self.run_secs = self.run_secs.saturating_add(1);
        self.today_secs += 1;
        if self.today_secs > stats.longest.1 {
            stats.longest = (key.clone(), self.today_secs);
        }
        if self.run_secs > self.today_secs {
            stats.carried = (
                key.clone(),
                self.run_secs - self.today_secs,
                self.today_secs,
            );
        }
        let secs = &mut stats.apps.entry(key.clone()).or_default()[(minute / 60) as usize];
        *secs = secs.saturating_add(1);
        self.history.paths.insert(key, path);
    }
}

fn active(now: u32, last: u32) -> bool {
    now.wrapping_sub(last) < 120_000
}

enum Sample {
    App(String),
    Overlay,
    Inactive,
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn foreground() -> Sample {
    unsafe {
        let mut input = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            ..Default::default()
        };
        if !GetLastInputInfo(&mut input).as_bool() || !active(GetTickCount64() as u32, input.dwTime)
        {
            return Sample::Inactive;
        }
        let hwnd = GetForegroundWindow();
        let mut pid = 0;
        if hwnd.is_invalid() || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 {
            return Sample::Overlay;
        }
        if pid == std::process::id() {
            return Sample::Overlay;
        }
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return Sample::Overlay;
        };
        let process = Process(handle);
        let mut buf = [0u16; 2048];
        let mut len = buf.len() as u32;
        if QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_err()
            || len == 0
        {
            return Sample::Overlay;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        if path
            .rsplit('\\')
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"))
        {
            let mut name = [0u16; 64];
            let n = GetClassNameW(hwnd, &mut name);
            if matches!(
                String::from_utf16_lossy(&name[..n as usize]).as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return Sample::Overlay;
            }
        }
        Sample::App(path)
    }
}

const DISK_LIMIT: usize = 256 * 1024 - 1;

fn load(path: &Path) -> History {
    use io::Read;
    let mut bytes = Vec::new();
    if let Ok(file) = fs::File::open(path) {
        if file
            .take(DISK_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .is_ok()
            && bytes.len() <= DISK_LIMIT
        {
            return serde_json::from_slice(&bytes).unwrap_or_default();
        }
    }
    History::default()
}

// On unusually high app churn, compact the oldest days first, preserving
// category totals and hours even when individual executable details won't fit.
fn encode(mut history: History) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(&history)?;
    if bytes.len() <= DISK_LIMIT {
        return Ok(bytes);
    }
    for day in history.days.keys().copied().collect::<Vec<_>>() {
        let stats = history.days.get_mut(&day).unwrap();
        for (key, hours) in std::mem::take(&mut stats.apps) {
            let group = format!("[{}]", AppCategory::classify(&key).label());
            let sums = stats.apps.entry(group).or_default();
            for (sum, value) in sums.iter_mut().zip(hours) {
                *sum = sum.saturating_add(value);
            }
        }
        let used: HashSet<_> = history.days.values().flat_map(|d| d.apps.keys()).collect();
        history.paths.retain(|k, _| used.contains(k));
        bytes = serde_json::to_vec(&history)?;
        if bytes.len() <= DISK_LIMIT {
            return Ok(bytes);
        }
    }
    Err(io::Error::other("Screen Time history exceeds disk budget"))
}

fn save(path: &Path, history: History) -> io::Result<()> {
    use io::Write;
    let bytes = encode(history)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // A process ID can be reused after an unclean shutdown. A stale temporary
    // file must never prevent a later reset from replacing the saved history.
    let mut nonce = [0u8; 8];
    getrandom::getrandom(&mut nonce).map_err(|_| io::Error::other("temporary file nonce"))?;
    let tmp = path.with_extension(format!("{}.tmp", u64::from_le_bytes(nonce)));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

enum Command {
    Enable(bool),
    Unlock(i32, u16),
    Reset,
    Stop(mpsc::Sender<()>),
}

#[derive(Default)]
struct Shared {
    tracker: Mutex<ScreenTimeTracker>,
    version: AtomicU64,
    reset_requested: AtomicU64,
    reset_applied: AtomicU64,
    reset_results: Mutex<VecDeque<Result<(), String>>>,
}

impl Shared {
    fn complete_reset(&self, result: Result<(), String>) {
        self.reset_applied.fetch_add(1, Ordering::SeqCst);
        self.reset_results.lock().unwrap().push_back(result);
        self.version.fetch_add(1, Ordering::Release);
    }
}

pub struct ScreenTimeService {
    shared: Arc<Shared>,
    tx: mpsc::Sender<Command>,
}

impl ScreenTimeService {
    pub fn new(enabled: bool) -> Self {
        let path = std::env::var_os("LOCALAPPDATA").map(|base| {
            PathBuf::from(base)
                .join("ChalzDock")
                .join("screen_time.json")
        });
        Self::start(enabled, path)
    }

    fn start(enabled: bool, path: Option<PathBuf>) -> Self {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = mpsc::channel();
        let state = shared.clone();
        // If Windows cannot start the worker, queries still return empty buckets.
        let _ = std::thread::Builder::new()
            .name("screen-time".into())
            .spawn(move || run(state, rx, path, enabled));
        Self { shared, tx }
    }
    pub fn set_enabled(&self, enabled: bool) {
        let _ = self.tx.send(Command::Enable(enabled));
    }
    pub fn record_unlock(&self) {
        let (d, m) = calendar::now();
        let _ = self.tx.send(Command::Unlock(d, m));
    }
    pub fn reset_all(&self) {
        self.shared.reset_requested.fetch_add(1, Ordering::SeqCst);
        self.shared.version.fetch_add(1, Ordering::Release);
        if self.tx.send(Command::Reset).is_err() {
            self.shared
                .complete_reset(Err("Screen Time worker unavailable".into()));
        }
    }

    /// One completion per request, in order. Success means the atomic rename finished.
    pub fn take_reset_result(&self) -> Option<Result<(), String>> {
        self.shared.reset_results.lock().unwrap().pop_front()
    }
    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Acquire)
    }
    pub fn query(&self, range: ScreenTimeRange, offset: i32) -> ScreenTimeViewData {
        let today = calendar::now().0;
        let tracker = self.shared.tracker.lock().unwrap();
        if self.shared.reset_requested.load(Ordering::SeqCst)
            != self.shared.reset_applied.load(Ordering::SeqCst)
        {
            return History::default().query(today, range, offset);
        }
        tracker.history.query(today, range, offset)
    }
    pub fn shutdown_and_flush(&self, timeout: Duration) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Command::Stop(tx)).is_ok() {
            let _ = rx.recv_timeout(timeout);
        }
    }
}

fn run(shared: Arc<Shared>, rx: mpsc::Receiver<Command>, path: Option<PathBuf>, mut enabled: bool) {
    let mut history = path.as_deref().map(load).unwrap_or_default();
    let mut today = calendar::now().0;
    let mut dirty = history.prune(today);
    shared.tracker.lock().unwrap().history = history;
    shared.version.fetch_add(1, Ordering::Release);
    let mut flush = Instant::now() + FLUSH;
    let mut tick = Instant::now() + Duration::from_secs(1);
    loop {
        let mut exit = false;
        let mut ack = None;
        let mut changed = false;
        let mut force = false;
        let wake = if enabled { tick.min(flush) } else { flush };
        let cmd = rx.recv_timeout(wake.saturating_duration_since(Instant::now()));
        let (day, minute) = calendar::now();
        if day != today {
            let mut tracker = shared.tracker.lock().unwrap();
            dirty |= tracker.history.prune(day);
            today = day;
            shared.version.fetch_add(1, Ordering::Release);
        }
        match cmd {
            Ok(Command::Stop(done)) => {
                exit = true;
                ack = Some(done);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => exit = true,
            Ok(Command::Reset) => {
                // Serialize with periodic flushes. Keep the old tracker on
                // failure so a later ordinary flush cannot silently reset it.
                let result = path
                    .as_deref()
                    .ok_or_else(|| io::Error::other("LOCALAPPDATA is unavailable"))
                    .and_then(|path| save(path, History::default()));
                if result.is_ok() {
                    *shared.tracker.lock().unwrap() = ScreenTimeTracker::default();
                    dirty = false;
                    flush = Instant::now() + FLUSH;
                }
                shared
                    .complete_reset(result.map_err(|e| format!("Screen Time reset failed ({e})")));
                continue;
            }
            Ok(Command::Enable(value)) if value != enabled => {
                enabled = value;
                shared.tracker.lock().unwrap().pause();
                tick = Instant::now() + Duration::from_secs(1);
                force = !enabled;
            }
            Ok(Command::Unlock(d, m)) if enabled => {
                shared.tracker.lock().unwrap().unlock(d, m);
                changed = true;
            }
            _ => {}
        }
        if enabled && !exit && !force && Instant::now() >= tick {
            let sample = foreground();
            let mut tracker = shared.tracker.lock().unwrap();
            if tick.elapsed() >= Duration::from_secs(1) {
                // Never credit sleep or a long scheduling gap to the active app.
                tracker.pause();
                tick = Instant::now();
            }
            tick += Duration::from_secs(1);
            match sample {
                Sample::App(path) => {
                    tracker.sample(day, minute, path);
                    changed = true;
                }
                Sample::Inactive => tracker.pause(),
                Sample::Overlay => {}
            }
        }
        if changed {
            dirty = true;
            shared.version.fetch_add(1, Ordering::Release);
        }
        if exit || force || Instant::now() >= flush {
            if dirty {
                if let Some(path) = path.as_deref() {
                    // No lock is held during JSON encoding or filesystem calls.
                    let copy = shared.tracker.lock().unwrap().history.clone();
                    dirty = save(path, copy).is_err();
                }
            }
            flush = Instant::now() + FLUSH;
        }
        if exit {
            if let Some(done) = ack {
                let _ = done.send(());
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ScreenTimeRange::*;

    fn dec20() -> i32 {
        calendar::month_start(2026 * 12 + 11) + 19
    }

    #[test]
    fn categories_are_case_insensitive_and_stable() {
        for (exe, cat) in [
            (r"C:\Program Files\Code.EXE", AppCategory::Productivity),
            ("ms-teams", AppCategory::Social),
            ("Chrome.exe", AppCategory::Browsing),
            ("obs64", AppCategory::Entertainment),
            ("unknown.exe", AppCategory::Other),
        ] {
            assert_eq!(AppCategory::classify(exe), cat);
        }
    }

    #[test]
    fn two_minute_cutoff_includes_tick_wrap() {
        assert!(active(120_000, 1));
        assert!(!active(120_000, 0));
        assert!(active(1, u32::MAX - 100));
    }

    #[test]
    fn switches_focus_and_unlocks_ignore_pauses() {
        let d = dec20();
        let mut t = ScreenTimeTracker::default();
        t.unlock(d, 554);
        for key in ["Code", "Code", "Code", "Chrome", "Chrome"] {
            t.sample(d, 554, format!("{key}.exe"));
        }
        t.pause();
        t.sample(d, 620, "Code.exe".into());
        t.unlock(d, 650);
        let v = t.history.query(d, Day, 0);
        assert_eq!(
            (v.total_secs, v.app_switches, v.longest_focus_secs),
            (6, 1, 3)
        );
        assert_eq!(v.longest_focus_app, "Visual Studio Code");
        assert_eq!(
            (v.unlocks, v.first_unlock_label.as_str()),
            (2, "First at 9:14 AM")
        );
        assert_eq!(v.top_apps[0].seconds, 4);
        assert_eq!(v.by_category[0].seconds, 4);
        assert_eq!(v.buckets[9].by_category_secs, [3, 0, 2, 0, 0]);
    }

    #[test]
    fn local_calendar_clamps_navigation_and_aggregates_across_midnight() {
        let d = dec20();
        let mut t = ScreenTimeTracker::default();
        for (day, minute) in [(d - 20, 100), (d - 1, 1439), (d, 0), (d, 0)] {
            t.sample(day, minute, "Discord.exe".into());
        }
        let h = t.history;
        let v = h.query(d, Day, i32::MAX);
        assert_eq!(
            (v.buckets.len(), v.total_secs, v.longest_focus_secs),
            (24, 2, 2)
        );
        assert!(!v.can_go_next);
        assert_eq!(h.query(d, Day, -1).date_label, "Yesterday");
        assert!(!h.query(d, Day, i32::MIN).can_go_prev);
        let week = h.query(d, Week, 0);
        assert_eq!(week.date_label, "Dec 14 \u{2013} Dec 20");
        assert_eq!(
            (week.buckets.len(), week.total_secs, week.longest_focus_secs),
            (7, 3, 3)
        );
        assert_eq!(week.buckets[6].total_secs, 2);
        let month = h.query(d, Month, 0);
        assert_eq!(month.date_label, "December 2026");
        assert_eq!((month.buckets.len(), month.total_secs), (31, 3));
        let prior = h.query(d, Month, -1);
        assert_eq!((prior.buckets.len(), prior.total_secs), (30, 1));
        assert!(prior.can_go_next && !prior.can_go_prev);
        for (year, days) in [(2024, 29), (2025, 28)] {
            assert_eq!(
                h.query(calendar::month_start(year * 12 + 1), Month, 0)
                    .buckets
                    .len(),
                days
            );
        }
    }

    #[test]
    fn pruning_removes_stale_executable_paths() {
        let d = dec20();
        let mut t = ScreenTimeTracker::default();
        for i in 0..40 {
            t.sample(d - 39 + i, 0, format!("app{i}.exe"));
        }
        assert!(t.history.prune(d));
        assert_eq!(t.history.days.len(), 35);
        assert_eq!(t.history.paths.len(), 35);
        assert!(!t.history.paths.contains_key("app4"));
        assert!(t.history.paths.contains_key("app5"));
    }

    #[test]
    fn high_churn_preserves_category_totals_within_storage_budget() {
        let mut t = ScreenTimeTracker::default();
        let d = dec20();
        for i in 0..5000 {
            t.sample(d, 0, format!("app{i}.exe"));
        }
        t.sample(d, 61, "Code.exe".into());
        let bytes = encode(t.history).unwrap();
        assert!(bytes.len() <= DISK_LIMIT);
        let h: History = serde_json::from_slice(&bytes).unwrap();
        let v = h.query(d, Day, 0);
        assert_eq!(v.total_secs, 5001);
        assert_eq!(v.buckets[1].by_category_secs[0], 1);
    }

    fn wait_for_reset(service: &ScreenTimeService) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = service.take_reset_result() {
                return result;
            }
            assert!(Instant::now() < deadline, "reset result timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn saved_history() -> PathBuf {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let path =
            std::env::temp_dir().join(format!("chalz-time-{}.json", u128::from_le_bytes(random)));
        let mut t = ScreenTimeTracker::default();
        let d = calendar::now().0;
        t.sample(d, 100, r"C:\Code.exe".into());
        save(&path, t.history).unwrap();
        assert_eq!(load(&path).query(d, Day, 0).total_secs, 1);
        path
    }

    #[test]
    fn disabled_worker_ignores_unlocks_and_reset_replaces_disk_atomically() {
        let path = saved_history();
        let service = ScreenTimeService::start(false, Some(path.clone()));
        service.record_unlock();
        service.shutdown_and_flush(Duration::from_secs(5));
        let v = service.query(Day, 0);
        assert_eq!((v.total_secs, v.unlocks), (1, 0));
        let service = ScreenTimeService::start(false, Some(path.clone()));
        assert_eq!(service.take_reset_result(), None);
        service.reset_all();
        assert_eq!(service.query(Day, 0).total_secs, 0);
        assert_eq!(wait_for_reset(&service), Ok(()));
        let cleared: History = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(cleared.days.is_empty() && cleared.paths.is_empty());
        assert_eq!(service.take_reset_result(), None);
        service.shutdown_and_flush(Duration::from_secs(5));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn reset_reports_locked_destination_and_preserves_history_until_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let path = saved_history();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path)
            .unwrap();
        let service = ScreenTimeService::start(false, Some(path.clone()));
        service.reset_all();
        assert!(wait_for_reset(&service).is_err());
        assert_eq!(service.query(Day, 0).total_secs, 1);
        assert_eq!(load(&path).days.len(), 1);
        drop(lock);
        service.reset_all();
        assert_eq!(wait_for_reset(&service), Ok(()));
        assert_eq!(service.query(Day, 0).total_secs, 0);
        service.shutdown_and_flush(Duration::from_secs(5));
        fs::remove_file(path).unwrap();
    }
}
