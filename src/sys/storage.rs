use std::fs::{self, File, Metadata, OpenOptions, ReadDir};
use std::mem::size_of;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Components, Path, PathBuf, Prefix};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOLEAN, HANDLE, HWND};
use windows::Win32::Storage::FileSystem::{
    FileDispositionInfo, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle,
    GetLogicalDrives, GetVolumeInformationW, SetFileInformationByHandle,
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
};
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHQueryRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI,
    SHERB_NOSOUND, SHQUERYRBINFO,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheCategory {
    WindowsTemp,
    Thumbnails,
    BrowserCache,
    DevCache,
    RecycleBin,
}

impl CacheCategory {
    pub const ALL: [CacheCategory; 5] = [
        Self::WindowsTemp,
        Self::Thumbnails,
        Self::BrowserCache,
        Self::DevCache,
        Self::RecycleBin,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::WindowsTemp => "Windows Temp",
            Self::Thumbnails => "Thumbnails",
            Self::BrowserCache => "Browser Cache",
            Self::DevCache => "Dev Cache",
            Self::RecycleBin => "Recycle Bin",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::WindowsTemp => "Temporary files for this user",
            Self::Thumbnails => "File Explorer thumbnail caches",
            Self::BrowserCache => "Browser disk, code, and graphics caches",
            Self::DevCache => "npm, pip, and Cargo caches",
            Self::RecycleBin => "Deleted items in the Recycle Bin",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DriveUsage {
    pub letter: String,
    pub label: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

impl DriveUsage {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }

    pub fn used_pct(&self) -> u32 {
        let total = u128::from(self.total_bytes);
        (u128::from(self.used_bytes()) * 100 + total / 2)
            .checked_div(total)
            .unwrap_or(0) as u32
    }
}

#[derive(Debug, Clone)]
pub struct CacheCategoryInfo {
    pub category: CacheCategory,
    pub bytes: u64,
    pub item_count: u32,
    pub selected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StorageSnapshot {
    pub drives: Vec<DriveUsage>,
    pub categories: Vec<CacheCategoryInfo>,
    pub total_reclaimable: u64,
    pub scanning: bool,
    pub cleaning: bool,
    pub last_freed_bytes: Option<u64>,
    pub version: u64,
}

impl StorageSnapshot {
    pub fn selected_categories(&self) -> Vec<CacheCategory> {
        self.categories
            .iter()
            .filter(|info| info.selected)
            .map(|info| info.category)
            .collect()
    }

    pub fn apply_event(&mut self, event: StorageEvent) {
        let (drives, mut categories) = match event {
            StorageEvent::Scanned { drives, categories } => {
                self.scanning = false;
                (drives, categories)
            }
            StorageEvent::Cleaned {
                freed_bytes,
                drives,
                categories,
            } => {
                self.cleaning = false;
                self.last_freed_bytes = Some(freed_bytes);
                (drives, categories)
            }
        };

        for info in &mut categories {
            if let Some(previous) = self
                .categories
                .iter()
                .find(|old| old.category == info.category)
            {
                info.selected = previous.selected;
            }
        }
        self.total_reclaimable = categories
            .iter()
            .fold(0_u64, |total, info| total.saturating_add(info.bytes));
        self.drives = drives;
        self.categories = categories;
        self.version = self.version.wrapping_add(1);
    }
}

pub enum StorageEvent {
    Scanned {
        drives: Vec<DriveUsage>,
        categories: Vec<CacheCategoryInfo>,
    },
    Cleaned {
        freed_bytes: u64,
        drives: Vec<DriveUsage>,
        categories: Vec<CacheCategoryInfo>,
    },
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let unit = ((u64::BITS - 1 - bytes.leading_zeros()) / 10) as usize;
    let size = bytes as f64 / (1_u64 << (unit * 10)) as f64;
    let decimals = if unit < 3 { 0 } else { 2 };
    format!("{size:.decimals$} {}", UNITS[unit])
}

const CHROMIUM_PROFILES: [&str; 3] = [
    r"Google\Chrome\User Data",
    r"Microsoft\Edge\User Data",
    r"BraveSoftware\Brave-Browser\User Data",
];
const CHROMIUM_CACHES: [&str; 6] = [
    "Cache", // Includes Cache\Cache_Data.
    "Code Cache",
    "GPUCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GrShaderCache",
];
const FIREFOX_PROFILES: &str = r"Mozilla\Firefox\Profiles";
const EXPLORER_CACHE: &str = r"Microsoft\Windows\Explorer";

pub fn is_safe_cache_path(path: &Path) -> bool {
    let Some((_, components)) = drive_path_components(path) else {
        return false;
    };
    let Some(names) = components
        .map(|component| match component {
            Component::Normal(name) => name.to_str().map(str::to_ascii_lowercase),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };

    !names.is_empty()
        && !(names[0] == "users" && names.len() <= 2)
        && names.iter().enumerate().all(|(index, name)| {
            let parent = index.checked_sub(1).map(|i| names[i].as_str());
            let child = names.get(index + 1).map(String::as_str);
            let grandchild = names.get(index + 2).map(String::as_str);
            match name.as_str() {
                "windows" => parent == Some("microsoft") && child == Some("explorer"),
                "user data" => grandchild.is_some_and(|cache| {
                    CHROMIUM_CACHES
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(cache))
                }),
                "profiles" => parent == Some("firefox") && grandchild == Some("cache2"),
                _ => safe_cache_name(name),
            }
        })
}

fn drive_path_components(path: &Path) -> Option<(u8, Components<'_>)> {
    let mut components = path.components();
    match (components.next(), components.next()) {
        (Some(Component::Prefix(prefix)), Some(Component::RootDir)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some((letter.to_ascii_uppercase(), components))
            }
            _ => None,
        },
        _ => None,
    }
}

fn safe_cache_name(lowercase: &str) -> bool {
    if lowercase.ends_with([' ', '.'])
        || lowercase.chars().any(|ch| {
            ch.is_control() || matches!(ch, ':' | '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return false;
    }

    let stem = lowercase.split('.').next().unwrap_or_default().trim_end();
    // DOS aliases and device names can resolve to a different object than their spelling.
    if stem.rsplit_once('~').is_some_and(|(_, suffix)| {
        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
    }) || matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|number| {
                matches!(
                    number,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        return false;
    }

    if matches!(
        lowercase,
        "windows"
            | "windows.old"
            | "system32"
            | "syswow64"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "winsxs"
            | "chalzdock"
            | "user data"
            | "profiles"
    ) {
        return false;
    }

    const PROTECTED_BROWSER_NAMES: &[&str] = &[
        "cookie",
        "cookies",
        "history",
        "archived history",
        "bookmarks",
        "login data",
        "logins",
        "passwords",
        "key3",
        "key4",
        "places",
        "favicons",
        "session",
        "sessions",
        "sessionstore",
        "sessioncheckpoints",
        "current session",
        "last session",
        "current tabs",
        "last tabs",
        "extensions",
        "extension state",
        "extension settings",
        "local extension settings",
        "sync extension settings",
        "local state",
        "preferences",
        "secure preferences",
    ];
    !PROTECTED_BROWSER_NAMES.iter().any(|name| {
        lowercase == *name
            || lowercase
                .strip_prefix(name)
                .is_some_and(|suffix| suffix.starts_with(['.', '-', '_']))
    })
}

enum StorageRequest {
    Scan,
    Clean(Vec<CacheCategory>),
}

pub struct StorageService {
    requests: Sender<StorageRequest>,
    events: Receiver<StorageEvent>,
}

impl StorageService {
    pub fn start() -> Self {
        let (requests, pending) = mpsc::channel();
        let (completed, events) = mpsc::channel();
        thread::spawn(move || {
            for request in pending {
                let event = match request {
                    StorageRequest::Scan => StorageEvent::Scanned {
                        drives: scan_drives(),
                        categories: scan_categories(),
                    },
                    StorageRequest::Clean(selected) => {
                        let freed_bytes = CacheCategory::ALL
                            .into_iter()
                            .filter(|category| selected.contains(category))
                            .map(clean_category)
                            .fold(0_u64, u64::saturating_add);
                        StorageEvent::Cleaned {
                            freed_bytes,
                            drives: scan_drives(),
                            categories: scan_categories(),
                        }
                    }
                };
                if completed.send(event).is_err() {
                    break;
                }
            }
        });
        Self { requests, events }
    }

    pub fn request_scan(&self) {
        let _ = self.requests.send(StorageRequest::Scan);
    }

    pub fn request_clean(&self, categories: Vec<CacheCategory>) {
        let _ = self.requests.send(StorageRequest::Clean(categories));
    }

    pub fn poll(&self) -> Option<StorageEvent> {
        self.events.try_recv().ok()
    }
}

pub fn scan_drives() -> Vec<DriveUsage> {
    const DRIVE_FIXED: u32 = 3;
    let drive_mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for index in 0..26 {
        if drive_mask & (1 << index) == 0 {
            continue;
        }
        let letter = b'A' + index;
        let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
        let root = PCWSTR::from_raw(root.as_ptr());
        let mut total_bytes = 0;
        let mut free_bytes = 0;
        let mut label = [0_u16; 261];
        unsafe {
            if GetDriveTypeW(root) != DRIVE_FIXED
                || GetDiskFreeSpaceExW(root, Some(&mut free_bytes), Some(&mut total_bytes), None)
                    .is_err()
            {
                continue;
            }
            let name = GetVolumeInformationW(root, Some(&mut label), None, None, None, None)
                .ok()
                .map(|()| {
                    String::from_utf16_lossy(
                        &label[..label.iter().position(|&ch| ch == 0).unwrap_or(label.len())],
                    )
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "Local Disk".to_owned());
            drives.push(DriveUsage {
                letter: format!("{}:", char::from(letter)),
                label: name,
                total_bytes,
                free_bytes,
            });
        }
    }
    drives
}

#[derive(Debug, Default, PartialEq, Eq)]
struct CacheSize {
    bytes: u64,
    item_count: u32,
}

impl CacheSize {
    fn add(&mut self, bytes: u64, item_count: u32) {
        self.bytes = self.bytes.saturating_add(bytes);
        self.item_count = self.item_count.saturating_add(item_count);
    }
}

fn scan_categories() -> Vec<CacheCategoryInfo> {
    CacheCategory::ALL
        .into_iter()
        .map(|category| {
            let size = match category {
                CacheCategory::RecycleBin => query_recycle_bin().unwrap_or_default(),
                _ => visit_category(category, false),
            };
            CacheCategoryInfo {
                category,
                bytes: size.bytes,
                item_count: size.item_count,
                selected: true,
            }
        })
        .collect()
}

fn clean_category(category: CacheCategory) -> u64 {
    match category {
        CacheCategory::RecycleBin => clean_recycle_bin(),
        _ => visit_category(category, true).bytes,
    }
}

fn visit_category(category: CacheCategory, clean: bool) -> CacheSize {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let user = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let mut roots = Vec::new();
    match category {
        CacheCategory::WindowsTemp => {
            if let Some(root) = trusted_windows_temp_root(
                &std::env::temp_dir(),
                local.as_deref(),
                user.as_deref(),
            ) {
                roots.push(root);
            }
        }
        CacheCategory::Thumbnails => {
            roots.extend(local.map(|base| base.join(EXPLORER_CACHE)));
        }
        CacheCategory::BrowserCache => {
            if let Some(base) = local {
                roots = browser_cache_roots(&base);
            }
        }
        CacheCategory::DevCache => {
            if let Some(base) = local {
                roots.extend([r"npm-cache", r"pip\cache"].map(|path| base.join(path)));
            }
            if let Some(base) = user {
                roots.extend(
                    [r".npm\_cacache", r".cargo\registry\cache"].map(|path| base.join(path)),
                );
            }
        }
        CacheCategory::RecycleBin => {}
    }

    let mut total = CacheSize::default();
    for root in roots {
        let size = visit_cache_root(&root, clean, category == CacheCategory::Thumbnails);
        total.add(size.bytes, size.item_count);
    }
    total
}

fn trusted_windows_temp_root(
    temp_candidate: &Path,
    local: Option<&Path>,
    user: Option<&Path>,
) -> Option<PathBuf> {
    let is_named_temp = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("temp") || name.eq_ignore_ascii_case("tmp"))
    };
    let strictly_within_profile = |candidate: &Path| {
        [local, user].into_iter().flatten().any(|profile| {
            contains_path(profile, candidate)
                && !contains_path(candidate, profile)
                && is_safe_cache_path(candidate)
        })
    };

    if is_named_temp(temp_candidate) && strictly_within_profile(temp_candidate) {
        return Some(temp_candidate.to_path_buf());
    }
    let fallback = local?.join("Temp");
    (is_named_temp(&fallback) && strictly_within_profile(&fallback)).then_some(fallback)
}

fn contains_path(parent: &Path, child: &Path) -> bool {
    let (Some((parent_drive, mut parent)), Some((child_drive, mut child))) =
        (drive_path_components(parent), drive_path_components(child))
    else {
        return false;
    };
    parent_drive == child_drive
        && parent.all(|component| {
            child.next().is_some_and(|other| {
                component.as_os_str().to_string_lossy().to_lowercase()
                    == other.as_os_str().to_string_lossy().to_lowercase()
            })
        })
}

fn browser_cache_roots(local: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for (profiles, caches) in CHROMIUM_PROFILES
        .iter()
        .map(|profiles| (*profiles, CHROMIUM_CACHES.as_slice()))
        .chain([(FIREFOX_PROFILES, &["cache2"][..])])
    {
        let profiles = local.join(profiles);
        let Some(_pins) = pin_directory_chain(&profiles) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(profiles) else {
            continue;
        };
        for profile in entries.flatten() {
            let path = profile.path();
            if profile.file_type().is_ok_and(|kind| kind.is_dir()) {
                roots.extend(caches.iter().map(|cache| path.join(cache)));
            }
        }
    }
    roots
}

fn visit_cache_root(root: &Path, clean: bool, thumbnails_only: bool) -> CacheSize {
    let mut size = CacheSize::default();
    if !is_safe_cache_path(root) {
        return size;
    }
    let Some(_ancestors) = root.parent().and_then(pin_directory_chain) else {
        return size;
    };
    let Some(directory) = CacheDirectory::open(root.to_owned()) else {
        return size;
    };

    let mut stack = vec![directory];
    while let Some(directory) = stack.last_mut() {
        let Some(entry) = directory.entries.next() else {
            let CacheDirectory { path, pin, entries } = stack.pop().unwrap();
            drop((pin, entries));
            if clean && path != root {
                let _ = delete_cache_entry(&path, true);
            }
            continue;
        };
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str().map(str::to_ascii_lowercase) else {
            continue;
        };
        if !safe_cache_name(&name) || thumbnails_only && !is_thumbnail_db(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_point(&metadata) {
            continue;
        }
        if metadata.is_file() {
            let bytes = if clean {
                delete_cache_entry(&path, false)
            } else {
                Some(metadata.len())
            };
            if let Some(bytes) = bytes {
                size.add(bytes, 1);
            }
        } else if metadata.is_dir() && !thumbnails_only {
            if let Some(subdirectory) = CacheDirectory::open(path) {
                stack.push(subdirectory);
            }
        }
    }
    size
}

fn is_thumbnail_db(name: &str) -> bool {
    name.ends_with(".db") && name.starts_with("thumbcache_")
}

struct CacheDirectory {
    path: PathBuf,
    pin: File,
    entries: ReadDir,
}

impl CacheDirectory {
    fn open(path: PathBuf) -> Option<Self> {
        let pin = pin_directory(&path)?;
        let entries = fs::read_dir(&path).ok()?;
        Some(Self { path, pin, entries })
    }
}

fn pin_directory_chain(path: &Path) -> Option<Vec<File>> {
    let (_, mut components) = drive_path_components(path)?;
    if !components.all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    let mut ancestors: Vec<_> = path.ancestors().collect();
    ancestors.reverse();
    let mut pins = Vec::with_capacity(ancestors.len());
    for ancestor in ancestors {
        pins.push(pin_directory(ancestor)?);
    }
    Some(pins)
}

fn pin_directory(path: &Path) -> Option<File> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_dir() || is_reparse_point(&metadata) {
        return None;
    }
    // Keep each ancestor open without write or delete sharing to prevent reparse or rename races.
    let pin = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .ok()?;
    let metadata = pin.metadata().ok()?;
    (metadata.is_dir() && !is_reparse_point(&metadata)).then_some(pin)
}

fn is_reparse_point(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

fn delete_cache_entry(path: &Path, directory: bool) -> Option<u64> {
    // Use the same handle to inspect, size, and delete the entry. Sharing violations are skips.
    let file = OpenOptions::new()
        .access_mode((DELETE | FILE_READ_ATTRIBUTES).0)
        .share_mode(0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .ok()?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.ok()?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return None;
    }
    let disposition = FILE_DISPOSITION_INFO {
        DeleteFile: BOOLEAN(1),
    };
    unsafe {
        SetFileInformationByHandle(
            handle,
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .ok()?;
    drop(file);
    Some((u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow))
}

fn query_recycle_bin() -> Option<CacheSize> {
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.ok()?;
    Some(CacheSize {
        bytes: u64::try_from(info.i64Size).ok()?,
        item_count: u32::try_from(info.i64NumItems.max(0)).unwrap_or(u32::MAX),
    })
}

fn clean_recycle_bin() -> u64 {
    let Some(before) = query_recycle_bin().filter(|size| size.item_count != 0) else {
        return 0;
    };
    unsafe {
        let _ = SHEmptyRecycleBinW(
            HWND::default(),
            PCWSTR::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        );
    }
    // The Shell may delete only some items before it returns an error.
    query_recycle_bin()
        .map(|after| before.bytes.saturating_sub(after.bytes))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let raw_temp = std::env::temp_dir();
            // Expand Windows 8.3 short paths (e.g. RUNNER~1 on GitHub Actions) to long paths
            // while stripping the verbatim `\\?\` prefix so `cmd.exe /C mklink` accepts `current_dir`.
            let base = fs::canonicalize(&raw_temp)
                .map(|p| {
                    p.to_str()
                        .and_then(|s| s.strip_prefix(r"\\?\"))
                        .map(PathBuf::from)
                        .unwrap_or(p)
                })
                .unwrap_or(raw_temp);
            loop {
                let path = base.join(format!(
                    "chalzdock-storage-test-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("could not create {path:?}: {error}"),
                }
            }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn format_bytes_uses_binary_units_and_size_appropriate_precision() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1 KB"),
            (412 << 10, "412 KB"),
            (128 << 20, "128 MB"),
            (1_524_713_390, "1.42 GB"),
            (1 << 40, "1.00 TB"),
            (u64::MAX, "16.00 EB"),
        ] {
            assert_eq!(format_bytes(bytes), expected);
        }
    }

    #[test]
    fn safe_cache_path_rejects_roots_system_directories_and_user_data() {
        for path in [
            r"C:\",
            r"D:",
            r"\cache",
            r"..\cache",
            r"\\server\share\cache",
            r"\\?\D:\",
            r"\\.\C:\cache",
            r"C:\Windows",
            r"c:/wInDoWs/Temp",
            r"C:\Temp\System32\file",
            r"C:\Temp\SysWOW64\file",
            r"C:\Program Files\Cache",
            r"C:\Program Files (x86)\Cache",
            r"C:\PROGRA~1\Cache",
            r"C:\Temp\WinSxS",
            r"C:\Windows.old\Temp",
            r"C:\Users\Person\AppData\Local\ChalzDock\config.json",
            r"C:\Temp\CHALZDOCK.\config.json",
            r"C:\Temp\..\Windows\file",
            r"C:\Temp\Default\Network\Cookies",
            r"C:\Temp\cookies.sqlite-wal",
            r"C:\Temp\History-journal",
            r"C:\Temp\Bookmarks.bak",
            r"C:\Temp\Login Data",
            r"C:\Temp\Sessions\file",
            r"C:\Temp\sessionstore-backups\file",
            r"C:\Temp\Extensions\file",
            r"C:\Temp\file:Cookies",
            r"C:\Users\Person",
            r"C:\Local\Google\Chrome\User Data\Default",
            r"C:\Local\Google\Chrome\User Data\Default\Service Worker\CacheStorage",
            r"C:\Local\Mozilla\Firefox\Profiles\a.default",
        ] {
            assert!(!is_safe_cache_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn safe_cache_path_accepts_allowlisted_cache_layouts() {
        for path in [
            r"C:\Temp\scratch.tmp",
            r"D:\Users\Person\.cargo\registry\cache",
            r"D:\Users\Person\.npm\_cacache\cache.tmp",
            r"C:\Local\Microsoft\Windows\Explorer\thumbcache_96.db",
            r"C:\Local\Google\Chrome\User Data\Default\Cache\Cache_Data",
            r"C:\Local\Microsoft\Edge\User Data\Profile 1\Code Cache",
            r"C:\Local\BraveSoftware\Brave-Browser\User Data\Default\GPUCache",
            r"C:\Local\Mozilla\Firefox\Profiles\a.default\cache2",
        ] {
            assert!(is_safe_cache_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn profile_ancestor_check_compares_drive_and_full_components() {
        let profile = Path::new(r"C:\Users\Person\AppData\Local");
        assert!(contains_path(Path::new(r"c:\users\PERSON"), profile));
        assert!(!contains_path(Path::new(r"D:\Users\Person"), profile));
        assert!(!contains_path(Path::new(r"C:\Users\Per"), profile));
        assert!(!contains_path(&profile.join("Temp"), profile));
    }

    #[test]
    fn temp_cleanup_removes_only_deletable_entries_and_keeps_the_cache_root() {
        let fixture = TestDirectory::new();
        let nested = fixture.0.join("nested");
        let locked = fixture.0.join("locked.tmp");
        let protected = fixture.0.join("Cookies");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("throwaway.tmp"), b"12345").unwrap();
        fs::write(&locked, b"123").unwrap();
        fs::write(&protected, b"1234567").unwrap();

        assert_eq!(
            visit_cache_root(&fixture.0, false, false),
            CacheSize {
                bytes: 8,
                item_count: 2
            }
        );
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        let cleaned = visit_cache_root(&fixture.0, true, false);
        drop(lock);

        assert_eq!(
            cleaned,
            CacheSize {
                bytes: 5,
                item_count: 1
            }
        );
        assert!(fixture.0.is_dir());
        assert!(!nested.exists());
        assert_eq!(fs::read(&locked).unwrap(), b"123");
        assert_eq!(fs::read(&protected).unwrap(), b"1234567");
        assert_eq!(
            visit_cache_root(&fixture.0, false, false),
            CacheSize {
                bytes: 3,
                item_count: 1
            }
        );
    }

    #[test]
    fn cache_walk_skips_junctions_at_the_root_at_an_ancestor_and_inside_the_cache() {
        let fixture = TestDirectory::new();
        let outside = fixture.0.join("outside");
        let cache = fixture.0.join("cache");
        fs::create_dir_all(outside.join("inner")).unwrap();
        fs::create_dir(&cache).unwrap();
        fs::write(outside.join("inner").join("keep.dat"), b"keep").unwrap();
        fs::write(cache.join("delete.dat"), b"delete").unwrap();
        let result = Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J", r"cache\junction", "outside"])
            .current_dir(&fixture.0)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let junction = cache.join("junction");

        assert_eq!(
            visit_cache_root(&junction, true, false),
            CacheSize::default()
        );
        assert_eq!(
            visit_cache_root(&junction.join("inner"), true, false),
            CacheSize::default()
        );
        assert_eq!(
            visit_cache_root(&cache, false, false),
            CacheSize {
                bytes: 6,
                item_count: 1
            }
        );
        assert_eq!(
            visit_cache_root(&cache, true, false),
            CacheSize {
                bytes: 6,
                item_count: 1
            }
        );
        assert!(is_reparse_point(&fs::symlink_metadata(&junction).unwrap()));
        assert_eq!(
            fs::read(outside.join("inner").join("keep.dat")).unwrap(),
            b"keep"
        );
    }

    #[test]
    fn thumbnail_cleanup_matches_only_top_level_cache_databases() {
        let fixture = TestDirectory::new();
        let nested = fixture.0.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(fixture.0.join("THUMBCACHE_96.DB"), b"abc").unwrap();
        fs::write(fixture.0.join("iconcache_16.db"), b"abcd").unwrap();
        fs::write(fixture.0.join("thumbcache_96.db.bak"), b"keep").unwrap();
        fs::write(nested.join("thumbcache_96.db"), b"keep").unwrap();

        assert_eq!(
            visit_cache_root(&fixture.0, true, true),
            CacheSize {
                bytes: 3,
                item_count: 1
            }
        );
        assert!(fixture.0.join("iconcache_16.db").is_file());
        assert!(fixture.0.join("thumbcache_96.db.bak").is_file());
        assert!(nested.join("thumbcache_96.db").is_file());
    }

    #[test]
    fn trusted_temp_root_rejects_redirected_user_or_system_paths() {
        let local = Path::new(r"C:\Users\Person\AppData\Local");
        let user = Path::new(r"C:\Users\Person");
        assert_eq!(
            trusted_windows_temp_root(&local.join("Temp"), Some(local), Some(user)),
            Some(local.join("Temp"))
        );
        assert_eq!(
            trusted_windows_temp_root(Path::new(r"D:\Projects"), Some(local), Some(user)),
            Some(local.join("Temp"))
        );
        assert_eq!(
            trusted_windows_temp_root(Path::new(r"C:\Windows"), None, None),
            None
        );
        assert_eq!(
            trusted_windows_temp_root(user, None, Some(user)),
            None
        );
    }

    #[test]
    fn browser_cleanup_covers_allowlisted_profiles_and_leaves_profile_files() {
        let fixture = TestDirectory::new();
        let chrome = fixture.0.join(CHROMIUM_PROFILES[0]).join("Default");
        let edge = fixture.0.join(CHROMIUM_PROFILES[1]).join("Profile 1");
        let brave = fixture.0.join(CHROMIUM_PROFILES[2]).join("Default");
        let firefox = fixture.0.join(FIREFOX_PROFILES).join("a.default-release");
        for (profile, cache) in [
            (&chrome, r"Cache\Cache_Data"),
            (&edge, "Code Cache"),
            (&brave, "GPUCache"),
            (&firefox, "cache2"),
        ] {
            let cache_path = profile.join(cache);
            fs::create_dir_all(&cache_path).unwrap();
            fs::write(cache_path.join("data"), b"cache").unwrap();
            fs::write(profile.join("Bookmarks"), b"keep").unwrap();
            fs::create_dir(profile.join("OtherCache")).unwrap();
            fs::write(profile.join(r"OtherCache\data"), b"keep").unwrap();
        }

        let roots = browser_cache_roots(&fixture.0);
        let freed: u64 = roots
            .iter()
            .map(|root| visit_cache_root(root, true, false).bytes)
            .sum();

        assert_eq!(freed, 20);
        for profile in [chrome, edge, brave, firefox] {
            assert!(profile.join("Bookmarks").is_file());
            assert!(profile.join(r"OtherCache\data").is_file());
        }
    }

    #[test]
    fn drive_usage_handles_rounding_and_out_of_range_counters() {
        let mut drive = DriveUsage {
            letter: "C:".to_owned(),
            label: "Local Disk".to_owned(),
            total_bytes: 101,
            free_bytes: 25,
        };
        assert_eq!(drive.used_bytes(), 76);
        assert_eq!(drive.used_pct(), 75);
        drive.free_bytes = 102;
        assert_eq!(drive.used_bytes(), 0);
        assert_eq!(drive.used_pct(), 0);
        drive.total_bytes = 0;
        assert_eq!(drive.used_pct(), 0);
        drive.total_bytes = u64::MAX;
        drive.free_bytes = 0;
        assert_eq!(drive.used_pct(), 100);
    }

    #[test]
    fn snapshot_applies_scan_and_clean_results_while_preserving_selection() {
        fn category(category: CacheCategory, bytes: u64) -> CacheCategoryInfo {
            CacheCategoryInfo {
                category,
                bytes,
                item_count: 1,
                selected: true,
            }
        }

        let mut snapshot = StorageSnapshot {
            scanning: true,
            ..Default::default()
        };
        snapshot.apply_event(StorageEvent::Scanned {
            drives: Vec::new(),
            categories: vec![
                category(CacheCategory::WindowsTemp, 5),
                category(CacheCategory::BrowserCache, 12),
            ],
        });
        assert!(!snapshot.scanning);
        assert_eq!(snapshot.total_reclaimable, 17);
        assert_eq!(snapshot.version, 1);
        assert_eq!(snapshot.last_freed_bytes, None);
        snapshot.categories[1].selected = false;
        assert_eq!(
            snapshot.selected_categories(),
            vec![CacheCategory::WindowsTemp]
        );

        snapshot.cleaning = true;
        snapshot.apply_event(StorageEvent::Cleaned {
            freed_bytes: 4,
            drives: vec![DriveUsage {
                letter: "D:".to_owned(),
                label: "Data".to_owned(),
                total_bytes: 100,
                free_bytes: 50,
            }],
            categories: vec![
                category(CacheCategory::BrowserCache, 12),
                category(CacheCategory::WindowsTemp, 1),
            ],
        });
        assert!(!snapshot.cleaning);
        assert_eq!(snapshot.total_reclaimable, 13);
        assert_eq!(snapshot.last_freed_bytes, Some(4));
        assert_eq!(snapshot.version, 2);
        assert_eq!(snapshot.drives[0].free_bytes, 50);
        assert_eq!(
            snapshot.selected_categories(),
            vec![CacheCategory::WindowsTemp]
        );
    }
}
