use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpotlightHotkey {
    #[default]
    AltSpace,
    CtrlSpace,
}

/// 界面语言：跟随系统（默认）、中文、英文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppLang {
    #[default]
    Auto,
    Zh,
    En,
}

impl AppLang {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Zh, Self::En];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Zh => "中文",
            Self::En => "English",
        }
    }

    pub fn resolve(self) -> crate::i18n::Lang {
        match self {
            Self::Auto => crate::i18n::Lang::detect_system(),
            Self::Zh => crate::i18n::Lang::Zh,
            Self::En => crate::i18n::Lang::En,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HourFormat {
    #[default]
    Auto,
    H24,
    H12,
}

impl HourFormat {
    pub const ALL: [Self; 3] = [Self::Auto, Self::H24, Self::H12];

    pub fn resolve_24h(self, system_24h: bool) -> bool {
        match self {
            Self::Auto => system_24h,
            Self::H24 => true,
            Self::H12 => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::H24 => "24-hour",
            Self::H12 => "12-hour",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    SmokedObsidian,
    LiquidGlass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickerFont {
    #[default]
    CleanSans,
    Mono,
    Editorial,
    DotMatrix,
}

impl TickerFont {
    pub const ALL: [Self; 4] = [
        Self::CleanSans,
        Self::Mono,
        Self::Editorial,
        Self::DotMatrix,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CleanSans => "Clean Sans",
            Self::Mono => "Mono",
            Self::Editorial => "Editorial",
            Self::DotMatrix => "Dot Matrix",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickerMotion {
    #[default]
    Marquee,
    Static,
}

impl TickerMotion {
    pub const ALL: [Self; 2] = [Self::Marquee, Self::Static];

    pub fn label(self) -> &'static str {
        match self {
            Self::Marquee => "Marquee",
            Self::Static => "Static",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickerIcon {
    None,
    #[default]
    Target,
    Headphones,
    Coffee,
    Flame,
    Code,
    Phone,
    Moon,
    Bolt,
    BellOff,
}

impl TickerIcon {
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::Target,
        Self::Headphones,
        Self::Coffee,
        Self::Flame,
        Self::Code,
        Self::Phone,
        Self::Moon,
        Self::Bolt,
        Self::BellOff,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Target => "Target",
            Self::Headphones => "Headphones",
            Self::Coffee => "Coffee",
            Self::Flame => "Flame",
            Self::Code => "Code",
            Self::Phone => "Phone",
            Self::Moon => "Moon",
            Self::Bolt => "Bolt",
            Self::BellOff => "Bell Off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickerAccent {
    #[default]
    Platinum,
    Amber,
    Emerald,
    Rose,
    Sky,
}

impl TickerAccent {
    pub const ALL: [Self; 5] = [
        Self::Platinum,
        Self::Amber,
        Self::Emerald,
        Self::Rose,
        Self::Sky,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Platinum => "Platinum",
            Self::Amber => "Amber",
            Self::Emerald => "Emerald",
            Self::Rose => "Rose",
            Self::Sky => "Sky",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IslandVisibilityMode {
    #[default]
    FollowDock,
    AlwaysVisible,
    AutoHide,
    ActivityOnly,
}

impl IslandVisibilityMode {
    pub const ALL: [Self; 4] = [
        Self::FollowDock,
        Self::AlwaysVisible,
        Self::AutoHide,
        Self::ActivityOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FollowDock => "Follow Dock",
            Self::AlwaysVisible => "Always",
            Self::AutoHide => "Auto-Hide",
            Self::ActivityOnly => "Activity",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WidgetPlacement {
    #[default]
    Island,
    Dock,
    Both,
    Off,
}

impl WidgetPlacement {
    pub const ALL: [Self; 4] = [Self::Island, Self::Dock, Self::Both, Self::Off];

    pub fn on_island(self) -> bool {
        matches!(self, Self::Island | Self::Both)
    }

    pub fn on_dock(self) -> bool {
        matches!(self, Self::Dock | Self::Both)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Island => "Island",
            Self::Dock => "Dock",
            Self::Both => "Both",
            Self::Off => "Off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DockPosition {
    #[default]
    Bottom,
    Left,
    Right,
    Top,
}

impl DockPosition {
    pub const ALL: [Self; 4] = [Self::Bottom, Self::Left, Self::Right, Self::Top];

    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    pub fn is_top(self) -> bool {
        matches!(self, Self::Top)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bottom => "Bottom",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Top => "Top",
        }
    }
}

pub const MAX_DOCK_STACKS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StackIcon {
    #[default]
    Auto,
    Folder,
    Downloads,
    Documents,
    Code,
    Pictures,
    Music,
    Videos,
    Desktop,
    Games,
    Star,
}

impl StackIcon {
    pub const ALL: [Self; 11] = [
        Self::Auto,
        Self::Folder,
        Self::Downloads,
        Self::Documents,
        Self::Code,
        Self::Pictures,
        Self::Music,
        Self::Videos,
        Self::Desktop,
        Self::Games,
        Self::Star,
    ];

    #[allow(dead_code)]
    pub fn next(self) -> Self {
        Self::ALL
            .iter()
            .position(|&icon| icon == self)
            .map_or(Self::Auto, |index| Self::ALL[(index + 1) % Self::ALL.len()])
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Folder => "Folder",
            Self::Downloads => "Downloads",
            Self::Documents => "Documents",
            Self::Code => "Code",
            Self::Pictures => "Pictures",
            Self::Music => "Music",
            Self::Videos => "Videos",
            Self::Desktop => "Desktop",
            Self::Games => "Games",
            Self::Star => "Star",
        }
    }

    pub fn resolve_for_folder(self, name: &str, path: &str) -> Self {
        if self != Self::Auto {
            return self;
        }

        let leaf = path
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default();
        Self::from_folder_hint(name)
            .or_else(|| Self::from_folder_hint(leaf))
            .unwrap_or(Self::Folder)
    }

    fn from_folder_hint(hint: &str) -> Option<Self> {
        let hint = hint.trim().to_ascii_lowercase();
        let exact = match hint.as_str() {
            "downloads" | "download" => Self::Downloads,
            "documents" | "document" | "docs" => Self::Documents,
            "pictures" | "picture" | "photos" | "images" | "screenshots" => Self::Pictures,
            "music" | "audio" | "songs" => Self::Music,
            "videos" | "video" | "movies" | "recordings" | "clips" => Self::Videos,
            "desktop" => Self::Desktop,
            "code" | "project" | "projects" | "dev" | "repo" | "repos" | "github" | "workspace"
            | "src" | "work" => Self::Code,
            "games" | "game" | "steam" => Self::Games,
            _ => Self::Auto,
        };
        if exact != Self::Auto {
            return Some(exact);
        }

        let keywords: [(Self, &[&str]); 8] = [
            (Self::Pictures, &["screenshot", "photo", "image", "picture"]),
            (Self::Downloads, &["download"]),
            (Self::Documents, &["document", "docs"]),
            (Self::Music, &["music", "audio", "song"]),
            (Self::Videos, &["video", "movie", "clip", "recording"]),
            (Self::Desktop, &["desktop"]),
            (
                Self::Code,
                &["project", "code", "repo", "github", "workspace", "dev"],
            ),
            (Self::Games, &["game", "steam"]),
        ];
        keywords
            .into_iter()
            .find_map(|(icon, terms)| terms.iter().any(|term| hint.contains(term)).then_some(icon))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StackColor {
    #[default]
    Auto,
    Blue,
    Amber,
    Teal,
    Violet,
    Cobalt,
    Pink,
    Orange,
    Emerald,
    Purple,
    Gold,
    Graphite,
}

impl StackColor {
    pub const ALL: [Self; 12] = [
        Self::Auto,
        Self::Blue,
        Self::Amber,
        Self::Teal,
        Self::Violet,
        Self::Cobalt,
        Self::Pink,
        Self::Orange,
        Self::Emerald,
        Self::Purple,
        Self::Gold,
        Self::Graphite,
    ];

    #[allow(dead_code)]
    pub fn next(self) -> Self {
        Self::ALL
            .iter()
            .position(|&color| color == self)
            .map_or(Self::Auto, |index| Self::ALL[(index + 1) % Self::ALL.len()])
    }

    pub fn resolve_for_icon(self, resolved_icon: StackIcon) -> Self {
        if self != Self::Auto {
            return self;
        }

        match resolved_icon {
            StackIcon::Downloads => Self::Blue,
            StackIcon::Auto | StackIcon::Folder => Self::Amber,
            StackIcon::Pictures => Self::Teal,
            StackIcon::Code => Self::Violet,
            StackIcon::Documents => Self::Cobalt,
            StackIcon::Music => Self::Pink,
            StackIcon::Videos => Self::Orange,
            StackIcon::Desktop => Self::Emerald,
            StackIcon::Games => Self::Purple,
            StackIcon::Star => Self::Gold,
        }
    }

    pub fn gradient_rgb(self, resolved_icon: StackIcon) -> ((f32, f32, f32), (f32, f32, f32)) {
        match self.resolve_for_icon(resolved_icon) {
            Self::Blue => ((0.22, 0.58, 1.00), (0.09, 0.36, 0.90)),
            Self::Auto | Self::Amber => ((1.00, 0.75, 0.18), (0.91, 0.52, 0.05)),
            Self::Teal => ((0.14, 0.82, 0.85), (0.04, 0.58, 0.72)),
            Self::Violet => ((0.56, 0.38, 1.00), (0.37, 0.20, 0.88)),
            Self::Cobalt => ((0.30, 0.66, 1.00), (0.14, 0.44, 0.88)),
            Self::Pink => ((1.00, 0.33, 0.50), (0.85, 0.14, 0.34)),
            Self::Orange => ((1.00, 0.44, 0.22), (0.86, 0.25, 0.08)),
            Self::Emerald => ((0.16, 0.83, 0.46), (0.05, 0.60, 0.31)),
            Self::Purple => ((0.77, 0.32, 1.00), (0.54, 0.16, 0.86)),
            Self::Gold => ((1.00, 0.83, 0.16), (0.89, 0.59, 0.02)),
            Self::Graphite => ((0.28, 0.31, 0.37), (0.15, 0.17, 0.22)),
        }
    }

    pub fn accent_rgb(self, resolved_icon: StackIcon) -> (f32, f32, f32) {
        let color = self.resolve_for_icon(resolved_icon);
        match color {
            Self::Graphite => (0.58, 0.65, 0.77),
            _ => color.gradient_rgb(resolved_icon).0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWeatherLocation {
    pub city: String,
    pub region: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockStackConfig {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub icon: StackIcon,
    #[serde(default)]
    pub color: StackColor,
    #[serde(default)]
    pub custom_icon_path: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_dock_stacks() -> Vec<DockStackConfig> {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let downloads = PathBuf::from(profile).join("Downloads");
        if downloads.is_dir() {
            return vec![DockStackConfig {
                id: "stack:downloads".to_string(),
                name: "Downloads".to_string(),
                path: downloads.to_string_lossy().to_string(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            }];
        }
    }
    Vec::new()
}

fn default_glass_tint() -> f32 {
    1.0
}

fn default_glass_refraction() -> f32 {
    1.0
}

fn default_glass_dispersion() -> f32 {
    0.45
}

fn default_glass_frost() -> f32 {
    0.35
}

fn default_glass_live_refraction() -> bool {
    false
}

fn default_liquid_lens_enabled() -> bool {
    true
}

fn default_alt_tab_3d_card_scale() -> f32 {
    1.0
}

fn default_alt_tab_3d_tilt_deg() -> f32 {
    24.0
}

fn default_alt_tab_3d_backdrop_dim() -> f32 {
    0.45
}

const fn default_island_hover_hide_delay_ms() -> u32 {
    450
}

const fn default_ticker_default_mins() -> u32 {
    15
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartPinnedApp {
    pub id: String,
    pub name: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub smart_auto_hide: bool,
    pub acrylic_backdrop: bool,
    pub dock_corner_radius: f32,
    pub dock_height: f32,
    pub dock_bottom_gap: f32,
    pub dock_opacity: f32,
    #[serde(default)]
    pub dock_position: DockPosition,
    #[serde(default)]
    pub dock_follow_cursor: bool,
    #[serde(default = "default_true")]
    pub dock_badges_enabled: bool,
    pub magnification_enabled: bool,
    #[serde(default = "default_liquid_lens_enabled")]
    pub liquid_lens_enabled: bool,
    pub auto_check_updates: bool,
    pub magnification_max_scale: f32,
    pub dynamic_island_enabled: bool,
    pub dynamic_island_hide_in_fullscreen: bool,
    pub dynamic_island_opacity: f32,
    pub dynamic_island_scale: f32,
    #[serde(default)]
    pub island_visibility_mode: IslandVisibilityMode,
    #[serde(default = "default_island_hover_hide_delay_ms")]
    pub island_hover_hide_delay_ms: u32,
    #[serde(default)]
    pub converter_output_dir: Option<String>,
    #[serde(default)]
    pub ticker_font: TickerFont,
    #[serde(default)]
    pub ticker_motion: TickerMotion,
    #[serde(default)]
    pub ticker_icon: TickerIcon,
    #[serde(default)]
    pub ticker_accent: TickerAccent,
    #[serde(default = "default_ticker_default_mins")]
    pub ticker_default_mins: u32,
    pub island_notifications_enabled: bool,
    pub island_suppress_native_toasts: bool,
    #[serde(default)]
    pub dnd_enabled: bool,
    #[serde(default)]
    pub sync_display_brightness: bool,
    pub intercept_win_key: bool,
    pub intercept_win_r: bool,
    #[serde(default = "default_true")]
    pub intercept_win_a: bool,
    #[serde(default = "default_true")]
    pub block_win_key_in_fullscreen: bool,
    #[serde(default = "default_true")]
    pub alt_tab_3d_enabled: bool,
    #[serde(default = "default_alt_tab_3d_card_scale")]
    pub alt_tab_3d_card_scale: f32,
    #[serde(default = "default_alt_tab_3d_tilt_deg")]
    pub alt_tab_3d_tilt_deg: f32,
    #[serde(default = "default_alt_tab_3d_backdrop_dim")]
    pub alt_tab_3d_backdrop_dim: f32,
    #[serde(default = "default_true")]
    pub alt_tab_3d_reflections: bool,
    #[serde(default)]
    pub widget_media: WidgetPlacement,
    #[serde(default)]
    pub widget_weather: WidgetPlacement,
    #[serde(default)]
    pub widget_ai: WidgetPlacement,
    #[serde(default)]
    pub widget_timer: WidgetPlacement,
    #[serde(default)]
    pub widget_shelf: WidgetPlacement,
    #[serde(default)]
    pub widget_awake: WidgetPlacement,
    #[serde(default = "default_true")]
    pub dock_stats_enabled: bool,
    #[serde(default = "default_true")]
    pub dock_start_enabled: bool,
    #[serde(default = "default_true")]
    pub dock_search_enabled: bool,
    #[serde(default = "default_true")]
    pub dock_audio_enabled: bool,
    #[serde(default = "default_true")]
    pub dock_clock_enabled: bool,
    #[serde(default = "default_true")]
    pub dock_tray_enabled: bool,
    #[serde(default = "default_true")]
    pub dock_recycle_bin_enabled: bool,
    #[serde(default)]
    pub dock_battery_enabled: bool,
    #[serde(default)]
    pub dock_quick_tools_enabled: bool,
    #[serde(default)]
    pub dock_dnd_enabled: bool,
    #[serde(default = "default_true")]
    pub island_mod_stats: bool,
    #[serde(default = "default_true")]
    pub island_mod_screentime: bool,
    #[serde(default = "default_true")]
    pub island_mod_converter: bool,
    #[serde(default = "default_true")]
    pub island_mod_alerts: bool,
    #[serde(default = "default_true")]
    pub island_mod_search: bool,
    #[serde(default = "default_true")]
    pub island_mod_ticker: bool,
    #[serde(default = "default_true")]
    pub island_mod_battery: bool,
    #[serde(default)]
    pub start_pinned_apps: Vec<StartPinnedApp>,
    #[serde(default)]
    pub start_unpinned_apps: Vec<String>,
    #[serde(default = "default_true")]
    pub global_shortcuts_enabled: bool,
    pub spotlight_hotkey: SpotlightHotkey,
    #[serde(default)]
    pub theme: ThemePreset,
    #[serde(default = "default_glass_tint")]
    pub glass_tint: f32,
    #[serde(default = "default_glass_refraction")]
    pub glass_refraction: f32,
    #[serde(default = "default_glass_dispersion")]
    pub glass_dispersion: f32,
    #[serde(default = "default_glass_frost")]
    pub glass_frost: f32,
    #[serde(default = "default_glass_live_refraction")]
    pub glass_live_refraction: bool,
    #[serde(default = "default_true")]
    pub launch_animation_enabled: bool,
    #[serde(default = "default_true")]
    pub window_preview_enabled: bool,
    #[serde(default = "default_true")]
    pub dock_click_expose_enabled: bool,
    #[serde(default)]
    pub weather_location: Option<SavedWeatherLocation>,
    #[serde(default)]
    pub weather_use_fahrenheit: bool,
    #[serde(default = "default_true")]
    pub screen_time_enabled: bool,
    #[serde(default = "default_dock_stacks")]
    pub dock_stacks: Vec<DockStackConfig>,
    // --- 汉化版自定义配置 ---
    #[serde(default)]
    pub language: AppLang,
    #[serde(default)]
    pub hour_format: HourFormat,
    #[serde(default = "default_island_expand_hide_delay_ms")]
    pub island_expand_hide_delay_ms: u32,
    #[serde(default)]
    pub island_offset_x: Option<i32>,
    #[serde(default)]
    pub island_offset_y: Option<i32>,
    #[serde(default)]
    pub widget_memo: WidgetPlacement,
    #[serde(default)]
    pub widget_stock: WidgetPlacement,
    #[serde(default = "default_true")]
    pub timer_alarm_enabled: bool,
    #[serde(default = "default_true")]
    pub timer_alarm_flash: bool,
    #[serde(default = "default_timer_alarm_sound")]
    pub timer_alarm_sound: String,
    #[serde(default)]
    pub light_player_path: Option<String>,
    #[serde(default)]
    pub music_library_dir: Option<String>,
}

fn default_island_expand_hide_delay_ms() -> u32 {
    2500
}

fn default_timer_alarm_sound() -> String {
    "chime".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            smart_auto_hide: true,
            acrylic_backdrop: false,
            dock_corner_radius: 14.0,
            dock_height: 48.0,
            dock_bottom_gap: 8.0,
            dock_opacity: 0.76,
            dock_position: DockPosition::Bottom,
            dock_follow_cursor: false,
            dock_badges_enabled: true,
            magnification_enabled: true,
            liquid_lens_enabled: true,
            auto_check_updates: true,
            magnification_max_scale: 1.48,
            dynamic_island_enabled: true,
            dynamic_island_hide_in_fullscreen: true,
            dynamic_island_opacity: 0.84,
            dynamic_island_scale: 1.0,
            island_visibility_mode: IslandVisibilityMode::FollowDock,
            island_hover_hide_delay_ms: 450,
            converter_output_dir: None,
            ticker_font: TickerFont::default(),
            ticker_motion: TickerMotion::default(),
            ticker_icon: TickerIcon::default(),
            ticker_accent: TickerAccent::default(),
            ticker_default_mins: default_ticker_default_mins(),
            island_notifications_enabled: true,
            island_suppress_native_toasts: true,
            dnd_enabled: false,
            sync_display_brightness: false,
            intercept_win_key: true,
            intercept_win_r: true,
            intercept_win_a: true,
            block_win_key_in_fullscreen: true,
            alt_tab_3d_enabled: true,
            alt_tab_3d_card_scale: default_alt_tab_3d_card_scale(),
            alt_tab_3d_tilt_deg: default_alt_tab_3d_tilt_deg(),
            alt_tab_3d_backdrop_dim: default_alt_tab_3d_backdrop_dim(),
            alt_tab_3d_reflections: true,
            widget_media: WidgetPlacement::Island,
            widget_weather: WidgetPlacement::Island,
            widget_ai: WidgetPlacement::Island,
            widget_timer: WidgetPlacement::Island,
            widget_shelf: WidgetPlacement::Island,
            widget_awake: WidgetPlacement::Island,
            dock_stats_enabled: true,
            dock_start_enabled: true,
            dock_search_enabled: true,
            dock_audio_enabled: true,
            dock_clock_enabled: true,
            dock_tray_enabled: true,
            dock_recycle_bin_enabled: true,
            dock_battery_enabled: false,
            dock_quick_tools_enabled: false,
            dock_dnd_enabled: false,
            island_mod_stats: true,
            island_mod_screentime: true,
            island_mod_converter: true,
            island_mod_alerts: true,
            island_mod_search: true,
            island_mod_ticker: true,
            island_mod_battery: true,
            start_pinned_apps: Vec::new(),
            start_unpinned_apps: Vec::new(),
            global_shortcuts_enabled: true,
            spotlight_hotkey: SpotlightHotkey::AltSpace,
            theme: ThemePreset::SmokedObsidian,
            glass_tint: 1.0,
            glass_refraction: 1.0,
            glass_dispersion: 0.45,
            glass_frost: 0.35,
            glass_live_refraction: false,
            launch_animation_enabled: true,
            window_preview_enabled: true,
            dock_click_expose_enabled: true,
            weather_location: None,
            weather_use_fahrenheit: false,
            screen_time_enabled: true,
            dock_stacks: default_dock_stacks(),
            language: AppLang::Auto,
            hour_format: HourFormat::Auto,
            island_expand_hide_delay_ms: default_island_expand_hide_delay_ms(),
            island_offset_x: None,
            island_offset_y: None,
            widget_memo: WidgetPlacement::Island,
            widget_stock: WidgetPlacement::Island,
            timer_alarm_enabled: true,
            timer_alarm_flash: true,
            timer_alarm_sound: default_timer_alarm_sound(),
            light_player_path: None,
            music_library_dir: None,
        }
    }
}

impl AppConfig {
    pub fn is_liquid_glass(&self) -> bool {
        self.theme == ThemePreset::LiquidGlass
    }

    pub fn select_theme(&mut self, preset: ThemePreset) {
        self.theme = preset;
        self.glass_tint = 1.0;
        self.acrylic_backdrop = false;
        self.glass_live_refraction = false;
    }

    pub fn reset_theme_glass(&mut self) {
        self.glass_tint = 1.0;
        self.glass_refraction = 1.0;
        self.glass_dispersion = 0.45;
        self.glass_frost = 0.35;
        self.glass_live_refraction = false;
        self.dock_opacity = 0.76;
        self.dynamic_island_opacity = 0.84;
        self.acrylic_backdrop = false;
    }

    pub fn clamped(&self) -> Self {
        let mut config = self.clone();
        config.clamp_in_place();
        config
    }

    pub fn clamp_in_place(&mut self) {
        let defaults = Self::default();
        self.dock_height = clamp_finite(self.dock_height, defaults.dock_height, 38.0, 64.0);
        self.dock_corner_radius = clamp_finite(
            self.dock_corner_radius,
            defaults.dock_corner_radius,
            6.0,
            22.0,
        );
        self.dock_bottom_gap =
            clamp_finite(self.dock_bottom_gap, defaults.dock_bottom_gap, 0.0, 24.0);
        self.dock_opacity = clamp_finite(self.dock_opacity, defaults.dock_opacity, 0.35, 0.95);
        self.magnification_max_scale = clamp_finite(
            self.magnification_max_scale,
            defaults.magnification_max_scale,
            1.10,
            1.80,
        );
        self.dynamic_island_opacity = clamp_finite(
            self.dynamic_island_opacity,
            defaults.dynamic_island_opacity,
            0.45,
            0.95,
        );
        self.dynamic_island_scale = clamp_finite(
            self.dynamic_island_scale,
            defaults.dynamic_island_scale,
            0.80,
            1.25,
        );
        self.island_hover_hide_delay_ms = self.island_hover_hide_delay_ms.clamp(0, 1500);
        self.island_expand_hide_delay_ms = self.island_expand_hide_delay_ms.clamp(0, 8000);
        self.ticker_default_mins = self.ticker_default_mins.clamp(1, 240);
        self.glass_tint = clamp_finite(self.glass_tint, defaults.glass_tint, 0.50, 1.35);
        self.glass_refraction =
            clamp_finite(self.glass_refraction, defaults.glass_refraction, 0.0, 2.0);
        self.glass_dispersion =
            clamp_finite(self.glass_dispersion, defaults.glass_dispersion, 0.0, 1.5);
        self.glass_frost = clamp_finite(self.glass_frost, defaults.glass_frost, 0.0, 1.0);
        self.alt_tab_3d_card_scale = clamp_finite(
            self.alt_tab_3d_card_scale,
            defaults.alt_tab_3d_card_scale,
            0.75,
            1.25,
        );
        self.alt_tab_3d_tilt_deg = clamp_finite(
            self.alt_tab_3d_tilt_deg,
            defaults.alt_tab_3d_tilt_deg,
            0.0,
            60.0,
        );
        self.alt_tab_3d_backdrop_dim = clamp_finite(
            self.alt_tab_3d_backdrop_dim,
            defaults.alt_tab_3d_backdrop_dim,
            0.0,
            0.85,
        );
        if let Some(loc) = &self.weather_location {
            if !loc.lat.is_finite() || !loc.lon.is_finite() {
                self.weather_location = None;
            }
        }
        self.dock_stacks.retain(|s| !s.path.trim().is_empty());
        self.dock_stacks.truncate(MAX_DOCK_STACKS);
        for stack in &mut self.dock_stacks {
            if stack
                .custom_icon_path
                .as_deref()
                .is_some_and(|path| path.trim().is_empty())
            {
                stack.custom_icon_path = None;
            }
        }
    }

    pub fn config_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("ChalzDock").join("config.json")
    }

    pub fn load_with_first_run() -> (Self, bool) {
        let primary = Self::config_path();
        let legacy = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|b| b.join("SmokedDock").join("config.json"));
        Self::load_from_paths(&primary, legacy.as_deref())
    }

    fn load_from_paths(
        primary: &std::path::Path,
        legacy: Option<&std::path::Path>,
    ) -> (Self, bool) {
        if let Ok(raw) = fs::read_to_string(primary) {
            if let Ok(parsed) = serde_json::from_str::<Self>(&raw) {
                return (parsed.clamped(), false);
            }
        }
        // Seamless one-time migration from earlier SmokedDock config if present
        if let Some(legacy_path) = legacy {
            if let Ok(raw) = fs::read_to_string(legacy_path) {
                if let Ok(parsed) = serde_json::from_str::<Self>(&raw) {
                    let config = parsed.clamped();
                    config.save_to(primary);
                    return (config, false);
                }
            }
        }
        let cfg = Self::default();
        cfg.save_to(primary);
        (cfg, true)
    }

    pub fn save(&self) {
        let _ = self.try_save();
    }

    pub fn try_save(&self) -> std::io::Result<()> {
        self.try_save_to(&Self::config_path())
    }

    pub fn try_save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

        if path.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::IsADirectory,
                "config path is a directory",
            ));
        }
        let parent = path.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "config path has no parent")
        })?;
        fs::create_dir_all(parent)?;
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.json");
        let tmp = parent.join(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
        fs::write(&tmp, json)?;
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(())
    }

    fn save_to(&self, path: &std::path::Path) {
        let _ = self.try_save_to(path);
    }
}

fn clamp_finite(value: f32, default: f32, min: f32, max: f32) -> f32 {
    if !value.is_finite() {
        return default;
    }
    value.clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_configs_get_converter_and_ticker_defaults() {
        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        for cfg in [legacy, AppConfig::default()] {
            assert_eq!(cfg.converter_output_dir, None);
            assert_eq!(cfg.ticker_font, TickerFont::CleanSans);
            assert_eq!(cfg.ticker_motion, TickerMotion::Marquee);
            assert_eq!(cfg.ticker_icon, TickerIcon::Target);
            assert_eq!(cfg.ticker_accent, TickerAccent::Platinum);
            assert_eq!(cfg.ticker_default_mins, 15);
        }
    }

    #[test]
    fn converter_and_ticker_preferences_round_trip() {
        let cfg = AppConfig {
            converter_output_dir: Some(r"D:\Exports".into()),
            ticker_font: TickerFont::DotMatrix,
            ticker_motion: TickerMotion::Static,
            ticker_icon: TickerIcon::BellOff,
            ticker_accent: TickerAccent::Sky,
            ticker_default_mins: 37,
            ..Default::default()
        };
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json["ticker_font"], "dot_matrix");
        assert_eq!(json["ticker_motion"], "static");
        assert_eq!(json["ticker_icon"], "bell_off");
        assert_eq!(json["ticker_accent"], "sky");
        let restored: AppConfig = serde_json::from_value(json).unwrap();
        assert_eq!(restored.converter_output_dir, cfg.converter_output_dir);
        assert_eq!(restored.ticker_font, cfg.ticker_font);
        assert_eq!(restored.ticker_motion, cfg.ticker_motion);
        assert_eq!(restored.ticker_icon, cfg.ticker_icon);
        assert_eq!(restored.ticker_accent, cfg.ticker_accent);
        assert_eq!(restored.ticker_default_mins, 37);
    }

    #[test]
    fn ticker_icons_and_accents_have_labels_and_round_trip() {
        for icon in TickerIcon::ALL {
            assert!(!icon.label().is_empty());
            let json = serde_json::to_string(&icon).unwrap();
            assert_eq!(serde_json::from_str::<TickerIcon>(&json).unwrap(), icon);
        }
        for accent in TickerAccent::ALL {
            assert!(!accent.label().is_empty());
            let json = serde_json::to_string(&accent).unwrap();
            assert_eq!(serde_json::from_str::<TickerAccent>(&json).unwrap(), accent);
        }
    }

    #[test]
    fn ticker_duration_is_clamped_to_four_hours() {
        for (mins, expected) in [(0, 1), (1, 1), (120, 120), (240, 240), (999, 240)] {
            let mut cfg = AppConfig {
                ticker_default_mins: mins,
                ..Default::default()
            };
            cfg.clamp_in_place();
            assert_eq!(cfg.ticker_default_mins, expected);
        }
    }

    #[test]
    fn weather_units_and_screen_time_default_on_legacy_json_and_round_trip() {
        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        for config in [legacy, AppConfig::default()] {
            assert!(!config.weather_use_fahrenheit);
            assert!(config.screen_time_enabled);
        }
        let custom = AppConfig {
            weather_use_fahrenheit: true,
            screen_time_enabled: false,
            ..Default::default()
        };
        let json = serde_json::to_string(&custom).unwrap();
        let restored: AppConfig = serde_json::from_str(&json).unwrap();
        assert!(restored.weather_use_fahrenheit);
        assert!(!restored.screen_time_enabled);
    }

    #[test]
    fn legacy_json_defaults_keyboard_shortcuts() {
        let config: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();

        assert!(config.intercept_win_key);
        assert!(config.intercept_win_r);
        assert!(config.intercept_win_a);
        assert!(config.block_win_key_in_fullscreen);
        assert!(config.alt_tab_3d_enabled);
        assert!(config.global_shortcuts_enabled);
        assert_eq!(config.spotlight_hotkey, SpotlightHotkey::AltSpace);
        assert_eq!(config.dock_height, 52.0);
    }

    #[test]
    fn keyboard_shortcut_preferences_round_trip() {
        let config = AppConfig {
            intercept_win_key: false,
            intercept_win_r: false,
            intercept_win_a: false,
            block_win_key_in_fullscreen: false,
            alt_tab_3d_enabled: false,
            global_shortcuts_enabled: false,
            spotlight_hotkey: SpotlightHotkey::CtrlSpace,
            ..AppConfig::default()
        };

        let json = serde_json::to_value(config).unwrap();
        assert_eq!(json["spotlight_hotkey"], "ctrl_space");
        assert_eq!(json["block_win_key_in_fullscreen"], false);
        assert_eq!(json["alt_tab_3d_enabled"], false);
        let restored: AppConfig = serde_json::from_value(json).unwrap();

        assert!(!restored.intercept_win_key);
        assert!(!restored.intercept_win_r);
        assert!(!restored.intercept_win_a);
        assert!(!restored.block_win_key_in_fullscreen);
        assert!(!restored.alt_tab_3d_enabled);
        assert!(!restored.global_shortcuts_enabled);
        assert_eq!(restored.spotlight_hotkey, SpotlightHotkey::CtrlSpace);
    }

    #[test]
    fn alt_tab_3d_customization_defaults_round_trip_and_clamps() {
        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":50}"#).unwrap();
        assert_eq!(legacy.alt_tab_3d_card_scale, 1.0);
        assert_eq!(legacy.alt_tab_3d_tilt_deg, 24.0);
        assert_eq!(legacy.alt_tab_3d_backdrop_dim, 0.45);
        assert!(legacy.alt_tab_3d_reflections);

        let custom = AppConfig {
            alt_tab_3d_card_scale: 1.18,
            alt_tab_3d_tilt_deg: 24.0,
            alt_tab_3d_backdrop_dim: 0.25,
            alt_tab_3d_reflections: false,
            ..AppConfig::default()
        };
        let json = serde_json::to_value(&custom).unwrap();
        let restored: AppConfig = serde_json::from_value(json).unwrap();
        assert!((restored.alt_tab_3d_card_scale - 1.18).abs() < 1e-5);
        assert!((restored.alt_tab_3d_tilt_deg - 24.0).abs() < 1e-5);
        assert!((restored.alt_tab_3d_backdrop_dim - 0.25).abs() < 1e-5);
        assert!(!restored.alt_tab_3d_reflections);

        let extreme = AppConfig {
            alt_tab_3d_card_scale: 5.0,
            alt_tab_3d_tilt_deg: -15.0,
            alt_tab_3d_backdrop_dim: f32::NAN,
            ..AppConfig::default()
        }
        .clamped();
        assert_eq!(extreme.alt_tab_3d_card_scale, 1.25);
        assert_eq!(extreme.alt_tab_3d_tilt_deg, 0.0);
        assert_eq!(extreme.alt_tab_3d_backdrop_dim, 0.45);
    }

    #[test]
    fn widget_placement_defaults_round_trip_and_helpers() {
        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":48}"#).unwrap();
        assert_eq!(legacy.widget_media, WidgetPlacement::Island);
        assert_eq!(legacy.widget_weather, WidgetPlacement::Island);
        assert_eq!(legacy.widget_ai, WidgetPlacement::Island);
        assert_eq!(legacy.widget_timer, WidgetPlacement::Island);
        assert_eq!(legacy.widget_shelf, WidgetPlacement::Island);
        assert_eq!(legacy.widget_awake, WidgetPlacement::Island);
        assert!(legacy.dock_stats_enabled);
        assert!(!legacy.dock_battery_enabled);
        assert!(!legacy.dock_quick_tools_enabled);
        assert!(!legacy.dock_dnd_enabled);

        assert!(WidgetPlacement::Island.on_island());
        assert!(!WidgetPlacement::Island.on_dock());
        assert!(!WidgetPlacement::Dock.on_island());
        assert!(WidgetPlacement::Dock.on_dock());
        assert!(WidgetPlacement::Both.on_island());
        assert!(WidgetPlacement::Both.on_dock());
        assert!(!WidgetPlacement::Off.on_island());
        assert!(!WidgetPlacement::Off.on_dock());

        let custom = AppConfig {
            widget_media: WidgetPlacement::Both,
            widget_weather: WidgetPlacement::Dock,
            widget_ai: WidgetPlacement::Both,
            widget_timer: WidgetPlacement::Dock,
            widget_shelf: WidgetPlacement::Both,
            widget_awake: WidgetPlacement::Dock,
            dock_stats_enabled: false,
            dock_battery_enabled: true,
            dock_quick_tools_enabled: true,
            dock_dnd_enabled: true,
            ..AppConfig::default()
        };
        let json = serde_json::to_value(&custom).unwrap();
        assert_eq!(json["widget_media"], "both");
        assert_eq!(json["widget_weather"], "dock");
        assert_eq!(json["widget_ai"], "both");
        assert_eq!(json["widget_timer"], "dock");
        assert_eq!(json["widget_shelf"], "both");
        assert_eq!(json["widget_awake"], "dock");
        assert_eq!(json["dock_stats_enabled"], false);
        assert_eq!(json["dock_battery_enabled"], true);
        assert_eq!(json["dock_quick_tools_enabled"], true);
        assert_eq!(json["dock_dnd_enabled"], true);
        let restored: AppConfig = serde_json::from_value(json).unwrap();
        assert_eq!(restored.widget_media, WidgetPlacement::Both);
        assert_eq!(restored.widget_weather, WidgetPlacement::Dock);
        assert_eq!(restored.widget_ai, WidgetPlacement::Both);
        assert_eq!(restored.widget_timer, WidgetPlacement::Dock);
        assert_eq!(restored.widget_shelf, WidgetPlacement::Both);
        assert_eq!(restored.widget_awake, WidgetPlacement::Dock);
        assert!(!restored.dock_stats_enabled);
        assert!(restored.dock_battery_enabled);
        assert!(restored.dock_quick_tools_enabled);
        assert!(restored.dock_dnd_enabled);
    }

    #[test]
    fn legacy_json_defaults_liquid_lens_and_update_checks_on() {
        let config: AppConfig =
            serde_json::from_str(r#"{"magnification_enabled":false,"icon_wiggle_enabled":false}"#)
                .unwrap();

        assert!(config.liquid_lens_enabled);
        assert!(config.auto_check_updates);
        assert!(!config.magnification_enabled);

        let disabled: AppConfig =
            serde_json::from_str(r#"{"liquid_lens_enabled":false}"#).unwrap();
        assert!(!disabled.liquid_lens_enabled);
    }

    #[test]
    fn dynamic_island_scale_defaults_to_one() {
        assert_eq!(AppConfig::default().dynamic_island_scale, 1.0);
    }

    #[test]
    fn legacy_json_defaults_dynamic_island_scale_to_one() {
        let config: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();

        assert_eq!(config.dynamic_island_scale, 1.0);
        assert_eq!(config.dock_height, 52.0);
    }

    #[test]
    fn island_hover_hide_delay_defaults_round_trips_and_clamps() {
        assert_eq!(AppConfig::default().island_hover_hide_delay_ms, 450);

        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        assert_eq!(legacy.island_hover_hide_delay_ms, 450);

        for val in [0_u32, 650, 1500] {
            let cfg = AppConfig {
                island_hover_hide_delay_ms: val,
                ..AppConfig::default()
            };
            let json = serde_json::to_value(&cfg).unwrap();
            assert_eq!(json["island_hover_hide_delay_ms"], val);
            let restored: AppConfig = serde_json::from_value(json).unwrap();
            assert_eq!(restored.island_hover_hide_delay_ms, val);
            assert_eq!(restored.clamped().island_hover_hide_delay_ms, val);
        }

        let over = AppConfig {
            island_hover_hide_delay_ms: 5000,
            ..AppConfig::default()
        };
        assert_eq!(over.clamped().island_hover_hide_delay_ms, 1500);
    }

    #[test]
    fn island_notifications_and_native_toast_suppression_default_on() {
        let config = AppConfig::default();

        assert!(config.island_notifications_enabled);
        assert!(config.island_suppress_native_toasts);
    }

    #[test]
    fn legacy_json_defaults_notification_settings_on() {
        let config: AppConfig =
            serde_json::from_str(r#"{"dynamic_island_enabled":false}"#).unwrap();

        assert!(config.island_notifications_enabled);
        assert!(config.island_suppress_native_toasts);
        assert!(!config.dynamic_island_enabled);
    }

    #[test]
    fn dock_follow_and_badges_default_on_legacy_load_and_reset_and_round_trip() {
        let mut config: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        assert!(!config.dock_follow_cursor);
        assert!(config.dock_badges_enabled);

        config.dock_follow_cursor = true;
        config.dock_badges_enabled = false;
        let json = serde_json::to_value(config).unwrap();
        let restored: AppConfig = serde_json::from_value(json).unwrap();
        assert!(restored.dock_follow_cursor);
        assert!(!restored.dock_badges_enabled);

        // SettingsAction::ResetDefaults replaces the entire config with this value.
        let defaults = AppConfig::default();
        assert!(!defaults.dock_follow_cursor);
        assert!(defaults.dock_badges_enabled);
    }

    #[test]
    fn display_brightness_sync_defaults_off_and_round_trips_enabled() {
        assert!(!AppConfig::default().sync_display_brightness);
        let mut config: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        assert!(!config.sync_display_brightness);

        config.sync_display_brightness = true;
        let json = serde_json::to_value(config).unwrap();
        assert_eq!(json["sync_display_brightness"], true);
        let restored: AppConfig = serde_json::from_value(json).unwrap();
        assert!(restored.sync_display_brightness);
    }

    #[test]
    fn dnd_enabled_defaults_false_on_legacy_json_and_round_trips_true() {
        assert!(!AppConfig::default().dnd_enabled);

        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        assert!(!legacy.dnd_enabled);

        let enabled = AppConfig {
            dnd_enabled: true,
            ..AppConfig::default()
        };
        let json = serde_json::to_value(enabled).unwrap();
        assert_eq!(json["dnd_enabled"], true);
        let restored: AppConfig = serde_json::from_value(json).unwrap();
        assert!(restored.dnd_enabled);
    }

    #[test]
    fn clamped_config_limits_layout_values_and_defaults_non_finite_values() {
        let defaults = AppConfig::default();
        for (input, expected) in [
            (-100.0, [38.0, 6.0, 0.0, 0.35, 1.10, 0.45, 0.80]),
            (100.0, [64.0, 22.0, 24.0, 0.95, 1.80, 0.95, 1.25]),
            (f32::NAN, layout_values(&defaults)),
            (f32::INFINITY, layout_values(&defaults)),
            (f32::NEG_INFINITY, layout_values(&defaults)),
        ] {
            let original = AppConfig {
                dock_height: input,
                dock_corner_radius: input,
                dock_bottom_gap: input,
                dock_opacity: input,
                magnification_max_scale: input,
                dynamic_island_opacity: input,
                dynamic_island_scale: input,
                ..defaults.clone()
            };

            assert_eq!(
                layout_values(&original.clamped()),
                expected,
                "input {input}"
            );
        }
    }

    #[test]
    fn load_from_paths_flags_first_run_once_and_persists_config() {
        let dir = std::env::temp_dir().join(format!(
            "chalzdock_cfg_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let primary = dir.join("config.json");

        let (_cfg1, first_run_1) = AppConfig::load_from_paths(&primary, None);
        assert!(first_run_1);
        assert!(primary.is_file());

        let (_cfg2, first_run_2) = AppConfig::load_from_paths(&primary, None);
        assert!(!first_run_2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_json_defaults_theme_and_glass_tint() {
        let config: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();

        assert_eq!(config.theme, ThemePreset::SmokedObsidian);
        assert_eq!(config.glass_tint, 1.0);
        assert_eq!(config.glass_refraction, 1.0);
        assert_eq!(config.glass_dispersion, 0.45);
        assert_eq!(config.glass_frost, 0.35);
        assert!(!config.glass_live_refraction);
        assert!(!config.is_liquid_glass());
    }

    #[test]
    fn theme_preset_serde_round_trip() {
        for (preset, expected_str) in [
            (ThemePreset::SmokedObsidian, "smoked_obsidian"),
            (ThemePreset::LiquidGlass, "liquid_glass"),
        ] {
            let config = AppConfig {
                theme: preset,
                glass_tint: 1.15,
                glass_refraction: 1.45,
                glass_dispersion: 0.80,
                glass_frost: 0.62,
                glass_live_refraction: true,
                ..AppConfig::default()
            };
            let json = serde_json::to_value(config).unwrap();
            assert_eq!(json["theme"], expected_str);
            let restored: AppConfig = serde_json::from_value(json).unwrap();
            assert_eq!(restored.theme, preset);
            assert!((restored.glass_tint - 1.15).abs() < 1e-6);
            assert!((restored.glass_refraction - 1.45).abs() < 1e-6);
            assert!((restored.glass_dispersion - 0.80).abs() < 1e-6);
            assert!((restored.glass_frost - 0.62).abs() < 1e-6);
            assert!(restored.glass_live_refraction);
            assert_eq!(restored.is_liquid_glass(), preset == ThemePreset::LiquidGlass);
        }
    }

    #[test]
    fn glass_tint_clamping_limits_and_non_finite_defaults() {
        let low = AppConfig {
            glass_tint: 0.10,
            glass_refraction: -1.0,
            glass_dispersion: -0.5,
            glass_frost: -0.2,
            ..AppConfig::default()
        }
        .clamped();
        assert_eq!(low.glass_tint, 0.50);
        assert_eq!(low.glass_refraction, 0.0);
        assert_eq!(low.glass_dispersion, 0.0);
        assert_eq!(low.glass_frost, 0.0);

        let high = AppConfig {
            glass_tint: 2.50,
            glass_refraction: 9.0,
            glass_dispersion: 5.0,
            glass_frost: 3.0,
            ..AppConfig::default()
        }
        .clamped();
        assert_eq!(high.glass_tint, 1.35);
        assert_eq!(high.glass_refraction, 2.0);
        assert_eq!(high.glass_dispersion, 1.5);
        assert_eq!(high.glass_frost, 1.0);

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let fixed = AppConfig {
                glass_tint: bad,
                glass_refraction: bad,
                glass_dispersion: bad,
                glass_frost: bad,
                ..AppConfig::default()
            }
            .clamped();
            assert_eq!(fixed.glass_tint, 1.0);
            assert_eq!(fixed.glass_refraction, 1.0);
            assert_eq!(fixed.glass_dispersion, 0.45);
            assert_eq!(fixed.glass_frost, 0.35);
        }
    }

    #[test]
    fn select_theme_and_reset_theme_glass_update_expected_fields() {
        let mut cfg = AppConfig {
            dock_opacity: 0.50,
            dynamic_island_opacity: 0.55,
            glass_tint: 1.30,
            glass_refraction: 1.75,
            glass_dispersion: 1.10,
            glass_frost: 0.85,
            glass_live_refraction: false,
            ..AppConfig::default()
        };

        cfg.select_theme(ThemePreset::LiquidGlass);
        assert_eq!(cfg.theme, ThemePreset::LiquidGlass);
        assert!(cfg.is_liquid_glass());
        assert_eq!(cfg.glass_tint, 1.0);
        assert!(!cfg.acrylic_backdrop);

        cfg.glass_tint = 0.72;
        cfg.glass_refraction = 0.30;
        cfg.glass_dispersion = 1.25;
        cfg.glass_frost = 0.90;
        cfg.glass_live_refraction = true;
        cfg.dock_opacity = 0.45;
        cfg.dynamic_island_opacity = 0.60;
        cfg.acrylic_backdrop = true;
        cfg.reset_theme_glass();
        assert_eq!(cfg.theme, ThemePreset::LiquidGlass);
        assert_eq!(cfg.glass_tint, 1.0);
        assert_eq!(cfg.glass_refraction, 1.0);
        assert_eq!(cfg.glass_dispersion, 0.45);
        assert_eq!(cfg.glass_frost, 0.35);
        assert!(!cfg.glass_live_refraction);
        assert_eq!(cfg.dock_opacity, 0.76);
        assert_eq!(cfg.dynamic_island_opacity, 0.84);
        assert!(!cfg.acrylic_backdrop);

        cfg.select_theme(ThemePreset::SmokedObsidian);
        assert_eq!(cfg.theme, ThemePreset::SmokedObsidian);
        assert!(!cfg.is_liquid_glass());
        assert_eq!(cfg.glass_tint, 1.0);
        assert!(!cfg.acrylic_backdrop);
        assert!(!cfg.glass_live_refraction);

        cfg.acrylic_backdrop = true;
        cfg.glass_tint = 1.25;
        cfg.glass_refraction = 1.80;
        cfg.glass_dispersion = 0.95;
        cfg.glass_frost = 0.15;
        cfg.glass_live_refraction = true;
        cfg.reset_theme_glass();
        assert_eq!(cfg.glass_tint, 1.0);
        assert_eq!(cfg.glass_refraction, 1.0);
        assert_eq!(cfg.glass_dispersion, 0.45);
        assert_eq!(cfg.glass_frost, 0.35);
        assert!(!cfg.glass_live_refraction);
        assert!(!cfg.acrylic_backdrop);
    }

    #[test]
    fn legacy_json_defaults_dock_position_to_bottom() {
        let config: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();

        assert_eq!(config.dock_position, DockPosition::Bottom);
        assert!(!config.dock_position.is_vertical());
        assert!(!config.dock_position.is_top());
    }

    #[test]
    fn dock_position_serde_round_trip_and_helpers() {
        for (pos, expected_str, is_vert, is_top) in [
            (DockPosition::Bottom, "bottom", false, false),
            (DockPosition::Left, "left", true, false),
            (DockPosition::Right, "right", true, false),
            (DockPosition::Top, "top", false, true),
        ] {
            let config = AppConfig {
                dock_position: pos,
                ..AppConfig::default()
            };
            let json = serde_json::to_value(config).unwrap();
            assert_eq!(json["dock_position"], expected_str);
            let restored: AppConfig = serde_json::from_value(json).unwrap();
            assert_eq!(restored.dock_position, pos);
            assert_eq!(restored.dock_position.is_vertical(), is_vert);
            assert_eq!(restored.dock_position.is_top(), is_top);
        }
    }

    #[test]
    fn launch_anim_preview_weather_and_stacks_defaults_and_legacy_json() {
        let defaults = AppConfig::default();
        assert!(defaults.launch_animation_enabled);
        assert!(defaults.window_preview_enabled);
        assert!(defaults.weather_location.is_none());
        assert!(defaults.dock_stacks.len() <= MAX_DOCK_STACKS);

        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        assert!(legacy.launch_animation_enabled);
        assert!(legacy.window_preview_enabled);
        assert!(legacy.weather_location.is_none());
        assert_eq!(legacy.dock_stacks, default_dock_stacks());
    }

    #[test]
    fn stack_icon_resolves_folder_aliases() {
        for (icon, aliases) in [
            (StackIcon::Downloads, &["downloads", "download"][..]),
            (StackIcon::Documents, &["documents", "document", "docs"]),
            (
                StackIcon::Pictures,
                &["pictures", "picture", "photos", "images", "screenshots"],
            ),
            (StackIcon::Music, &["music", "audio", "songs"]),
            (
                StackIcon::Videos,
                &["videos", "video", "movies", "recordings", "clips"],
            ),
            (StackIcon::Desktop, &["desktop"]),
            (
                StackIcon::Code,
                &[
                    "code",
                    "project",
                    "projects",
                    "dev",
                    "repo",
                    "repos",
                    "github",
                    "workspace",
                    "src",
                    "work",
                ],
            ),
            (StackIcon::Games, &["games", "game", "steam"]),
        ] {
            for alias in aliases {
                let alias = alias.to_ascii_uppercase();
                let path = format!(r"C:\Users\demo\{alias}\");
                assert_eq!(StackIcon::Auto.resolve_for_folder(&alias, ""), icon);
                assert_eq!(StackIcon::Auto.resolve_for_folder("My folder", &path), icon);
            }
        }
        assert_eq!(
            StackIcon::Auto.resolve_for_folder("Photos", "C:/demo/Downloads/"),
            StackIcon::Pictures
        );
        assert_eq!(
            StackIcon::Auto.resolve_for_folder("", "C:/demo/Downloads/"),
            StackIcon::Downloads
        );
        assert_eq!(
            StackIcon::Auto.resolve_for_folder("My folder", r"C:\Downloads\Custom"),
            StackIcon::Folder
        );
        assert_eq!(
            StackIcon::Star.resolve_for_folder("Photos", r"C:\Downloads"),
            StackIcon::Star
        );
    }

    #[test]
    fn stack_icon_cycles_in_display_order() {
        let mut icon = StackIcon::Auto;
        for expected in StackIcon::ALL {
            assert_eq!(icon, expected);
            icon = icon.next();
        }
        assert_eq!(icon, StackIcon::Auto);
    }

    #[test]
    fn stack_icon_matches_keywords_in_folder_names_and_path_leaves() {
        for (name, icon) in [
            ("Screenshots 1", StackIcon::Pictures),
            ("My Projects", StackIcon::Code),
            ("Work Docs", StackIcon::Documents),
            ("Steam Games", StackIcon::Games),
            ("Download Archive", StackIcon::Downloads),
            ("MyAudio", StackIcon::Music),
            ("Screen-Recordings", StackIcon::Videos),
            ("Desktop_Backup", StackIcon::Desktop),
        ] {
            let path = format!(r"C:\Stacks\{name}\");
            assert_eq!(StackIcon::Auto.resolve_for_folder(name, ""), icon);
            assert_eq!(StackIcon::Auto.resolve_for_folder("", &path), icon);
        }
    }

    #[test]
    fn stack_color_cycles_in_display_order() {
        let mut color = StackColor::Auto;
        for expected in StackColor::ALL {
            assert_eq!(color, expected);
            color = color.next();
        }
        assert_eq!(color, StackColor::Auto);
    }

    #[test]
    fn stack_color_resolves_auto_and_preserves_explicit_overrides() {
        for (icon, expected) in [
            (StackIcon::Auto, StackColor::Amber),
            (StackIcon::Folder, StackColor::Amber),
            (StackIcon::Downloads, StackColor::Blue),
            (StackIcon::Documents, StackColor::Cobalt),
            (StackIcon::Code, StackColor::Violet),
            (StackIcon::Pictures, StackColor::Teal),
            (StackIcon::Music, StackColor::Pink),
            (StackIcon::Videos, StackColor::Orange),
            (StackIcon::Desktop, StackColor::Emerald),
            (StackIcon::Games, StackColor::Purple),
            (StackIcon::Star, StackColor::Gold),
        ] {
            assert_eq!(StackColor::Auto.resolve_for_icon(icon), expected);
            assert_eq!(
                StackColor::Graphite.resolve_for_icon(icon),
                StackColor::Graphite
            );
        }
        assert_eq!(
            StackColor::Auto.gradient_rgb(StackIcon::Downloads),
            ((0.22, 0.58, 1.00), (0.09, 0.36, 0.90))
        );
        assert_eq!(
            StackColor::Auto.accent_rgb(StackIcon::Pictures),
            (0.14, 0.82, 0.85)
        );
    }

    #[test]
    fn legacy_stack_json_defaults_to_auto_with_no_custom_icon() {
        let config: AppConfig = serde_json::from_str(
            r#"{"dock_stacks":[{"id":"stack:docs","name":"Docs","path":"C:/Documents"}]}"#,
        )
        .unwrap();

        assert_eq!(config.dock_stacks[0].icon, StackIcon::Auto);
        assert_eq!(config.dock_stacks[0].color, StackColor::Auto);
        assert_eq!(config.dock_stacks[0].custom_icon_path, None);
        assert!(config.intercept_win_a);
        assert!(config.global_shortcuts_enabled);
    }

    #[test]
    fn weather_location_and_dock_stacks_round_trip_and_clamp() {
        let loc = SavedWeatherLocation {
            city: "Tokyo".to_string(),
            region: "Tokyo".to_string(),
            country: "Japan".to_string(),
            lat: 35.6762,
            lon: 139.6503,
        };
        let stacks = vec![
            DockStackConfig {
                id: "stack:downloads".to_string(),
                name: "Downloads".to_string(),
                path: r"C:\Users\demo\Downloads".to_string(),
                icon: StackIcon::Downloads,
                color: StackColor::Pink,
                custom_icon_path: Some(r"C:\Icons\downloads.ico".to_string()),
            },
            DockStackConfig {
                id: "stack:docs".to_string(),
                name: "Documents".to_string(),
                path: r"C:\Users\demo\Documents".to_string(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            },
        ];
        let cfg = AppConfig {
            launch_animation_enabled: false,
            window_preview_enabled: false,
            weather_location: Some(loc.clone()),
            dock_stacks: stacks.clone(),
            ..AppConfig::default()
        };

        let json = serde_json::to_string(&cfg).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap()["dock_stacks"][0]["icon"],
            "downloads"
        );
        let restored: AppConfig = serde_json::from_str(&json).unwrap();
        assert!(!restored.launch_animation_enabled);
        assert!(!restored.window_preview_enabled);
        assert_eq!(restored.weather_location, Some(loc));
        assert_eq!(restored.dock_stacks, stacks);

        // Clamp drops empty paths and caps dock_stacks at MAX_DOCK_STACKS (4)
        let overcrowded = AppConfig {
            dock_stacks: ["   ", r"C:\1", r"C:\2", r"C:\3", r"C:\4", r"C:\5"]
                .into_iter()
                .enumerate()
                .map(|(index, path)| DockStackConfig {
                    id: format!("s{index}"),
                    name: format!("Stack {index}"),
                    path: path.into(),
                    icon: StackIcon::Auto,
                    color: StackColor::Auto,
                    custom_icon_path: Some(" \t ".into()),
                })
                .collect(),
            ..AppConfig::default()
        }
        .clamped();
        assert_eq!(overcrowded.dock_stacks.len(), MAX_DOCK_STACKS);
        assert_eq!(overcrowded.dock_stacks[0].id, "s1");
        assert_eq!(overcrowded.dock_stacks[3].id, "s4");
        assert_eq!(overcrowded.dock_stacks[0].custom_icon_path, None);
        assert_eq!(restored.clamped().dock_stacks, stacks);
    }

    #[test]
    fn island_visibility_mode_defaults_round_trip_and_legacy_json() {
        assert_eq!(
            AppConfig::default().island_visibility_mode,
            IslandVisibilityMode::FollowDock
        );

        let labels: Vec<&str> = IslandVisibilityMode::ALL
            .into_iter()
            .map(IslandVisibilityMode::label)
            .collect();
        assert_eq!(labels, vec!["Follow Dock", "Always", "Auto-Hide", "Activity"]);

        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":50}"#).unwrap();
        assert_eq!(legacy.island_visibility_mode, IslandVisibilityMode::FollowDock);

        let expected_wire = [
            (IslandVisibilityMode::FollowDock, "follow_dock"),
            (IslandVisibilityMode::AlwaysVisible, "always_visible"),
            (IslandVisibilityMode::AutoHide, "auto_hide"),
            (IslandVisibilityMode::ActivityOnly, "activity_only"),
        ];
        for (mode, wire) in expected_wire {
            let cfg = AppConfig {
                island_visibility_mode: mode,
                ..AppConfig::default()
            };
            let json = serde_json::to_value(&cfg).unwrap();
            assert_eq!(json["island_visibility_mode"], wire);
            let restored: AppConfig = serde_json::from_value(json).unwrap();
            assert_eq!(restored.island_visibility_mode, mode);
        }
    }

    #[test]
    fn dock_click_expose_defaults_true_on_legacy_json_and_round_trips() {
        assert!(AppConfig::default().dock_click_expose_enabled);

        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":52}"#).unwrap();
        assert!(legacy.dock_click_expose_enabled);

        for enabled in [false, true] {
            let cfg = AppConfig {
                dock_click_expose_enabled: enabled,
                ..AppConfig::default()
            };
            let json = serde_json::to_value(&cfg).unwrap();
            assert_eq!(json["dock_click_expose_enabled"], enabled);
            let restored: AppConfig = serde_json::from_value(json).unwrap();
            assert_eq!(restored.dock_click_expose_enabled, enabled);
        }
    }

    #[test]
    fn dock_elements_and_island_modules_default_true_on_legacy_json_and_round_trip() {
        let legacy: AppConfig = serde_json::from_str(r#"{"dock_height":48}"#).unwrap();
        assert!(legacy.dock_start_enabled);
        assert!(legacy.dock_search_enabled);
        assert!(legacy.dock_audio_enabled);
        assert!(legacy.dock_clock_enabled);
        assert!(legacy.dock_tray_enabled);
        assert!(legacy.dock_recycle_bin_enabled);
        assert!(legacy.island_mod_stats);
        assert!(legacy.island_mod_screentime);
        assert!(legacy.island_mod_converter);
        assert!(legacy.island_mod_alerts);
        assert!(legacy.island_mod_search);
        assert!(legacy.island_mod_ticker);
        assert!(legacy.island_mod_battery);
        assert!(legacy.start_pinned_apps.is_empty());
        assert!(legacy.start_unpinned_apps.is_empty());

        let custom = AppConfig {
            dock_start_enabled: false,
            dock_search_enabled: false,
            dock_audio_enabled: false,
            dock_clock_enabled: false,
            dock_tray_enabled: false,
            dock_recycle_bin_enabled: false,
            island_mod_stats: false,
            island_mod_screentime: false,
            island_mod_converter: false,
            island_mod_alerts: false,
            island_mod_search: false,
            island_mod_ticker: false,
            island_mod_battery: false,
            start_pinned_apps: vec![StartPinnedApp {
                id: "notepad".into(),
                name: "Notepad".into(),
                target: r"C:\Windows\notepad.exe".into(),
            }],
            start_unpinned_apps: vec!["edge".into()],
            ..AppConfig::default()
        };
        let json = serde_json::to_value(&custom).unwrap();
        let restored: AppConfig = serde_json::from_value(json).unwrap();
        assert!(!restored.dock_start_enabled);
        assert!(!restored.dock_search_enabled);
        assert!(!restored.dock_audio_enabled);
        assert!(!restored.dock_clock_enabled);
        assert!(!restored.dock_tray_enabled);
        assert!(!restored.dock_recycle_bin_enabled);
        assert!(!restored.island_mod_stats);
        assert!(!restored.island_mod_screentime);
        assert!(!restored.island_mod_converter);
        assert!(!restored.island_mod_alerts);
        assert!(!restored.island_mod_search);
        assert!(!restored.island_mod_ticker);
        assert!(!restored.island_mod_battery);
        assert_eq!(restored.start_pinned_apps, custom.start_pinned_apps);
        assert_eq!(restored.start_unpinned_apps, custom.start_unpinned_apps);
    }

    #[test]
    fn try_save_to_preserves_existing_config_on_unwritable_temp_path() {
        let root = std::env::temp_dir().join(format!(
            "chalzdock_cfg_save_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        // Valid save writes atomically and round-trips cleanly
        let good_path = root.join("config.json");
        let original = AppConfig {
            dock_height: 54.0,
            ..AppConfig::default()
        };
        original.try_save_to(&good_path).unwrap();
        let before_raw = std::fs::read_to_string(&good_path).unwrap();
        assert!(before_raw.contains("54.0"));

        // Target path pointing at an existing directory fails cleanly with Err
        let dir_as_file = root.join("blocked_dir");
        std::fs::create_dir_all(&dir_as_file).unwrap();
        let mutated = AppConfig {
            dock_height: 60.0,
            ..AppConfig::default()
        };
        assert!(mutated.try_save_to(&dir_as_file).is_err());

        // File-as-parent path (cannot create parent directory) also fails with Err
        let blocker_file = root.join("not_a_dir");
        std::fs::write(&blocker_file, b"lock").unwrap();
        let impossible_child = blocker_file.join("config.json");
        assert!(mutated.try_save_to(&impossible_child).is_err());

        // Previous good config file remains untouched and readable
        let after_raw = std::fs::read_to_string(&good_path).unwrap();
        assert_eq!(after_raw, before_raw);

        let _ = std::fs::remove_dir_all(&root);
    }

    fn layout_values(config: &AppConfig) -> [f32; 7] {
        [
            config.dock_height,
            config.dock_corner_radius,
            config.dock_bottom_gap,
            config.dock_opacity,
            config.magnification_max_scale,
            config.dynamic_island_opacity,
            config.dynamic_island_scale,
        ]
    }
}
