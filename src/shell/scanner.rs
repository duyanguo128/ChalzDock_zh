use super::icons::{extract_icon, RawIcon};
use super::windows::{extract_package_family, DockAppItem};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellLinkW,
    SHGetKnownFolderItem, ShellLink, KF_FLAG_DEFAULT, SIGDN, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};

pub const MAX_SCAN_RESULTS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanCategory {
    Ai,
    Education,
    Dev,
    Creative,
    Comms,
    Gaming,
}

impl ScanCategory {
    pub const ALL: [ScanCategory; 6] = [
        Self::Ai,
        Self::Education,
        Self::Dev,
        Self::Creative,
        Self::Comms,
        Self::Gaming,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ai => "AI",
            Self::Education => "Education",
            Self::Dev => "Dev",
            Self::Creative => "Creative",
            Self::Comms => "Comms",
            Self::Gaming => "Gaming",
        }
    }

    // Earlier entries take priority. Each alias matches whole leading tokens.
    fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::Ai => &[
                "chatgpt",
                "claude",
                "cursor",
                "antigravity",
                "zeron",
                "ollama",
                "lm studio",
                "perplexity",
                "windsurf",
                "microsoft copilot",
                "copilot",
                "jan",
            ],
            Self::Education => &[
                "notion",
                "obsidian",
                "anki",
                "onenote",
                "microsoft onenote",
                "word",
                "microsoft word",
                "excel",
                "microsoft excel",
                "powerpoint",
                "microsoft powerpoint",
                "zotero",
                "microsoft whiteboard",
                "whiteboard",
                "wolfram",
                "geogebra",
                "mendeley",
                "duolingo",
                "goodnotes",
                "adobe acrobat",
                "acrobat reader",
                "foxit pdf reader",
                "sumatrapdf",
            ],
            Self::Dev => &[
                "visual studio code",
                "vs code",
                "visual studio",
                "intellij",
                "pycharm",
                "webstorm",
                "rider",
                "jetbrains rider",
                "android studio",
                "windows terminal",
                "terminal",
                "github desktop",
                "docker desktop",
                "docker",
                "postman",
                "insomnia",
                "figma dev",
                "sublime text",
                "zed",
            ],
            Self::Creative => &[
                "figma",
                "adobe photoshop",
                "photoshop",
                "adobe illustrator",
                "illustrator",
                "adobe premiere",
                "premiere",
                "adobe after effects",
                "after effects",
                "blender",
                "capcut",
                "davinci resolve",
                "obs studio",
                "obs",
                "canva",
                "audacity",
                "gimp",
                "krita",
                "spotify",
            ],
            Self::Comms => &[
                "discord",
                "slack",
                "microsoft teams",
                "teams",
                "telegram",
                "whatsapp",
                "zoom workplace",
                "zoom",
                "microsoft outlook",
                "outlook",
                "thunderbird",
                "messenger",
                "windows mail",
                "mail",
            ],
            Self::Gaming => &[
                "steam",
                "epic games launcher",
                "epic games",
                "riot client",
                "riot games",
                "riot",
                "valorant",
                "battle net",
                "xbox",
                "minecraft",
                "prism launcher",
                "ea app",
                "ubisoft connect",
                "nvidia app",
                "geforce experience",
            ],
        }
    }
}

#[derive(Clone)]
pub struct ScannedApp {
    pub id: String,
    pub name: String,
    pub category: ScanCategory,
    pub target: String,
    pub exe_path: String,
    pub icon: Option<RawIcon>,
    pub already_pinned: bool,
}

impl ScannedApp {
    pub fn matches_pinned_keys(&self, pinned_keys: &HashSet<String>) -> bool {
        scanned_keys(self).any(|key| pinned_keys.contains(&key))
    }
}

// RawIcon has no Debug implementation. Report its dimensions without dumping pixels.
impl std::fmt::Debug for ScannedApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScannedApp")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("category", &self.category)
            .field("target", &self.target)
            .field("exe_path", &self.exe_path)
            .field(
                "icon",
                &self.icon.as_ref().map(|icon| (icon.width, icon.height)),
            )
            .field("already_pinned", &self.already_pinned)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct ScanBatch {
    pub version: u64,
    pub quick_pin: bool,
    pub apps: Vec<ScannedApp>,
}

struct ScanRequest {
    version: u64,
    quick_pin: bool,
    categories: Vec<ScanCategory>,
    pinned_keys: HashSet<String>,
}

pub struct AppScannerService {
    requests: Sender<ScanRequest>,
    results: Receiver<ScanBatch>,
    version: Cell<u64>,
    scanning: Cell<bool>,
}

impl AppScannerService {
    pub fn start() -> Self {
        let (requests, request_rx) = mpsc::channel();
        let (result_tx, results) = mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("app-scanner".into())
            .spawn(move || scan_worker(request_rx, result_tx))
        {
            eprintln!("Could not start app scanner: {error}");
        }
        Self {
            requests,
            results,
            version: Cell::new(0),
            scanning: Cell::new(false),
        }
    }

    pub fn request_scan(
        &self,
        categories: Vec<ScanCategory>,
        quick_pin: bool,
        pinned_keys: Vec<String>,
    ) {
        let version = self.version.get().wrapping_add(1);
        self.version.set(version);
        self.scanning.set(
            self.requests
                .send(ScanRequest {
                    version,
                    quick_pin,
                    categories,
                    pinned_keys: pinned_keys.into_iter().collect(),
                })
                .is_ok(),
        );
    }

    pub fn poll_result(&self) -> Option<ScanBatch> {
        loop {
            match self.results.try_recv() {
                Ok(batch) if batch.version == self.version.get() => {
                    self.scanning.set(false);
                    return Some(batch);
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.scanning.set(false);
                    return None;
                }
            }
        }
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.get()
    }
}

fn scan_worker(requests: Receiver<ScanRequest>, results: Sender<ScanBatch>) {
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() } {
        eprintln!("Could not initialize app scanner COM apartment: {error}");
        return;
    }
    while let Ok(mut request) = requests.recv() {
        // Coalesce queued work. The receiver also drops stale in-flight results by version.
        while let Ok(newer) = requests.try_recv() {
            request = newer;
        }
        let apps = scan_apps(&request.categories, &request.pinned_keys, request.quick_pin);
        if results
            .send(ScanBatch {
                version: request.version,
                quick_pin: request.quick_pin,
                apps,
            })
            .is_err()
        {
            break;
        }
    }
    unsafe { CoUninitialize() };
}

fn normalize_name(value: &str) -> String {
    value
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn normalize_key(value: &str) -> String {
    value.trim().replace('/', "\\").to_lowercase()
}

fn exe_stem(path: &str) -> &str {
    let file = path.rsplit(['\\', '/']).next().unwrap_or_default();
    Path::new(file)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
}

fn command_identity(exe: &str, args: &str) -> String {
    // Preserve argument case and quoting without persisting raw command lines in pin IDs.
    let mut identity = Sha256::new();
    identity.update(normalize_key(exe));
    identity.update([0]);
    identity.update(args.trim_start_matches([' ', '\t']));
    format!("scan:command:{:x}", identity.finalize())
}

fn target_identity(name: &str, target: &str) -> String {
    if target.is_empty() {
        format!("scan:name:{}", normalize_name(name))
    } else {
        format!("scan:target:{}", normalize_key(target))
    }
}

fn scanned_keys(app: &ScannedApp) -> impl Iterator<Item = String> {
    [app.id.clone(), target_identity(&app.name, &app.target)].into_iter()
}

pub fn pinned_identity_keys(pinned: &[DockAppItem]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut legacy_shortcuts = Vec::new();
    for app in pinned {
        keys.push(target_identity(&app.name, &app.launch_target));
        if let Some(identity) = app.id.strip_prefix("pin:scan:command:") {
            keys.push(format!("scan:command:{identity}"));
        } else if Path::new(&app.launch_target)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            legacy_shortcuts.push(PathBuf::from(&app.launch_target));
        } else if app.launch_target.to_ascii_lowercase().ends_with(".exe") {
            keys.push(command_identity(&app.launch_target, ""));
        }
    }
    if !legacy_shortcuts.is_empty() {
        // Resolve a batch on a dedicated STA so callers can use the exact same keys
        // for scan requests, preview refreshes, and merges, from any COM apartment.
        let resolved = std::thread::Builder::new()
            .name("legacy-pin-resolver".into())
            .spawn(move || resolve_legacy_pin_commands(legacy_shortcuts));
        match resolved {
            Ok(worker) => match worker.join() {
                Ok(commands) => keys.extend(commands),
                Err(_) => eprintln!("Legacy pin resolver panicked"),
            },
            Err(error) => eprintln!("Could not start legacy pin resolver: {error}"),
        }
    }
    keys
}

fn resolve_legacy_pin_commands(shortcuts: Vec<PathBuf>) -> Vec<String> {
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() } {
        eprintln!("Could not initialize legacy pin resolver COM apartment: {error}");
        return Vec::new();
    }
    let keys = shortcuts
        .iter()
        .filter_map(|path| {
            let (exe, args) = read_shortcut_target(path).ok()??;
            Some(command_identity(&exe, &args))
        })
        .collect();
    unsafe { CoUninitialize() };
    keys
}

fn is_helper(name: &str) -> bool {
    const EXCLUDED: &[&str] = &[
        "uninstall",
        "uninst",
        "readme",
        "help",
        "manual",
        "license",
        "release notes",
        "updater",
        "update",
        "crash",
        "reporter",
        "command prompt",
        "developer command",
        "developer powershell",
        "x64 native",
        "x86 native",
        "arm64",
        "debug",
        "diagnostics",
        "setup",
        "installer",
        "chalzdock",
        "opentaskbar",
    ];
    let padded = format!(" {name} ");
    EXCLUDED
        .iter()
        .any(|word| padded.contains(&format!(" {word} ")))
        || name.split_whitespace().any(|word| {
            [
                "uninst",
                "readme",
                "updater",
                "crashreport",
                "chalzdock",
                "opentaskbar",
            ]
            .iter()
            .any(|prefix| word.starts_with(prefix))
        })
}

fn match_score(name: &str, category: ScanCategory) -> Option<(usize, usize)> {
    category
        .keywords()
        .iter()
        .enumerate()
        .filter_map(|(index, keyword)| {
            let suffix = name.strip_prefix(keyword)?;
            // Specific brands win over a shorter overlapping prefix such as Visual Studio.
            let exact = suffix.is_empty();
            (exact || suffix.starts_with(' ')).then_some((
                keyword.split_whitespace().count(),
                (100 - index) * 2 + usize::from(exact),
            ))
        })
        .max()
}

struct Candidate {
    app: ScannedApp,
    score: usize,
}

fn candidate(
    name: String,
    target: String,
    exe_path: String,
    categories: &[ScanCategory],
) -> Option<Candidate> {
    let normalized_name = normalize_name(&name);
    if is_helper(&normalized_name) || is_helper(&normalize_name(exe_stem(&exe_path))) {
        return None;
    }
    let (category, (_, score)) = categories
        .iter()
        .rev()
        .filter_map(|&category| Some((category, match_score(&normalized_name, category)?)))
        .max_by_key(|&(_, score)| score)?;
    Some(Candidate {
        app: ScannedApp {
            id: target_identity(&name, &target),
            name,
            target,
            exe_path,
            category,
            icon: None,
            already_pinned: false,
        },
        score,
    })
}

fn take_unique(keys: impl Iterator<Item = String>, seen: &mut HashSet<String>) -> bool {
    let keys: Vec<_> = keys.collect();
    let unique = keys.iter().all(|key| !seen.contains(key));
    seen.extend(keys);
    unique
}

fn select_apps(
    mut candidates: Vec<Candidate>,
    categories: &[ScanCategory],
    pinned: &HashSet<String>,
    quick_pin: bool,
) -> Vec<ScannedApp> {
    for entry in &mut candidates {
        entry.app.already_pinned = entry.app.matches_pinned_keys(pinned);
    }
    if quick_pin {
        candidates.retain(|entry| !entry.app.already_pinned);
    }
    candidates.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.app.id.cmp(&b.app.id)));
    let mut queues: Vec<_> = categories
        .iter()
        .map(|category| {
            candidates
                .iter()
                .filter(move |entry| entry.app.category == *category)
        })
        .collect();
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    while selected.len() < MAX_SCAN_RESULTS {
        let before = selected.len();
        for queue in &mut queues {
            if let Some(entry) =
                queue.find(|entry| take_unique(scanned_keys(&entry.app), &mut seen))
            {
                selected.push(entry.app.clone());
                if selected.len() == MAX_SCAN_RESULTS {
                    break;
                }
            }
        }
        if selected.len() == before {
            break;
        }
    }
    selected
}

fn scan_apps(
    categories: &[ScanCategory],
    pinned: &HashSet<String>,
    quick_pin: bool,
) -> Vec<ScannedApp> {
    let mut unique = HashSet::new();
    let categories: Vec<_> = categories
        .iter()
        .copied()
        .filter(|category| unique.insert(*category))
        .collect();
    if categories.is_empty() {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    for (env, suffix, depth) in [
        ("APPDATA", r"Microsoft\Windows\Start Menu\Programs", 4),
        ("ProgramData", r"Microsoft\Windows\Start Menu\Programs", 4),
        ("USERPROFILE", "Desktop", 1),
        ("PUBLIC", "Desktop", 1),
    ] {
        if let Some(root) = std::env::var_os(env) {
            walk_shortcuts(
                &PathBuf::from(root).join(suffix),
                depth,
                &categories,
                &mut candidates,
            );
        }
    }
    if let Err(error) = discover_store_apps(&categories, &mut candidates) {
        eprintln!("Could not enumerate Windows AppsFolder: {error}");
    }

    let mut apps = select_apps(candidates, &categories, pinned, quick_pin);
    for app in &mut apps {
        app.icon = extract_app_icon(app);
    }
    apps
}

fn walk_shortcuts(dir: &Path, depth: usize, categories: &[ScanCategory], out: &mut Vec<Candidate>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth > 0 {
            walk_shortcuts(&path, depth - 1, categories, out);
        } else if kind.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            // Avoid invoking the shell for shortcuts outside the selected categories.
            if let Some(mut entry) = candidate(
                name.to_owned(),
                path.to_string_lossy().into_owned(),
                String::new(),
                categories,
            ) {
                let Ok(Some((exe_path, args))) = read_shortcut_target(&path) else {
                    continue;
                };
                entry.app.id = command_identity(&exe_path, &args);
                entry.app.exe_path = exe_path;
                out.push(entry);
            }
        }
    }
}

fn read_shortcut_target(path: &Path) -> windows::core::Result<Option<(String, String)>> {
    use std::os::windows::ffi::OsStrExt;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        file.Load(PCWSTR(wide.as_ptr()), STGM_READ)?;
        let mut target = vec![0; 32_768];
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        let mut args = vec![0; 32_768];
        link.GetArguments(&mut args)?;
        let path = String::from_utf16_lossy(&target[..nul_position(&target)]);
        let args = String::from_utf16_lossy(&args[..nul_position(&args)]);
        Ok(valid_shortcut_target(&path, &args).then_some((path, args)))
    }
}

fn nul_position(buffer: &[u16]) -> usize {
    buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len())
}

fn valid_shortcut_target(path: &str, args: &str) -> bool {
    let target = Path::new(path);
    if !target.is_absolute() || !target.is_file() {
        return false;
    }
    let stem = normalize_name(exe_stem(path));
    if !is_helper(&stem) {
        return true;
    }

    // Squirrel's Update.exe also serves as the normal launcher for apps like Discord.
    let mut words = args.split_whitespace();
    stem == "update"
        && words.next() == Some("--processStart")
        && words.next().is_some_and(|word| {
            let file = word.trim_matches('"');
            file.to_ascii_lowercase().ends_with(".exe")
                && !is_helper(&normalize_name(exe_stem(file)))
        })
}

fn shell_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let name = item.GetDisplayName(kind).ok()?;
        let result = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        result
    }
}

fn discover_store_apps(
    categories: &[ScanCategory],
    out: &mut Vec<Candidate>,
) -> windows::core::Result<()> {
    unsafe {
        let folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, HANDLE::default())?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut slot = [None];
            let mut fetched = 0;
            items.Next(&mut slot, Some(&mut fetched))?;
            let Some(item) = slot[0].take() else { break };
            let Some(aumid) = shell_name(&item, SIGDN_PARENTRELATIVEPARSING) else {
                continue;
            };
            let Some((family, app_id)) = aumid.split_once('!') else {
                continue;
            };
            // AppsFolder also contains unpackaged desktop apps. Packaged IDs use PFN!AppId.
            if !family.contains('_')
                || app_id.is_empty()
                || !aumid
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "._-!".contains(ch))
            {
                continue;
            }
            if let Some(name) = shell_name(&item, SIGDN_NORMALDISPLAY) {
                out.extend(candidate(
                    name,
                    format!("shell:AppsFolder\\{aumid}"),
                    String::new(),
                    categories,
                ));
            }
        }
    }
    Ok(())
}

fn extract_app_icon(app: &ScannedApp) -> Option<RawIcon> {
    extract_icon(&app.target, 64).or_else(|| {
        if app.exe_path.is_empty() {
            None
        } else {
            extract_icon(&app.exe_path, 64)
        }
    })
}

pub fn build_dock_item_from_scan(app: &ScannedApp) -> DockAppItem {
    DockAppItem {
        id: format!("pin:{}", app.id),
        name: app.name.clone(),
        launch_target: app.target.clone(),
        exe_path: app.exe_path.to_ascii_lowercase(),
        package_family: extract_package_family(&app.target)
            .or_else(|| extract_package_family(&app.exe_path)),
        is_pinned: true,
        is_running: false,
        is_active: false,
        hwnds: Vec::new(),
        window_titles: Vec::new(),
        icon: app.icon.clone(),
    }
}

pub fn merge_scanned_into_pinned(
    existing: &[DockAppItem],
    selected: &[ScannedApp],
) -> Vec<DockAppItem> {
    let mut seen: HashSet<_> = pinned_identity_keys(existing).into_iter().collect();
    let mut pins = existing.to_vec();
    pins.extend(
        selected
            .iter()
            .filter(|app| take_unique(scanned_keys(app), &mut seen))
            .map(build_dock_item_from_scan),
    );
    pins
}

pub fn replace_pinned_with_scanned(selected: &[ScannedApp]) -> Vec<DockAppItem> {
    let mut seen = HashSet::new();
    selected
        .iter()
        .filter(|app| take_unique(scanned_keys(app), &mut seen))
        .take(MAX_SCAN_RESULTS)
        .map(build_dock_item_from_scan)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str, target: &str, exe: &str) -> Candidate {
        candidate(name.into(), target.into(), exe.into(), &ScanCategory::ALL).unwrap()
    }

    #[test]
    fn recognizes_each_category_and_rejects_helper_shortcuts() {
        for (name, category) in [
            ("ChatGPT", ScanCategory::Ai),
            ("Microsoft OneNote", ScanCategory::Education),
            ("Visual Studio Code - Insiders", ScanCategory::Dev),
            ("Figma Dev", ScanCategory::Dev),
            ("Adobe Photoshop 2026", ScanCategory::Creative),
            ("Microsoft Teams", ScanCategory::Comms),
            ("Battle.net", ScanCategory::Gaming),
        ] {
            assert_eq!(fixture(name, "", "").app.category, category, "{name}");
        }

        for name in [
            "Cursorish",
            "Visual Studio Uninstaller",
            "Discord Updater",
            "Steam Update",
            "ChatGPT Crash Reporter",
            "GitHub Desktop Help",
            "Figma ChalzDock",
            "OpenTaskbar",
            "Visual Studio Developer PowerShell",
            "Visual Studio x64 Native Tools",
        ] {
            assert!(
                candidate(
                    name.into(),
                    String::new(),
                    String::new(),
                    &ScanCategory::ALL
                )
                .is_none(),
                "{name}"
            );
        }
        assert!(match_score("chatgpt", ScanCategory::Ai)
            .zip(match_score("microsoft copilot", ScanCategory::Ai))
            .is_some_and(|((_, chatgpt), (_, copilot))| chatgpt > copilot));
    }

    #[test]
    fn balances_categories_and_caps_scan_results() {
        let categories = [ScanCategory::Ai, ScanCategory::Education];
        let candidates = (0..12)
            .flat_map(|index| {
                [
                    fixture(
                        &format!("Claude {index}"),
                        &format!("claude{index}.lnk"),
                        "",
                    ),
                    fixture(
                        &format!("Notion {index}"),
                        &format!("notion{index}.lnk"),
                        "",
                    ),
                ]
            })
            .collect();

        let apps = select_apps(candidates, &categories, &HashSet::new(), false);

        assert_eq!(apps.len(), MAX_SCAN_RESULTS);
        assert!(apps
            .iter()
            .enumerate()
            .all(|(index, app)| app.category == categories[index % 2]));
    }

    fn shortcut(name: &str, target: &str, exe: &str, args: &str) -> Candidate {
        let mut entry = fixture(name, target, exe);
        entry.app.id = command_identity(exe, args);
        entry
    }

    #[test]
    fn legacy_taskbar_shortcut_matches_a_scan_alias_for_review_merge_and_quick_pin() {
        use std::os::windows::ffi::OsStrExt;

        let link_path =
            std::env::temp_dir().join(format!("ChalzDock-legacy-pin-{}.lnk", std::process::id()));
        let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        let wide_link: Vec<_> = link_path.as_os_str().encode_wide().chain(Some(0)).collect();
        let wide_exe: Vec<_> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
        let args = "/K echo Work";
        let wide_args: Vec<_> = args.encode_utf16().chain(Some(0)).collect();
        std::thread::spawn(move || unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let saved = (|| {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                link.SetPath(PCWSTR(wide_exe.as_ptr()))?;
                link.SetArguments(PCWSTR(wide_args.as_ptr()))?;
                let file: IPersistFile = link.cast()?;
                file.Save(PCWSTR(wide_link.as_ptr()), false)
            })();
            CoUninitialize();
            saved
        })
        .join()
        .unwrap()
        .unwrap();

        let exe_str = exe.to_str().unwrap();
        let mut legacy =
            build_dock_item_from_scan(&fixture("Cursor", link_path.to_str().unwrap(), exe_str).app);
        legacy.id = "pin:cursor".into();
        let pinned = [legacy];
        let keys: HashSet<_> = pinned_identity_keys(&pinned).into_iter().collect();
        let duplicate = shortcut("Cursor", "Start Menu/Cursor.lnk", exe_str, args).app;
        let different = shortcut("Cursor", "Desktop/Cursor.lnk", exe_str, "/K echo Other").app;
        let candidates = vec![
            Candidate {
                app: duplicate.clone(),
                score: 100,
            },
            Candidate {
                app: different.clone(),
                score: 90,
            },
        ];
        let merged = merge_scanned_into_pinned(&pinned, &[duplicate.clone(), different.clone()]);
        std::fs::remove_file(&link_path).unwrap();

        assert!(duplicate.matches_pinned_keys(&keys));
        assert!(!different.matches_pinned_keys(&keys));
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[1].id, format!("pin:{}", different.id));
        let quick = select_apps(candidates, &[ScanCategory::Ai], &keys, true);
        assert_eq!(quick.len(), 1);
        assert_eq!(quick[0].id, different.id);
    }

    #[test]
    fn deduplicates_shortcuts_for_the_same_executable_and_arguments() {
        let candidates = vec![
            shortcut(
                "VS Code",
                r"C:\Desktop\VS Code.lnk",
                r"C:\VSCode\Code.exe",
                "--profile Work",
            ),
            shortcut(
                "Visual Studio Code",
                r"C:\Start Menu\Visual Studio Code.lnk",
                r"c:\vscode\CODE.exe",
                " --profile Work",
            ),
        ];

        let apps = select_apps(candidates, &[ScanCategory::Dev], &HashSet::new(), false);

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Visual Studio Code");
    }

    #[test]
    fn shortcuts_with_distinct_arguments_keep_separate_pin_identities() {
        let exe = r"C:\Tools\pwsh.exe";
        let first = shortcut(
            "Windows Terminal",
            r"C:\Desktop\Terminal.lnk",
            exe,
            "-File Work.ps1",
        )
        .app;
        let second = shortcut(
            "Windows Terminal",
            r"C:\Start Menu\Terminal.lnk",
            exe,
            "-File work.ps1",
        )
        .app;
        let alias = shortcut(
            "Terminal",
            r"C:\Public\Desktop\Terminal.lnk",
            exe,
            "-File Work.ps1",
        )
        .app;
        let existing = [build_dock_item_from_scan(&first)];
        let keys = pinned_identity_keys(&existing).into_iter().collect();

        assert!(alias.matches_pinned_keys(&keys));
        assert!(!second.matches_pinned_keys(&keys));
        let merged = merge_scanned_into_pinned(&existing, &[alias, second]);
        assert_eq!(merged.len(), 2);
        assert_ne!(merged[0].id, merged[1].id);
    }

    #[test]
    fn distinct_store_app_ids_in_one_family_remain_distinct() {
        let first = fixture("Xbox", r"shell:AppsFolder\Microsoft.Xbox_example!Home", "").app;
        let same = fixture("Xbox", r"SHELL:APPSFOLDER\microsoft.xbox_example!HOME", "").app;
        let second = fixture(
            "Xbox",
            r"shell:AppsFolder\Microsoft.Xbox_example!Companion",
            "",
        )
        .app;
        let existing = [build_dock_item_from_scan(&first)];
        let keys = pinned_identity_keys(&existing).into_iter().collect();

        assert!(same.matches_pinned_keys(&keys));
        assert!(!second.matches_pinned_keys(&keys));
        let pins = replace_pinned_with_scanned(&[first, same, second]);
        assert_eq!(pins.len(), 2);
        assert_eq!(pins[0].package_family, pins[1].package_family);
        assert_ne!(pins[0].id, pins[1].id);
    }

    #[test]
    fn shortcut_target_validation_rejects_broken_or_unresolved_targets() {
        let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        let missing = exe.with_extension("missing-scanner-fixture");
        assert!(valid_shortcut_target(exe.to_str().unwrap(), ""));
        assert!(!valid_shortcut_target(missing.to_str().unwrap(), ""));
        assert!(!valid_shortcut_target(
            exe.parent().unwrap().to_str().unwrap(),
            ""
        ));
        assert!(!valid_shortcut_target("", ""));
        assert!(!valid_shortcut_target("pwsh.exe", ""));
    }

    #[test]
    fn quick_pin_excludes_existing_pins_before_applying_the_cap() {
        let categories = [ScanCategory::Ai];
        let candidates: Vec<_> = std::iter::once(fixture("ChatGPT", "chatgpt.lnk", ""))
            .chain((0..MAX_SCAN_RESULTS).map(|index| {
                fixture(
                    &format!("Claude {index}"),
                    &format!("claude{index}.lnk"),
                    "",
                )
            }))
            .collect();
        let pinned = [build_dock_item_from_scan(&candidates[0].app)];
        let keys = pinned_identity_keys(&pinned).into_iter().collect();

        let review = select_apps(
            candidates
                .iter()
                .map(|entry| Candidate {
                    app: entry.app.clone(),
                    score: entry.score,
                })
                .collect(),
            &categories,
            &keys,
            false,
        );
        assert!(review[0].already_pinned);
        let quick = select_apps(candidates, &categories, &keys, true);
        assert_eq!(quick.len(), MAX_SCAN_RESULTS);
        assert!(quick
            .iter()
            .all(|app| !app.already_pinned && app.name != "ChatGPT"));
    }

    #[test]
    fn building_a_pin_copies_the_worker_icon_pixels() {
        let mut app = fixture("Claude", "missing-scanner-target.lnk", "").app;
        app.icon = Some(RawIcon {
            width: 1,
            height: 1,
            bgra: vec![5, 10, 15, 255],
        });

        let pin = build_dock_item_from_scan(&app);
        let icon = pin.icon.unwrap();
        assert_eq!((icon.width, icon.height), (1, 1));
        assert_eq!(icon.bgra, [5, 10, 15, 255]);
    }

    #[test]
    fn merges_new_pins_in_order_and_skips_case_insensitive_duplicates() {
        let first = build_dock_item_from_scan(&fixture("Claude", "", "").app);
        let second =
            build_dock_item_from_scan(&fixture("Cursor", r"C:\Desktop\Cursor.lnk", "").app);
        let selected = [
            fixture("CLAUDE", "", "").app,
            fixture("Cursor Beta", "c:/desktop/cursor.lnk", "").app,
            fixture("Notion", "notion.lnk", "").app,
            fixture("NOTION", "NOTION.LNK", "").app,
        ];

        let pins = merge_scanned_into_pinned(&[first, second], &selected);

        assert_eq!(
            pins.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
            ["Claude", "Cursor", "Notion"]
        );
        assert!(pins.iter().all(|app| app.is_pinned));
    }

    #[test]
    fn replaces_pins_with_up_to_ten_unique_selections() {
        let mut apps = vec![fixture("Claude", "claude.lnk", "").app; 2];
        apps.extend((0..12).map(|index| {
            fixture(
                &format!("Notion {index}"),
                &format!("notion{index}.lnk"),
                "",
            )
            .app
        }));

        let pins = replace_pinned_with_scanned(&apps);

        assert!(replace_pinned_with_scanned(&[]).is_empty());
        assert_eq!(pins.len(), MAX_SCAN_RESULTS);
        assert_eq!(pins[0].name, "Claude");
        assert_eq!(pins[9].name, "Notion 8");
    }

    #[test]
    fn ignores_older_results_when_polling() {
        let (requests, request_rx) = mpsc::channel();
        let (result_tx, results) = mpsc::channel();
        let scanner = AppScannerService {
            requests,
            results,
            version: Cell::new(0),
            scanning: Cell::new(false),
        };
        let key = command_identity("pwsh.exe", "-File Work.ps1");
        scanner.request_scan(vec![ScanCategory::Ai], false, vec![key.clone()]);
        scanner.request_scan(vec![ScanCategory::Dev], true, Vec::new());
        let first = request_rx.try_recv().unwrap();
        assert!(first.pinned_keys.contains(&key));
        let second = request_rx.try_recv().unwrap();
        assert_eq!(second.categories, [ScanCategory::Dev]);
        for request in [first, second] {
            result_tx
                .send(ScanBatch {
                    version: request.version,
                    quick_pin: request.quick_pin,
                    apps: Vec::new(),
                })
                .unwrap();
        }

        assert!(scanner.is_scanning());
        let result = scanner.poll_result().unwrap();
        assert_eq!(result.version, 2);
        assert!(result.quick_pin);
        assert!(!scanner.is_scanning());
        assert!(scanner.poll_result().is_none());
    }
}
