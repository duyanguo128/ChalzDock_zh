mod ai_view;
mod battery_view;
mod converter_view;
mod qr_view;
mod screentime_view;
mod stats_view;
mod ticker_view;
mod weather_view;

pub(crate) mod custom_pages;
use crate::sys::stock::KlinePeriod;
pub use converter_view::{DropRoute, DropZone};

use crate::ai::analytics::{AiActivityRange, ProviderAnalyticsSnapshot};
use crate::ai::oauth::{start_sign_in, AuthToastEvent};
use crate::ai::quota::AiQuotaManager;
use crate::ai::store::{AccountSlot, AiAccountStore, AiProvider, DEFAULT_SLOT_ID};
use crate::config::{
    AppConfig, IslandVisibilityMode, TickerAccent, TickerFont, TickerIcon, TickerMotion,
    WidgetPlacement,
};
use crate::gfx::dcomp::{
    point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext, GlassButtonStyle,
    SurfaceRole, TextAlign,
};
use crate::gfx::spring::Spring;
use crate::shell::windows::launch_target;
use crate::sys::audio::{AudioDeviceInfo, AudioState, MicUsageState};
use crate::sys::converter::{
    heic_encoder_available, ConvertBatchRequest, ConvertBatchSnapshot, ConvertFormat,
    ConvertSizePreset, FileConverter,
};
use crate::sys::media::MediaSnapshot;
use crate::sys::notifications::SystemNotification;
use crate::sys::power::{
    BatteryDetails, BatteryHealth, BatteryHistory7d, ConnectedBatteryDevice, PowerEvent,
};
use crate::sys::qr_transfer::{QrMode, QrSessionState, QrSnapshot, MAX_QR_SEND_FILES};
use crate::sys::screentime::{ScreenTimeRange, ScreenTimeViewData};
use crate::sys::shelf::{ShelfItem, ShelfKind, ShelfStore, MAX_SHELF_ITEMS};
use crate::sys::stats::SystemSnapshot;
use crate::sys::updater::UpdateStatus;
pub use crate::sys::weather::{WeatherLocation, WeatherSearchState};
use crate::sys::weather::{format_temp, WeatherKind, WeatherSnapshot};
use ai_view::{format_hub_ai_subtitle, provider_tab_label, AI_EXPANDED_H};
use battery_view::{format_hub_battery_subtitle, BATTERY_EXPANDED_H};
use converter_view::{
    drop_zone_for_cursor, quality_pct_from_x, resolve_drop_route_at_point, ConverterUiState,
    CONVERTER_EXPANDED_H, DRAG_OVERLAY_H, DRAG_OVERLAY_W,
};
use qr_view::{format_qr_countdown, QrUiState, QR_EXPANDED_H};
use screentime_view::{
    format_duration_short, format_hub_screentime_subtitle, MostUsedMode, ScreenTimeIconCache,
    SCREENTIME_EXPANDED_H, SCREENTIME_VISIBLE_APPS,
};
use stats_view::{StatsMetric, STATS_EXPANDED_H};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use ticker_view::{
    format_ticker_countdown, ticker_idle_pill_target_size, TickerFonts, TickerUiState,
    TICKER_EXPANDED_H,
};
use weather_view::WEATHER_EXPANDED_H;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1Factory1};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

pub const ISLAND_HOST_W: u32 = 680;
pub const ISLAND_HOST_H: u32 = 460;

const IDLE_PILL_H: f32 = 30.0;
const IDLE_PILL_TOP_Y: f32 = TOP_MARGIN;
const COMPACT_W: f32 = 308.0;
const COMPACT_H: f32 = 46.0;
const EXPANDED_W: f32 = 436.0;
const HUB_W: f32 = 600.0;
const DETAIL_W: f32 = 660.0;

const DETAIL_HEADER_TOP: f32 = 10.0;
const DETAIL_HEADER_H: f32 = 32.0;
const CONTENT_TOP_OFFSET: f32 = 50.0;

const HUB_EXPANDED_H: f32 = 306.0;
const MEDIA_EXPANDED_H: f32 = 428.0;
const NOTIF_EXPANDED_H: f32 = 348.0;
const SEARCH_EXPANDED_H: f32 = 214.0;
const SHELF_EXPANDED_H: f32 = 324.0;
const TIMER_EXPANDED_H: f32 = 232.0;

const MAX_NOTIF_HISTORY: usize = 25;
const NOTIF_ROW_H: f32 = 62.0;
const NOTIF_ROW_GAP: f32 = 6.0;

const WEB_SEARCH_MAX_QUERY_CHARS: usize = 120;
const MAX_RECENT_WEB_SEARCHES: usize = 4;

const ISLAND_SHELF_VISIBLE_MAX: usize = 8;
const SHELF_VISIBLE_ROWS: usize = 5;
const SHELF_ROW_H: f32 = 40.0;
const SHELF_ROW_GAP: f32 = 5.0;

const WEATHER_SEARCH_MAX_QUERY_CHARS: usize = 48;
const SEARCH_CARET_BLINK_MS: u128 = 530;
const WEATHER_SEARCH_ROW_H: f32 = 36.0;
const WEATHER_SEARCH_ROW_GAP: f32 = 4.0;

const VK_BACK: u32 = 0x08;
const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;
const VK_UP: u32 = 0x26;
const VK_DOWN: u32 = 0x28;

const TOAST_W: f32 = 348.0;
const TOAST_H: f32 = 52.0;
const TOAST_NOTIF_W: f32 = 372.0;
const TOAST_NOTIF_H: f32 = 58.0;
const TOP_MARGIN: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IslandPage {
    Hub,
    Media,
    Notifications,
    Search,
    Shelf,
    Weather,
    Ai,
    Timer,
    Stats,
    Converter,
    ScreenTime,
    Ticker,
    Battery,
    QrTransfer,
    Memo,
    Stock,
}

impl IslandPage {
    pub const ALL: [IslandPage; 16] = [
        IslandPage::Hub,
        IslandPage::Media,
        IslandPage::Notifications,
        IslandPage::Search,
        IslandPage::Shelf,
        IslandPage::Weather,
        IslandPage::Ai,
        IslandPage::Timer,
        IslandPage::Stats,
        IslandPage::Converter,
        IslandPage::ScreenTime,
        IslandPage::Ticker,
        IslandPage::Battery,
        IslandPage::QrTransfer,
        IslandPage::Memo,
        IslandPage::Stock,
    ];

    pub const HUB_INDEX: usize = 0;
    pub const SHELF_INDEX: usize = 4;

    pub fn title(self) -> &'static str {
        match self {
            Self::Hub => "ChalzDock",
            Self::Media => "Media",
            Self::Notifications => "Alerts",
            Self::Search => "Search",
            Self::Shelf => "Shelf",
            Self::Weather => "Weather",
            Self::Ai => "AI",
            Self::Timer => "Timer",
            Self::Stats => "Stats",
            Self::Converter => "Convert",
            Self::ScreenTime => "Screen Time",
            Self::Ticker => "Ticker",
            Self::Battery => "Battery",
            Self::QrTransfer => "QR Drop",
            Self::Memo => "Memo",
            Self::Stock => "Stock",
        }
    }
}

pub fn page_index_of(page: IslandPage) -> usize {
    IslandPage::ALL
        .iter()
        .position(|&p| p == page)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockKeyKind {
    CapsLock,
    NumLock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudKind {
    Generic,
    Volume,
    Brightness,
    Power { charging: bool },
    LockKey { kind: LockKeyKind, on: bool },
    Bluetooth { connected: bool },
    ColorPick { r: u8, g: u8, b: u8 },
    Snip,
    Dnd { on: bool },
    Ocr,
    Awake { active: bool },
    Mic { muted: bool },
    Notification,
}

#[derive(Debug, Clone)]
pub struct IslandToast {
    pub title: String,
    pub subtitle: String,
    pub progress: Option<f32>,
    pub muted_speaker: bool,
    pub hud_kind: HudKind,
    pub app_name: Option<String>,
    pub is_update_notif: bool,
    pub accent: (f32, f32, f32),
    pub expires_at: Instant,
}

impl IslandToast {
    pub fn is_notification(&self) -> bool {
        matches!(self.hud_kind, HudKind::Notification)
    }

    #[allow(dead_code)]
    pub fn is_volume(&self) -> bool {
        matches!(self.hud_kind, HudKind::Volume)
    }

    #[allow(dead_code)]
    pub fn is_power(&self) -> bool {
        matches!(self.hud_kind, HudKind::Power { .. })
    }

    #[allow(dead_code)]
    pub fn is_charging(&self) -> bool {
        matches!(self.hud_kind, HudKind::Power { charging: true })
    }
}

fn build_volume_toast(audio: AudioState, now: Instant) -> IslandToast {
    let pct = audio.volume.clamp(0.0, 1.0);
    IslandToast {
        title: if audio.muted { "Sound Muted" } else { "Volume" }.into(),
        subtitle: if audio.muted {
            "Output silenced"
        } else {
            "System audio"
        }
        .into(),
        progress: Some(if audio.muted { 0.0 } else { pct }),
        muted_speaker: audio.muted || pct <= 0.005,
        hud_kind: HudKind::Volume,
        app_name: None,
        is_update_notif: false,
        accent: if audio.muted {
            (0.94, 0.27, 0.27)
        } else {
            (0.96, 0.97, 0.99)
        },
        expires_at: now + Duration::from_millis(1800),
    }
}

fn build_brightness_toast(percent: u8, now: Instant) -> IslandToast {
    let pct = percent.min(100);
    IslandToast {
        title: "Brightness".into(),
        subtitle: format!("{pct}%"),
        progress: Some((pct as f32 / 100.0).clamp(0.0, 1.0)),
        muted_speaker: false,
        hud_kind: HudKind::Brightness,
        app_name: None,
        is_update_notif: false,
        accent: (0.99, 0.88, 0.48),
        expires_at: now + Duration::from_millis(1800),
    }
}

fn build_lock_key_toast(kind: LockKeyKind, on: bool, now: Instant) -> IslandToast {
    let title = match kind {
        LockKeyKind::CapsLock => "Caps Lock",
        LockKeyKind::NumLock => "Num Lock",
    };
    IslandToast {
        title: title.into(),
        subtitle: if on { "Enabled" } else { "Disabled" }.into(),
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::LockKey { kind, on },
        app_name: None,
        is_update_notif: false,
        accent: if on {
            (0.24, 0.86, 0.56)
        } else {
            (0.68, 0.72, 0.80)
        },
        expires_at: now + Duration::from_millis(1500),
    }
}

fn build_bluetooth_toast(device_name: &str, connected: bool, now: Instant) -> IslandToast {
    let trimmed = device_name.trim();
    let title = if trimmed.is_empty() {
        "Bluetooth".to_string()
    } else {
        trimmed.to_string()
    };
    IslandToast {
        title,
        subtitle: if connected {
            "Connected"
        } else {
            "Disconnected"
        }
        .into(),
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::Bluetooth { connected },
        app_name: None,
        is_update_notif: false,
        accent: if connected {
            (0.15, 0.52, 1.0)
        } else {
            (0.68, 0.72, 0.80)
        },
        expires_at: now + Duration::from_millis(2400),
    }
}

fn build_power_toast(ev: PowerEvent, now: Instant) -> IslandToast {
    let (title, sub, pct, charging, accent) = match ev {
        PowerEvent::PluggedIn(p) if p >= 100 => (
            "Fully Charged".to_string(),
            "Connected to power".to_string(),
            p,
            false,
            (0.24, 0.84, 0.52),
        ),
        PowerEvent::PluggedIn(p) => (
            "Plugged In".to_string(),
            "Power adapter connected".to_string(),
            p,
            false,
            (0.24, 0.84, 0.52),
        ),
        PowerEvent::Unplugged(p) => (
            "On Battery".to_string(),
            "Running on battery".to_string(),
            p,
            false,
            (0.92, 0.94, 0.98),
        ),
        PowerEvent::LowBattery(p) => (
            "Low Battery".to_string(),
            "Connect power soon".to_string(),
            p,
            false,
            (0.95, 0.34, 0.34),
        ),
    };
    IslandToast {
        title,
        subtitle: sub,
        progress: Some((pct.min(100) as f32 / 100.0).clamp(0.0, 1.0)),
        muted_speaker: false,
        hud_kind: HudKind::Power { charging },
        app_name: None,
        is_update_notif: false,
        accent,
        expires_at: now + Duration::from_millis(2800),
    }
}

fn build_generic_toast(title: String, subtitle: String, ms: u64, now: Instant) -> IslandToast {
    IslandToast {
        title,
        subtitle,
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::Generic,
        app_name: None,
        is_update_notif: false,
        accent: (0.94, 0.95, 0.98),
        expires_at: now + Duration::from_millis(ms),
    }
}

/// Lifts dark picked colors so the HUD badge glow stays visible against the obsidian pill.
fn lift_color_accent(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let lum = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
    if lum >= 0.30 {
        (rf, gf, bf)
    } else if rf.max(gf).max(bf) < 0.04 {
        (0.56, 0.60, 0.68)
    } else {
        let boost = (0.30 - lum) / (1.0 - lum).max(0.01);
        (
            (rf + (1.0 - rf) * boost * 0.75).clamp(0.0, 1.0),
            (gf + (1.0 - gf) * boost * 0.75).clamp(0.0, 1.0),
            (bf + (1.0 - bf) * boost * 0.75).clamp(0.0, 1.0),
        )
    }
}

fn build_color_toast(
    r: u8,
    g: u8,
    b: u8,
    hex: &str,
    copied: bool,
    saved_to_shelf: bool,
    now: Instant,
) -> IslandToast {
    let (title, subtitle) = match (copied, saved_to_shelf) {
        (true, true) => (hex.to_string(), "Copied & saved to Shelf".into()),
        (true, false) => (hex.to_string(), "Copied · Shelf full (unpin to save)".into()),
        (false, true) => (hex.to_string(), "Saved to Shelf (Clipboard busy)".into()),
        (false, false) => ("Copy Failed".into(), "Clipboard busy · Shelf full".into()),
    };
    IslandToast {
        title,
        subtitle,
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::ColorPick { r, g, b },
        app_name: None,
        is_update_notif: false,
        accent: lift_color_accent(r, g, b),
        expires_at: now + Duration::from_millis(2200),
    }
}

fn build_snip_toast(
    width: u32,
    height: u32,
    copied: bool,
    saved_to_shelf: bool,
    now: Instant,
) -> IslandToast {
    let (title, subtitle) = match (copied, saved_to_shelf) {
        (true, true) => (
            "Snip Copied".into(),
            format!("{width} × {height} · Saved to Shelf"),
        ),
        (true, false) => (
            "Snip Copied".into(),
            "Copied · Shelf full (unpin to save)".into(),
        ),
        (false, true) => (
            "Snip Saved".into(),
            "Saved to Shelf (Clipboard busy)".into(),
        ),
        (false, false) => ("Snip Not Saved".into(), "Clipboard busy · Shelf full".into()),
    };
    IslandToast {
        title,
        subtitle,
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::Snip,
        app_name: None,
        is_update_notif: false,
        accent: (0.42, 0.76, 1.0),
        expires_at: now + Duration::from_millis(2200),
    }
}

fn build_dnd_toast(on: bool, now: Instant) -> IslandToast {
    IslandToast {
        title: "Do Not Disturb".into(),
        subtitle: if on {
            "Silencing alerts"
        } else {
            "Notifications restored"
        }
        .into(),
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::Dnd { on },
        app_name: None,
        is_update_notif: false,
        accent: if on {
            (0.64, 0.48, 1.0)
        } else {
            (0.72, 0.76, 0.84)
        },
        expires_at: now + Duration::from_millis(1800),
    }
}

fn build_ocr_toast(
    word_count: usize,
    preview: &str,
    copied: bool,
    saved_to_shelf: bool,
    now: Instant,
) -> IslandToast {
    if word_count == 0 {
        return IslandToast {
            title: "No Text Detected".into(),
            subtitle: "Try a clearer selection".into(),
            progress: None,
            muted_speaker: false,
            hud_kind: HudKind::Ocr,
            app_name: None,
            is_update_notif: false,
            accent: (0.72, 0.76, 0.84),
            expires_at: now + Duration::from_millis(1800),
        };
    }
    let trimmed_preview = preview.trim();
    let (title, subtitle) = match (copied, saved_to_shelf) {
        (true, true) => (
            format!("Extracted {word_count} words"),
            if trimmed_preview.is_empty() {
                "Copied & saved to Shelf".into()
            } else {
                trimmed_preview.to_string()
            },
        ),
        (true, false) => (
            format!("Extracted {word_count} words"),
            "Copied · Shelf full (unpin to save)".into(),
        ),
        (false, true) => (
            "Text Saved to Shelf".into(),
            "Saved to Shelf (Clipboard busy)".into(),
        ),
        (false, false) => (
            "Text Copy Failed".into(),
            "Clipboard busy · Shelf full".into(),
        ),
    };
    IslandToast {
        title,
        subtitle,
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::Ocr,
        app_name: None,
        is_update_notif: false,
        accent: (0.46, 0.80, 1.0),
        expires_at: now + Duration::from_millis(2400),
    }
}

fn build_awake_toast(label: &str, active: bool, now: Instant) -> IslandToast {
    let trimmed = label.trim();
    IslandToast {
        title: "Keep Awake".into(),
        subtitle: if active {
            if trimmed.is_empty() {
                "Active".into()
            } else {
                format!("Active · {trimmed}")
            }
        } else {
            "Normal sleep restored".into()
        },
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::Awake { active },
        app_name: None,
        is_update_notif: false,
        accent: if active {
            (0.96, 0.68, 0.18)
        } else {
            (0.72, 0.76, 0.84)
        },
        expires_at: now + Duration::from_millis(1800),
    }
}

fn build_mic_toast(app_name: Option<&str>, muted: bool, now: Instant) -> IslandToast {
    let trimmed = app_name.map(str::trim).unwrap_or("");
    IslandToast {
        title: if muted { "Mic Muted" } else { "Mic Active" }.into(),
        subtitle: match (muted, trimmed.is_empty()) {
            (false, false) => format!("{trimmed} is using your mic"),
            (false, true) => "Microphone in use".into(),
            (true, false) => format!("{trimmed} · Input silenced"),
            (true, true) => "Microphone silenced".into(),
        },
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::Mic { muted },
        app_name: if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        },
        is_update_notif: false,
        accent: if muted {
            (0.95, 0.36, 0.38)
        } else {
            (1.0, 0.48, 0.16)
        },
        expires_at: now + Duration::from_millis(3200),
    }
}

fn apply_hud_toast_state(
    expanded: &mut bool,
    web_search_focused: &mut bool,
    toast_slot: &mut Option<IslandToast>,
    toast_avatar: &mut Option<ID2D1Bitmap1>,
    notif_hover_anchor: &mut Option<Instant>,
    render_dirty: &mut bool,
    toast: IslandToast,
) {
    *expanded = false;
    *web_search_focused = false;
    *toast_avatar = None;
    *notif_hover_anchor = None;
    *toast_slot = Some(toast);
    *render_dirty = true;
}

fn tick_toast_expiry(
    toast: &mut Option<IslandToast>,
    hovering_pill: bool,
    now: Instant,
    hover_anchor: &mut Option<Instant>,
) -> bool {
    let mut expired = false;
    if let Some(ref mut t) = toast {
        sync_notification_hover_pause(t, hovering_pill, now, hover_anchor);
        if now >= t.expires_at {
            expired = true;
        }
    } else {
        *hover_anchor = None;
    }
    expired
}

pub(crate) fn island_has_live_activity(
    media_playing: bool,
    timer_running: bool,
    mic_active: bool,
    drag_in_progress: bool,
) -> bool {
    media_playing || timer_running || mic_active || drag_in_progress
}

#[allow(clippy::too_many_arguments)]
fn resolve_island_auto_hide(
    mode: IslandVisibilityMode,
    dock_hidden: bool,
    has_live_activity: bool,
    expanded: bool,
    has_toast: bool,
    hovering_or_edge: bool,
    delay_ms: u32,
    now: Instant,
    was_hovering_or_edge: &mut bool,
    grace_until: &mut Option<Instant>,
) -> bool {
    let eligible_to_hide = match mode {
        IslandVisibilityMode::FollowDock => dock_hidden,
        IslandVisibilityMode::AlwaysVisible => false,
        IslandVisibilityMode::AutoHide => true,
        IslandVisibilityMode::ActivityOnly => !has_live_activity,
    };
    if !eligible_to_hide {
        *was_hovering_or_edge = false;
        *grace_until = None;
        return false;
    }
    if hovering_or_edge {
        *was_hovering_or_edge = true;
        *grace_until = None;
        return false;
    }
    if expanded || has_toast {
        *was_hovering_or_edge = false;
        *grace_until = None;
        return false;
    }
    if *was_hovering_or_edge {
        *was_hovering_or_edge = false;
        if delay_ms > 0 {
            *grace_until = Some(now + Duration::from_millis(delay_ms as u64));
            return false;
        }
        *grace_until = None;
        return true;
    }
    if let Some(deadline) = *grace_until {
        if delay_ms > 0 && now < deadline {
            return false;
        }
        *grace_until = None;
    }
    true
}

fn is_cursor_in_reveal_corridor(
    is_hidden: bool,
    pill_rect: D2D_RECT_F,
    dest_rect: D2D_RECT_F,
    cursor_dip: Option<(f32, f32)>,
) -> bool {
    if is_hidden {
        return false;
    }
    let Some((x, y)) = cursor_dip else {
        return false;
    };
    let left = pill_rect.left.min(dest_rect.left);
    let right = pill_rect.right.max(dest_rect.right);
    let bottom = dest_rect.bottom.max(pill_rect.bottom);
    y >= 0.0 && y <= bottom && x >= left && x <= right
}

fn reconcile_cursor_pos(
    mouse_pos: &mut Option<(f32, f32)>,
    drag_active: bool,
    pill_rect: D2D_RECT_F,
    cursor_dip: Option<(f32, f32)>,
) -> bool {
    if mouse_pos.is_some() && !drag_active {
        let inside_pill = cursor_dip
            .map(|(x, y)| point_in_rect(x, y, pill_rect))
            .unwrap_or(false);
        if !inside_pill {
            *mouse_pos = None;
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
pub enum IslandAction {
    ToggleExpand,
    SelectPage(usize),
    OpenAppSettings,
    OpenIslandHubSettings,
    MediaToggle,
    MediaPrev,
    MediaNext,
    MediaSeek(f64),
    ToggleMute,
    ToggleMicMute,
    SetVolume(f32),
    RefreshAudioOutputs,
    SelectAudioOutput(String),
    TimerToggle,
    TimerReset,
    TimerSetPreset(u32),
    RefreshWeather,
    SetWeatherFahrenheit(bool),
    OpenSystemMonitor,
    SubmitConvertBatch(ConvertBatchRequest),
    ClearConvertBatch,
    BrowseConvertFiles,
    PickConvertOutputDir,
    RevealConvertedFile(PathBuf),
    SetTickerFont(TickerFont),
    SetTickerMotion(TickerMotion),
    SetTickerIcon(TickerIcon),
    SetTickerAccent(TickerAccent),
    SetTickerDefaultMins(u32),
    TickerInputFocusChanged(bool),
    SearchWeatherLocations(String),
    SelectWeatherLocation(WeatherLocation),
    ResetWeatherLocationAuto,
    WeatherSearchFocusChanged(bool),
    WebSearch(String),
    WebSearchFocusChanged(bool),
    SelectAiAccount(AiProvider, String),
    RemoveAiAccount(AiProvider, String),
    AddAiAccount(AiProvider),
    SignInAiAccount(AiProvider, AccountSlot),
    ToggleAiBlur,
    RefreshAi(AiProvider),
    OpenAiDashboard(AiProvider),
    EnableScreenTime,
    ShelfActivateItem(u64),
    ShelfRemoveItem(u64),
    ShelfClearAll,
    ShelfShareQr,
    QrStartSend(Vec<PathBuf>),
    QrStartReceive,
    QrStop,
    QrClearSendFiles,
    QrAddFiles,
    QrAddSendPaths(Vec<PathBuf>),
    QrRemoveSendFile(usize),
    QrPickOutputDir,
    QrOpenOutputDir,
    QrRevealFile(PathBuf),
    QrAddReceivedToShelf {
        path: PathBuf,
        name: String,
        size_bytes: u64,
    },
    TriggerAppUpdate,
    OpenNotificationsFromToast,
    DismissToast,
    NotificationHistoryDismissed {
        seq_id: u64,
        app_name: String,
        notif_id: i64,
    },
    NotificationHistoryCleared,
    // --- 汉化版自定义动作 ---
    OpenCalendar,
    OpenMemoDetail(u64),
    MediaToggleRepeat,
    MediaSelectTrack(usize),
    OpenAiConfigDialog,
    OpenAiConfigProvider(crate::ai::api_key::ApiProvider),
    RefreshApiBalances,
    OpenAiChatDialog,
    AiChatSend(String),
    AiChatConfigure(crate::ai::chat::ChatConfig),
    AiChatClear,
    RemoveAiService(crate::ai::api_key::ApiProvider),
    StockAddDialog,
    StockAlertDialog(String),
    StockDetailDialog(String),
    StockRemove(String),
    StockRefresh,
    StockDeleteMemo(u64),
    StockClearSelectedMemos,
    StockSelectMemo(u64),
    StockPaste(String),
}

#[derive(Debug, Clone)]
enum HitTarget {
    External(IslandAction),
    DismissNotifHistory(u64),
    ClearNotifHistory,
    SelectAiProvider(usize),
    ClearWebSearchQuery,
    SubmitWebSearch,
    RunRecentWebSearch(String),
    ToggleAudioOutputPicker,
    ToggleMicMute,
    SelectStatsMetric(StatsMetric),
    ConverterSetFormat(ConvertFormat),
    ConverterQualityRail(D2D_RECT_F),
    ConverterSetSize(ConvertSizePreset),
    ConverterToggleStripMetadata,
    ConverterAddFile(PathBuf),
    ConverterRemoveAt(usize),
    ConverterClear,
    TickerApplyPreset(&'static str, TickerIcon),
    TickerIcon(TickerIcon),
    TickerAccent(TickerAccent),
    TickerClearDraft,
    TickerSetTimerPreset(Option<u32>),
    TickerStepMins(i32),
    TickerShow,
    TickerStop,
    ScreenTimeSetRange(ScreenTimeRange),
    ScreenTimeStepOffset(i32),
    ScreenTimeSetMostUsedMode(MostUsedMode),
    AiSetActivityRange(AiActivityRange),
    AiToggleAccountBar,
    ShelfShareQr,
    QrSelectMode(QrMode),
    QrRetry,
    QrAddShelfFile(PathBuf),
    QrRemoveStaged(usize),
    QrClearSend,
    // --- 汉化版自定义命中 ---
    CustomBlocker,
    CustomModalCancel,
    CustomModalConfirm,
    CustomModalDropdownToggle,
    CustomModalGlobalToggle,
    CustomModalKeyField,
    CustomModalHighField,
    CustomModalLowField,
    CustomModalPctUpField,
    CustomModalPctDownField,
    CustomModalProvider(usize),
    CustomModalProviderFilterToggle,
    CustomModalKlinePeriod(KlinePeriod),
    CustomModalKlinePrevStock,
    CustomModalKlineNextStock,
    CustomModalKlineRetry,
    CustomDeleteSelectedMemos,
    CustomAddApiKey,
    CustomRefreshApiBalances,
    CustomSelectApiKey(crate::ai::api_key::ApiProvider),
    CustomRemoveApiKey(crate::ai::api_key::ApiProvider),
    CustomOpenApiDashboard(crate::ai::api_key::ApiProvider),
    CustomOpenAiChat,
    CustomModalChatConfigToggle,
    CustomModalChatClear,
    CustomModalChatBaseUrlField,
    CustomModalChatApiKeyField,
    CustomModalChatModelField,
    CustomModalChatInputField,
    CustomModalChatSend,
    CustomModalChatConfigSave,
}

struct HitBox {
    rect: D2D_RECT_F,
    target: HitTarget,
}

struct NotifHistoryEntry {
    seq_id: u64,
    notif_id: i64,
    app_name: String,
    title: String,
    body: String,
    received_unix: u64,
    unread: bool,
    is_update_notif: bool,
    avatar: Option<ID2D1Bitmap1>,
}

fn is_update_notification(notif: &SystemNotification) -> bool {
    notif.id == -1001
        && notif.app_name.eq_ignore_ascii_case("ChalzDock")
        && notif.title.starts_with("Update ")
}

struct NotifFeedState<'a> {
    notif_history: &'a mut VecDeque<NotifHistoryEntry>,
    next_notif_seq: &'a mut u64,
    notif_scroll_spring: &'a mut Spring,
    notif_max_scroll: &'a mut f32,
    toast: &'a mut Option<IslandToast>,
    notif_hover_anchor: &'a mut Option<Instant>,
}

impl NotifFeedState<'_> {
    fn record_notification(
        &mut self,
        notif: &mut SystemNotification,
        viewing_notifications: bool,
        avatar: Option<ID2D1Bitmap1>,
    ) -> Option<u64> {
        if is_duplicate_notification(self.notif_history, notif) {
            return None;
        }
        let received_unix = if notif.received_unix > 0 {
            notif.received_unix
        } else {
            current_unix_secs()
        };
        let seq_id = *self.next_notif_seq;
        *self.next_notif_seq = self.next_notif_seq.saturating_add(1);
        notif.event_id = seq_id;
        self.notif_history.push_front(NotifHistoryEntry {
            seq_id,
            notif_id: notif.id,
            app_name: notif.app_name.clone(),
            title: notif.title.clone(),
            body: notif.body.clone(),
            received_unix,
            unread: !viewing_notifications,
            is_update_notif: is_update_notification(notif),
            avatar,
        });
        self.notif_history.truncate(MAX_NOTIF_HISTORY);
        Some(seq_id)
    }

    fn clear_notifications(&mut self) {
        self.notif_history.clear();
        self.notif_scroll_spring.snap(0.0);
        *self.notif_max_scroll = 0.0;
    }

    fn post_notification(
        &mut self,
        notif: &SystemNotification,
        hovering_pill: bool,
        now: Instant,
    ) {
        *self.notif_hover_anchor = if hovering_pill { Some(now) } else { None };
        *self.toast = Some(IslandToast {
            title: notif.title.clone(),
            subtitle: notif.body.clone(),
            progress: None,
            muted_speaker: false,
            hud_kind: HudKind::Notification,
            app_name: if notif.app_name.is_empty() {
                None
            } else {
                Some(notif.app_name.clone())
            },
            is_update_notif: is_update_notification(notif),
            accent: (0.90, 0.91, 0.94),
            expires_at: now + Duration::from_millis(4500),
        });
    }
}

struct FocusTimerState {
    total_secs: u32,
    remaining: f32,
    running: bool,
    end_at: Option<Instant>,
    last_whole_sec: u32,
}

impl FocusTimerState {
    fn new(mins: u32) -> Self {
        let secs = mins.saturating_mul(60).max(60);
        Self {
            total_secs: secs,
            remaining: secs as f32,
            running: false,
            end_at: None,
            last_whole_sec: secs,
        }
    }

    /// Toggles pause/resume. Returns `true` if the running timer had already reached
    /// its deadline at `now` so the caller can emit the completion toast cleanly.
    fn toggle_at(&mut self, now: Instant) -> bool {
        if self.running {
            let (completed, _) = self.advance(now);
            if completed {
                return true;
            }
            self.running = false;
            self.end_at = None;
            false
        } else {
            if self.remaining <= 0.5 {
                self.remaining = self.total_secs as f32;
                self.last_whole_sec = self.total_secs;
            }
            self.running = true;
            self.end_at = Some(now + Duration::from_secs_f32(self.remaining));
            false
        }
    }

    fn reset(&mut self) {
        self.running = false;
        self.end_at = None;
        self.remaining = self.total_secs as f32;
        self.last_whole_sec = self.total_secs;
    }

    fn set_preset(&mut self, mins: u32) {
        let secs = mins.saturating_mul(60).max(60);
        self.total_secs = secs;
        self.remaining = secs as f32;
        self.last_whole_sec = secs;
        self.running = false;
        self.end_at = None;
    }

    /// Advances the countdown using monotonic wall-clock `now`.
    /// Returns `(completed, whole_sec_changed)`.
    fn advance(&mut self, now: Instant) -> (bool, bool) {
        if !self.running {
            return (false, false);
        }
        let end = *self
            .end_at
            .get_or_insert_with(|| now + Duration::from_secs_f32(self.remaining));
        let rem = end.saturating_duration_since(now).as_secs_f32();
        self.remaining = rem;
        let whole = rem.ceil() as u32;
        let mut changed = false;
        if whole != self.last_whole_sec {
            self.last_whole_sec = whole;
            changed = true;
        }
        if rem <= 0.0 {
            self.running = false;
            self.end_at = None;
            return (true, true);
        }
        (false, changed)
    }

    fn remaining_at(&self, now: Instant) -> f64 {
        if self.running {
            if let Some(end) = self.end_at {
                return end.saturating_duration_since(now).as_secs_f64();
            }
        }
        self.remaining as f64
    }
}

struct CachedAiAccounts {
    slots: HashMap<AiProvider, Vec<AccountSlot>>,
    active: HashMap<AiProvider, AccountSlot>,
    blur_on: bool,
}

impl CachedAiAccounts {
    fn load() -> Self {
        let mut slots = HashMap::new();
        let mut active = HashMap::new();
        for prov in AiProvider::ALL {
            slots.insert(prov, AiAccountStore::get_slots(prov));
            active.insert(prov, AiAccountStore::get_active_slot(prov));
        }
        let blur_on = AiAccountStore::is_blur_enabled();
        Self {
            slots,
            active,
            blur_on,
        }
    }

    fn slots(&self, provider: AiProvider) -> &[AccountSlot] {
        self.slots.get(&provider).map_or(&[], Vec::as_slice)
    }

    fn active_slot(&self, provider: AiProvider) -> AccountSlot {
        self.active.get(&provider).cloned().unwrap_or_else(|| AccountSlot {
            id: DEFAULT_SLOT_ID.to_string(),
            label: "Acc 1".to_string(),
            cred_dir: None,
            is_default: true,
        })
    }

    fn active_slot_id(&self, provider: AiProvider) -> &str {
        self.active
            .get(&provider)
            .map_or(DEFAULT_SLOT_ID, |slot| slot.id.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IslandModuleVisibility {
    media: bool,
    weather: bool,
    stats: bool,
    screentime: bool,
    ai: bool,
    converter: bool,
    shelf: bool,
    timer: bool,
    alerts: bool,
    search: bool,
    ticker: bool,
    battery: bool,
    memo: bool,
    stock: bool,
    dock_media: bool,
    dock_weather: bool,
    dock_ai: bool,
    dock_shelf: bool,
    dock_timer: bool,
}

impl Default for IslandModuleVisibility {
    fn default() -> Self {
        Self {
            media: true,
            weather: true,
            stats: true,
            screentime: true,
            ai: true,
            converter: true,
            shelf: true,
            timer: true,
            alerts: true,
            search: true,
            ticker: true,
            battery: true,
            memo: true,
            stock: true,
            dock_media: false,
            dock_weather: false,
            dock_ai: false,
            dock_shelf: false,
            dock_timer: false,
        }
    }
}

impl IslandModuleVisibility {
    fn from_cfg(cfg: &AppConfig) -> Self {
        Self {
            media: cfg.widget_media.on_island(),
            weather: cfg.widget_weather.on_island(),
            stats: cfg.island_mod_stats,
            screentime: cfg.island_mod_screentime,
            ai: cfg.widget_ai.on_island(),
            converter: cfg.island_mod_converter,
            shelf: cfg.widget_shelf.on_island(),
            timer: cfg.widget_timer.on_island(),
            alerts: cfg.island_mod_alerts,
            search: cfg.island_mod_search,
            ticker: cfg.island_mod_ticker,
            battery: cfg.island_mod_battery,
            memo: cfg.widget_memo.on_island(),
            stock: cfg.widget_stock.on_island(),
            dock_media: cfg.widget_media.on_dock(),
            dock_weather: cfg.widget_weather.on_dock(),
            dock_ai: cfg.widget_ai.on_dock(),
            dock_shelf: cfg.widget_shelf.on_dock(),
            dock_timer: cfg.widget_timer.on_dock(),
        }
    }

    fn is_page_visible(self, page: IslandPage) -> bool {
        match page {
            IslandPage::Hub | IslandPage::QrTransfer => true,
            IslandPage::Media => self.media,
            IslandPage::Weather => self.weather,
            IslandPage::Stats => self.stats,
            IslandPage::ScreenTime => self.screentime,
            IslandPage::Ai => self.ai,
            IslandPage::Converter => self.converter,
            IslandPage::Shelf => self.shelf,
            IslandPage::Timer => self.timer,
            IslandPage::Notifications => self.alerts,
            IslandPage::Search => self.search,
            IslandPage::Ticker => self.ticker,
            IslandPage::Battery => self.battery,
            IslandPage::Memo => self.memo,
            IslandPage::Stock => self.stock,
        }
    }

    fn is_dock_accessible(self, page: IslandPage) -> bool {
        match page {
            IslandPage::Media => self.dock_media,
            IslandPage::Weather => self.dock_weather,
            IslandPage::Ai => self.dock_ai,
            IslandPage::Shelf => self.dock_shelf,
            IslandPage::Timer => self.dock_timer,
            _ => false,
        }
    }

    fn visible_hub_count(self) -> usize {
        [
            self.media,
            self.weather,
            self.stats,
            self.screentime,
            self.ai,
            self.converter,
            self.shelf,
            self.timer,
            self.alerts,
            self.search,
            self.ticker,
            self.battery,
        ]
        .into_iter()
        .filter(|&v| v)
        .count()
    }
}

fn resolve_hub_page_selection(vis: IslandModuleVisibility, idx: usize) -> usize {
    let next = idx % IslandPage::ALL.len();
    if vis.is_page_visible(IslandPage::ALL[next]) {
        next
    } else {
        IslandPage::HUB_INDEX
    }
}

fn resolve_dock_detail_open(
    vis: IslandModuleVisibility,
    page: IslandPage,
) -> Option<(usize, Option<IslandPage>)> {
    if !vis.is_dock_accessible(page) {
        return None;
    }
    let dock_only_tag = (!vis.is_page_visible(page)).then_some(page);
    Some((page_index_of(page), dock_only_tag))
}

fn reconcile_page_for_visibility(
    vis: IslandModuleVisibility,
    page_index: &mut usize,
    expanded: bool,
    dock_detail_page: &mut Option<IslandPage>,
) -> bool {
    let page = IslandPage::ALL[*page_index % IslandPage::ALL.len()];
    if vis.is_page_visible(page) {
        *dock_detail_page = None;
        false
    } else if expanded && *dock_detail_page == Some(page) && vis.is_dock_accessible(page) {
        false
    } else {
        *dock_detail_page = None;
        let changed = *page_index != IslandPage::HUB_INDEX;
        *page_index = IslandPage::HUB_INDEX;
        changed
    }
}

fn notification_toast_body_action(is_update_notif: bool, alerts_visible: bool) -> IslandAction {
    if is_update_notif {
        IslandAction::TriggerAppUpdate
    } else if alerts_visible {
        IslandAction::OpenNotificationsFromToast
    } else {
        IslandAction::DismissToast
    }
}

#[cfg(test)]
fn apply_island_toast_click_state(
    action: IslandAction,
    vis: IslandModuleVisibility,
    expanded: &mut bool,
    page_index: &mut usize,
    dock_detail_page: &mut Option<IslandPage>,
    toast: &mut Option<IslandToast>,
    notif_history: &mut VecDeque<NotifHistoryEntry>,
) -> Option<IslandAction> {
    match action {
        IslandAction::DismissToast => {
            *toast = None;
            Some(IslandAction::DismissToast)
        }
        IslandAction::OpenNotificationsFromToast => {
            if !vis.alerts {
                return None;
            }
            *toast = None;
            *expanded = true;
            *dock_detail_page = None;
            *page_index = resolve_hub_page_selection(vis, page_index_of(IslandPage::Notifications));
            for entry in notif_history.iter_mut() {
                entry.unread = false;
            }
            Some(IslandAction::OpenNotificationsFromToast)
        }
        other => Some(other),
    }
}

pub struct DynamicIslandView {
    pub surface: CompositionSurface,
    d2d_factory: ID2D1Factory1,
    pub host_w: f32,
    pub pill_rect: D2D_RECT_F,
    pub page_index: usize,
    pub expanded: bool,
    pub is_hidden: bool,
    effectively_visible: bool,
    stats_selected_metric: StatsMetric,
    battery_health: BatteryHealth,
    battery_details: Option<BatteryDetails>,
    battery_history: Option<BatteryHistory7d>,
    connected_batteries: Vec<ConnectedBatteryDevice>,
    converter_ui: ConverterUiState,
    qr_ui: QrUiState,
    ticker_ui: TickerUiState,
    ticker_fonts: TickerFonts,
    drag_drop_zone: DropZone,
    drag_has_convertible: Option<bool>,
    drag_onto_qr_page: bool,
    screentime_data: ScreenTimeViewData,
    screentime_today_total_secs: u64,
    screentime_range: ScreenTimeRange,
    screentime_offset: i32,
    screentime_most_used_mode: MostUsedMode,
    screentime_scroll: usize,
    screentime_icons: ScreenTimeIconCache,
    ai_analytics_snap: ProviderAnalyticsSnapshot,
    ai_activity_range: AiActivityRange,
    ai_usage_windows: [(u32, f64, u64); 5],
    ai_account_bar_open: bool,
    ai_accounts_cache: CachedAiAccounts,
    visibility_mode: IslandVisibilityMode,
    hover_hide_delay_ms: u32,
    was_hovering_or_edge: bool,
    hide_grace_until: Option<Instant>,
    dnd_active: bool,
    awake_active: bool,
    mic_usage: MicUsageState,
    update_available: bool,
    show_idle_media: bool,
    show_idle_weather: bool,
    show_idle_timer: bool,
    show_idle_awake: bool,
    show_idle_ai: bool,
    show_idle_shelf: bool,
    module_vis: IslandModuleVisibility,
    dock_detail_page: Option<IslandPage>,
    audio_outputs: Vec<AudioDeviceInfo>,
    output_picker_open: bool,
    output_scroll: usize,
    music_scroll: usize,
    music_list_rect: Option<D2D_RECT_F>,
    music_track_count: usize,
    /// 媒体页进度条 / 音量条拖动状态（按住拖动，不触发窗口移动）
    media_seek_drag: Option<f32>,
    media_seek_rail: Option<D2D_RECT_F>,
    media_vol_drag: Option<f32>,
    media_vol_rail: Option<D2D_RECT_F>,
    media_duration_secs: f64,
    media_pending_actions: Vec<IslandAction>,
    /// 当前弹窗卡片矩形（仅标题行可用于拖动）
    modal_card_rect: Option<D2D_RECT_F>,
    timer: FocusTimerState,
    hide_spring: Spring,
    top_y_spring: Spring,
    width_spring: Spring,
    height_spring: Spring,
    expand_alpha: Spring,
    tab_lens_slot: Spring,
    toast: Option<IslandToast>,
    toast_avatar: Option<ID2D1Bitmap1>,
    notif_hover_anchor: Option<Instant>,
    notif_history: VecDeque<NotifHistoryEntry>,
    next_notif_seq: u64,
    notif_scroll_spring: Spring,
    notif_max_scroll: f32,
    web_search_focused: bool,
    web_search_query: String,
    recent_web_searches: VecDeque<String>,
    web_search_caret_epoch: Instant,
    web_search_caret_on: bool,
    ai_provider_index: usize,
    wave_phase: f32,
    mouse_pos: Option<(f32, f32)>,
    hits: Vec<HitBox>,
    hits_dirty: bool,
    render_dirty: bool,
    ai_logos: HashMap<AiProvider, ID2D1Bitmap1>,
    weather_icons: HashMap<WeatherKind, ID2D1Bitmap1>,
    shelf_version: u64,
    shelf_bitmaps: HashMap<u64, ID2D1Bitmap1>,
    shelf_scroll: usize,
    shelf_len: usize,
    auto_expanded_for_drag: bool,
    drag_in_progress: bool,
    weather_search_open: bool,
    weather_search_query: String,
    weather_search_results: Vec<WeatherLocation>,
    weather_search_loading: bool,
    weather_search_error: Option<String>,
    weather_search_selected: usize,
    weather_search_version: u64,
    weather_search_caret_epoch: Instant,
    weather_search_caret_on: bool,
    art_key: String,
    art_bmp: Option<ID2D1Bitmap1>,
    fmt_title: IDWriteTextFormat,
    fmt_title_lg: IDWriteTextFormat,
    fmt_timer_hero: IDWriteTextFormat,
    fmt_weather_hero: IDWriteTextFormat,
    fmt_kpi: IDWriteTextFormat,
    fmt_kpi_right: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_sub_right: IDWriteTextFormat,
    fmt_sub_center: IDWriteTextFormat,
    fmt_tiny: IDWriteTextFormat,
    fmt_tiny_right: IDWriteTextFormat,
    fmt_tiny_center: IDWriteTextFormat,
    fmt_micro: IDWriteTextFormat,
    fmt_center: IDWriteTextFormat,
    fmt_right: IDWriteTextFormat,
    fmt_idle_clock: IDWriteTextFormat,
    fmt_idle_center: IDWriteTextFormat,
    fmt_notif_title: IDWriteTextFormat,
    fmt_notif_app: IDWriteTextFormat,
    fmt_notif_body: IDWriteTextFormat,
    // --- 汉化版自定义页状态 ---
    memo_store: crate::sys::memo::MemoStore,
    memo_check_epoch: Instant,
    memo_reload_epoch: Instant,
    memo_scroll_spring: Spring,
    memo_max_scroll: f32,
    memo_selected: Vec<u64>,
    modal: Option<custom_pages::CustomModalState>,
    stock_watchlist: Vec<crate::sys::stock::WatchStock>,
    stock_quotes: std::collections::HashMap<String, crate::sys::stock::StockQuote>,
    stock_updated: String,
    stock_source: &'static str,
    stock_clock_sec: u64,
    stock_scroll: usize,
    stock_kline: std::collections::HashMap<(String, KlinePeriod), Vec<crate::sys::stock::KlineBar>>,
    stock_intraday: std::collections::HashMap<String, crate::sys::stock::IntradayData>,
    stock_kline_loading: Option<(String, KlinePeriod)>,
    stock_detail_error: Option<String>,
    stock_order_book: crate::sys::stock::OrderBook,
    kline_zoom: usize,
    intraday_zoom: usize,
    stock_row_rects: Vec<(String, D2D_RECT_F)>,
    fmt_stock_clock: IDWriteTextFormat,
    fmt_stock_name: IDWriteTextFormat,
    fmt_stock_val: IDWriteTextFormat,
    fmt_sub_bold: IDWriteTextFormat,
    api_key_balances: std::collections::HashMap<crate::ai::api_key::ApiProvider, crate::ai::api_key::ApiBalanceState>,
    ai_chat: crate::ai::chat::ChatSession,
    alarm_enabled: bool,
    alarm_flash: bool,
    alarm_sound: String,
    alarm_flash_until: Option<Instant>,
}

impl DynamicIslandView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
    ) -> windows::core::Result<Self> {
        let w = (ISLAND_HOST_W as f32 * dpi_scale).round() as u32;
        let h = (ISLAND_HOST_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, w, h, dpi_scale)?;

        let mut ai_logos = HashMap::new();
        for prov in AiProvider::ALL {
            if let Ok(bmp) = gfx.load_bitmap_from_bytes(&surface.dc, prov.icon_png_bytes()) {
                ai_logos.insert(prov, bmp);
            }
        }

        let mut weather_icons = HashMap::new();
        for kind in WeatherKind::UNIQUE_ICONS {
            if let Ok(bmp) = gfx.load_bitmap_from_bytes(&surface.dc, kind.icon_png_bytes()) {
                weather_icons.insert(kind, bmp);
            }
        }

        let now = Instant::now();
        let (idle_w, idle_h, idle_y) =
            idle_pill_target_size(false, false, false, false, false, false);
        Ok(Self {
            fmt_title: gfx.create_text_format(12.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_title_lg: gfx.create_text_format(
                15.0,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_timer_hero: gfx.create_text_format(
                41.0,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_weather_hero: gfx.create_text_format(
                48.0,
                FontWeight::Normal,
                TextAlign::Left,
                false,
            )?,
            fmt_kpi: gfx.create_text_format(
                22.0,
                FontWeight::Bold,
                TextAlign::Left,
                false,
            )?,
            fmt_kpi_right: gfx.create_text_format(
                20.0,
                FontWeight::Bold,
                TextAlign::Right,
                false,
            )?,
            fmt_sub: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_sub_right: gfx.create_text_format(
                11.0,
                FontWeight::Normal,
                TextAlign::Right,
                false,
            )?,
            fmt_sub_center: gfx.create_text_format(
                11.0,
                FontWeight::Normal,
                TextAlign::Center,
                false,
            )?,
            fmt_tiny: gfx.create_text_format(9.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_tiny_right: gfx.create_text_format(
                9.5,
                FontWeight::SemiBold,
                TextAlign::Right,
                false,
            )?,
            fmt_tiny_center: gfx.create_text_format(
                9.5,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_micro: gfx.create_text_format(
                8.5,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_center: gfx.create_text_format(
                11.0,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_right: gfx.create_text_format(
                11.5,
                FontWeight::SemiBold,
                TextAlign::Right,
                false,
            )?,
            fmt_idle_clock: gfx.create_text_format(
                11.5,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_idle_center: gfx.create_text_format(
                11.5,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_notif_title: gfx.create_text_format(
                12.5,
                FontWeight::Bold,
                TextAlign::Left,
                false,
            )?,
            fmt_notif_app: gfx.create_text_format(
                10.5,
                FontWeight::Normal,
                TextAlign::Right,
                false,
            )?,
            fmt_notif_body: gfx.create_text_format(
                11.5,
                FontWeight::Normal,
                TextAlign::Left,
                false,
            )?,
            surface,
            d2d_factory: gfx.d2d_factory.clone(),
            host_w: ISLAND_HOST_W as f32,
            pill_rect: rect_f(
                (ISLAND_HOST_W as f32 - idle_w) * 0.5,
                idle_y,
                idle_w,
                idle_h,
            ),
            page_index: IslandPage::HUB_INDEX,
            expanded: false,
            is_hidden: false,
            effectively_visible: true,
            stats_selected_metric: StatsMetric::default(),
            battery_health: BatteryHealth::default(),
            battery_details: None,
            battery_history: None,
            connected_batteries: Vec::new(),
            converter_ui: ConverterUiState::new(heic_encoder_available()),
            qr_ui: QrUiState::new(QrSnapshot {
                mode: QrMode::Send,
                state: QrSessionState::Idle,
                url: None,
                display_host: None,
                qr: None,
                remaining_secs: 0,
                send_files: Vec::new(),
                received_files: Vec::new(),
                output_dir: FileConverter::default_output_dir(),
                active_transfer_name: None,
                active_transfer_bytes: 0,
                active_transfer_total: 0,
            }),
            ticker_ui: TickerUiState::new(
                TickerFont::default(),
                TickerMotion::default(),
                TickerIcon::default(),
                TickerAccent::default(),
                15,
            ),
            ticker_fonts: TickerFonts::new(&gfx.dwrite)?,
            drag_drop_zone: DropZone::Shelf,
            drag_has_convertible: None,
            drag_onto_qr_page: false,
            screentime_data: ScreenTimeViewData::default(),
            screentime_today_total_secs: 0,
            screentime_range: ScreenTimeRange::Day,
            screentime_offset: 0,
            screentime_most_used_mode: MostUsedMode::Apps,
            screentime_scroll: 0,
            screentime_icons: ScreenTimeIconCache::new(),
            ai_analytics_snap: ProviderAnalyticsSnapshot::default(),
            ai_activity_range: AiActivityRange::OneDay,
            ai_usage_windows: [(1, 0.0, 0), (7, 0.0, 0), (10, 0.0, 0), (15, 0.0, 0), (30, 0.0, 0)],
            ai_account_bar_open: false,
            ai_accounts_cache: CachedAiAccounts::load(),
            dnd_active: false,
            awake_active: false,
            mic_usage: MicUsageState::default(),
            update_available: false,
            show_idle_media: true,
            show_idle_weather: true,
            show_idle_timer: true,
            show_idle_awake: true,
            show_idle_ai: true,
            show_idle_shelf: true,
            module_vis: IslandModuleVisibility::default(),
            dock_detail_page: None,
            audio_outputs: Vec::new(),
            output_picker_open: false,
            output_scroll: 0,
            music_scroll: 0,
            music_list_rect: None,
            music_track_count: 0,
            media_seek_drag: None,
            media_seek_rail: None,
            media_vol_drag: None,
            media_vol_rail: None,
            media_duration_secs: 0.0,
            media_pending_actions: Vec::new(),
            modal_card_rect: None,
            timer: FocusTimerState::new(25),
            hide_spring: Spring::smooth(0.0),
            top_y_spring: Spring::island_morph(idle_y),
            width_spring: Spring::island_morph(idle_w),
            height_spring: Spring::island_morph(idle_h),
            expand_alpha: Spring::smooth(0.0),
            tab_lens_slot: Spring::liquid_droplet(0.0),
            toast: None,
            toast_avatar: None,
            notif_hover_anchor: None,
            notif_history: VecDeque::with_capacity(MAX_NOTIF_HISTORY),
            next_notif_seq: 1,
            notif_scroll_spring: Spring::smooth(0.0),
            notif_max_scroll: 0.0,
            web_search_focused: false,
            web_search_query: String::new(),
            recent_web_searches: VecDeque::with_capacity(MAX_RECENT_WEB_SEARCHES),
            web_search_caret_epoch: now,
            web_search_caret_on: true,
            ai_provider_index: 0,
            wave_phase: 0.0,
            mouse_pos: None,
            visibility_mode: IslandVisibilityMode::FollowDock,
            hover_hide_delay_ms: 450,
            was_hovering_or_edge: false,
            hide_grace_until: None,
            hits: Vec::new(),
            hits_dirty: false,
            render_dirty: false,
            ai_logos,
            weather_icons,
            shelf_version: u64::MAX,
            shelf_bitmaps: HashMap::new(),
            shelf_scroll: 0,
            shelf_len: 0,
            auto_expanded_for_drag: false,
            drag_in_progress: false,
            weather_search_open: false,
            weather_search_query: String::new(),
            weather_search_results: Vec::new(),
            weather_search_loading: false,
            weather_search_error: None,
            weather_search_selected: 0,
            weather_search_version: u64::MAX,
            weather_search_caret_epoch: now,
            weather_search_caret_on: true,
            art_key: String::new(),
            art_bmp: None,
            memo_store: crate::sys::memo::MemoStore::load_default(),
            memo_check_epoch: now,
            memo_reload_epoch: now,
            memo_scroll_spring: Spring::smooth(0.0),
            memo_max_scroll: 0.0,
            memo_selected: Vec::new(),
            modal: None,
            stock_watchlist: crate::sys::stock::WatchlistStore::load(),
            stock_quotes: std::collections::HashMap::new(),
            stock_updated: String::new(),
            stock_source: "EastMoney",
            stock_clock_sec: 0,
            stock_scroll: 0,
            stock_kline: std::collections::HashMap::new(),
            stock_intraday: std::collections::HashMap::new(),
            stock_kline_loading: None,
            stock_detail_error: None,
            stock_order_book: crate::sys::stock::OrderBook::default(),
            kline_zoom: 60,
            intraday_zoom: 240,
            stock_row_rects: Vec::new(),
            fmt_stock_clock: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_stock_name: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_stock_val: gfx.create_text_format(12.5, FontWeight::SemiBold, TextAlign::Right, false)?,
            fmt_sub_bold: gfx.create_text_format(10.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            api_key_balances: std::collections::HashMap::new(),
            ai_chat: crate::ai::chat::ChatSession::default(),
            alarm_enabled: true,
            alarm_flash: true,
            alarm_sound: "chime".to_string(),
            alarm_flash_until: None,
        })
    }

    pub fn set_update_available(&mut self, available: bool) {
        if self.update_available != available {
            self.update_available = available;
            self.render_dirty = true;
        }
    }

    pub fn set_effectively_visible(&mut self, visible: bool) {
        if self.effectively_visible != visible {
            self.effectively_visible = visible;
            if visible {
                self.render_dirty = true;
            } else {
                self.end_slider_drag(true);
                self.cancel_media_drags();
            }
        }
    }

    pub fn is_slider_dragging(&self) -> bool {
        self.converter_ui.dragging_quality
            || self.media_seek_drag.is_some()
            || self.media_vol_drag.is_some()
    }

    /// 取出拖动媒体进度条/音量条产生的待执行动作（主循环负责落到音频与播放器上）。
    pub fn take_pending_media_action(&mut self) -> Option<IslandAction> {
        if self.media_pending_actions.is_empty() {
            None
        } else {
            Some(self.media_pending_actions.remove(0))
        }
    }

    fn cancel_media_drags(&mut self) {
        let had = self.media_seek_drag.take().is_some() | self.media_vol_drag.take().is_some();
        self.media_pending_actions.clear();
        if had {
            self.render_dirty = true;
        }
    }

    fn end_slider_drag(&mut self, suppress_click: bool) {
        if suppress_click {
            if self.converter_ui.cancel_slider_drag() {
                self.render_dirty = true;
            }
        } else if self.converter_ui.dragging_quality {
            self.converter_ui.dragging_quality = false;
            self.render_dirty = true;
        }
    }

    pub fn set_visibility_mode(&mut self, mode: IslandVisibilityMode) {
        let changed = self.visibility_mode != mode;
        self.visibility_mode = mode;
        if mode == IslandVisibilityMode::AlwaysVisible {
            let cleared = self.was_hovering_or_edge || self.hide_grace_until.is_some();
            self.was_hovering_or_edge = false;
            self.hide_grace_until = None;
            if changed || cleared {
                self.render_dirty = true;
            }
        } else if changed {
            self.render_dirty = true;
        }
    }

    pub fn set_hover_hide_delay_ms(&mut self, ms: u32) {
        let clamped = ms.min(1500);
        self.hover_hide_delay_ms = clamped;
        if clamped == 0 {
            self.hide_grace_until = None;
        } else if let Some(deadline) = self.hide_grace_until {
            let max_deadline = Instant::now() + Duration::from_millis(clamped as u64);
            if deadline > max_deadline {
                self.hide_grace_until = Some(max_deadline);
            }
        }
    }

    pub fn has_pending_hide_grace(&self) -> bool {
        self.hide_grace_until.is_some()
    }

    pub fn reconcile_live_cursor(&mut self, cursor_dip: Option<(f32, f32)>) -> bool {
        let drag_active = self.is_drag_active();
        reconcile_cursor_pos(&mut self.mouse_pos, drag_active, self.pill_rect, cursor_dip)
    }

    pub fn cursor_in_reveal_corridor(&self, cursor_dip: Option<(f32, f32)>) -> bool {
        let cx = ISLAND_HOST_W as f32 * 0.5;
        let dest_w = self.width_spring.target;
        let dest_h = self.height_spring.target;
        let dest_top = self.top_y_spring.target;
        let dest_rect = rect_f(cx - dest_w * 0.5, dest_top, dest_w, dest_h);
        is_cursor_in_reveal_corridor(self.is_hidden, self.pill_rect, dest_rect, cursor_dip)
    }

    pub fn current_page(&self) -> IslandPage {
        IslandPage::ALL[self.page_index % IslandPage::ALL.len()]
    }

    fn active_ai_provider(&self) -> AiProvider {
        AiProvider::ALL[self.ai_provider_index % AiProvider::ALL.len()]
    }

    pub fn screentime_query_key(&self) -> (ScreenTimeRange, i32) {
        (self.screentime_range, self.screentime_offset)
    }

    pub fn set_screentime_data(&mut self, data: ScreenTimeViewData, today_total_secs: u64) {
        let max_scroll = data.top_apps.len().saturating_sub(SCREENTIME_VISIBLE_APPS);
        self.screentime_scroll = self.screentime_scroll.min(max_scroll);
        self.screentime_data = data;
        self.screentime_today_total_secs = today_total_secs;
        self.render_dirty = true;
    }

    pub fn ai_analytics_query_key(&self) -> (AiProvider, AiActivityRange) {
        (self.active_ai_provider(), self.ai_activity_range)
    }

    pub fn set_ai_analytics_snapshot(&mut self, snap: ProviderAnalyticsSnapshot) {
        self.ai_analytics_snap = snap;
        self.render_dirty = true;
    }

    pub fn set_ai_usage_windows(&mut self, windows: [(u32, f64, u64); 5]) {
        self.ai_usage_windows = windows;
        self.render_dirty = true;
    }

    pub fn refresh_ai_accounts_cache(&mut self) {
        self.ai_accounts_cache = CachedAiAccounts::load();
        self.render_dirty = true;
    }

    pub(super) fn cached_ai_slots(&self, provider: AiProvider) -> &[AccountSlot] {
        self.ai_accounts_cache.slots(provider)
    }

    pub(super) fn cached_ai_active_slot(&self, provider: AiProvider) -> AccountSlot {
        self.ai_accounts_cache.active_slot(provider)
    }

    pub fn cached_active_slot_id(&self, provider: AiProvider) -> &str {
        self.ai_accounts_cache.active_slot_id(provider)
    }

    pub(super) fn cached_ai_blur(&self) -> bool {
        self.ai_accounts_cache.blur_on
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        self.mouse_pos = pos;
        // 拖动媒体进度条：实时跟随光标做预览（松手后统一跳转）
        if self.media_seek_drag.is_some() {
            if let (Some(rail), Some((mx, _))) = (self.media_seek_rail, pos) {
                let f = ((mx - rail.left) / (rail.right - rail.left).max(1.0)).clamp(0.0, 1.0);
                if self.media_seek_drag != Some(f) {
                    self.media_seek_drag = Some(f);
                    self.render_dirty = true;
                }
            }
        }
        // 拖动媒体音量条：连续设置音量，做到实时跟手
        if self.media_vol_drag.is_some() {
            if let (Some(rail), Some((mx, _))) = (self.media_vol_rail, pos) {
                let f = ((mx - rail.left) / (rail.right - rail.left).max(1.0)).clamp(0.0, 1.0);
                if self
                    .media_vol_drag
                    .map(|p| (p - f).abs() >= 0.001)
                    .unwrap_or(true)
                {
                    self.media_vol_drag = Some(f);
                    self.media_pending_actions
                        .push(IslandAction::SetVolume(f));
                    self.render_dirty = true;
                }
            }
        }
        if self.converter_ui.dragging_quality {
            if let (Some((mx, _)), Some(rail)) = (pos, self.converter_ui.last_quality_rail) {
                if self
                    .converter_ui
                    .set_quality_pct(quality_pct_from_x(mx, rail))
                {
                    self.render_dirty = true;
                }
            }
        }
        let hovering_pill = self
            .mouse_pos
            .map(|(mx, my)| point_in_rect(mx, my, self.pill_rect))
            .unwrap_or(false);
        if let Some(ref mut t) = self.toast {
            sync_notification_hover_pause(
                t,
                hovering_pill,
                Instant::now(),
                &mut self.notif_hover_anchor,
            );
        } else {
            self.notif_hover_anchor = None;
        }
    }

    /// 展开/弹窗态下仅「顶部标题栏」可拖动窗口位置（按钮与输入框除外），
    /// 收缩态与内容区不再随手移动灵动岛。
    pub fn is_window_drag_zone(&self, x: f32, y: f32) -> bool {
        if !(self.expanded || self.is_custom_modal_open()) {
            return false;
        }
        let pill = self.pill_rect;
        let in_top_bar = x >= pill.left + 8.0
            && x <= pill.right - 8.0
            && y >= pill.top + 2.0
            && y <= pill.top + CONTENT_TOP_OFFSET;
        let in_modal_title = self.modal_card_rect.is_some_and(|card| {
            x >= card.left + 8.0
                && x <= card.right - 8.0
                && y >= card.top + 2.0
                && y <= card.top + 50.0
        });
        if !in_top_bar && !in_modal_title {
            return false;
        }
        // 标题栏/弹窗标题上的按钮与输入框优先响应点击，不触发窗口移动。
        // 弹窗打开时只检查弹窗自身的控件（忽略被遮罩覆盖的底层页面命中盒）。
        let check_from = self
            .hits
            .iter()
            .rposition(|h| {
                matches!(
                    h.target,
                    HitTarget::CustomBlocker | HitTarget::CustomModalCancel
                )
            })
            .map(|i| i + 1)
            .unwrap_or(0);
        let on_control = self.hits[check_from..].iter().any(|h| {
            point_in_rect(x, y, h.rect)
                && !matches!(
                    h.target,
                    HitTarget::CustomBlocker | HitTarget::CustomModalCancel
                )
        });
        !on_control
    }

    /// Starts quality slider dragging on `WM_LBUTTONDOWN`. Returns `true` when pointer capture
    /// should be acquired by the Island window.
    pub fn handle_mouse_down(&mut self, x: f32, y: f32) -> bool {
        self.converter_ui.suppress_next_click = false;
        if self.expanded
            && self.toast.is_none()
            && !self.drag_in_progress
            && self.current_page() == IslandPage::Media
        {
            let frac_on = |rail: D2D_RECT_F, x: f32, y: f32| -> Option<f32> {
                let w = (rail.right - rail.left).max(1.0);
                let in_x = x >= rail.left - 6.0 && x <= rail.right + 6.0;
                let in_y = y >= rail.top - 10.0 && y <= rail.bottom + 10.0;
                (in_x && in_y).then(|| ((x - rail.left) / w).clamp(0.0, 1.0))
            };
            if let Some(rail) = self.media_seek_rail {
                if let Some(f) = frac_on(rail, x, y) {
                    self.media_seek_drag = Some(f);
                    self.media_vol_drag = None;
                    self.render_dirty = true;
                    return true;
                }
            }
            if let Some(rail) = self.media_vol_rail {
                if let Some(f) = frac_on(rail, x, y) {
                    self.media_vol_drag = Some(f);
                    self.media_seek_drag = None;
                    self.media_pending_actions.push(IslandAction::SetVolume(f));
                    self.render_dirty = true;
                    return true;
                }
            }
        }
        if !self.expanded
            || self.toast.is_some()
            || self.drag_in_progress
            || self.current_page() != IslandPage::Converter
            || self.converter_ui.format == ConvertFormat::Png
            || self.converter_ui.batch.working
        {
            return false;
        }
        for hit in self.hits.iter().rev() {
            if point_in_rect(x, y, hit.rect) {
                if let HitTarget::ConverterQualityRail(rail) = hit.target {
                    self.converter_ui.dragging_quality = true;
                    self.converter_ui.suppress_next_click = false;
                    self.converter_ui.last_quality_rail = Some(rail);
                    self.converter_ui
                        .set_quality_pct(quality_pct_from_x(x, rail));
                    self.render_dirty = true;
                    return true;
                }
                break;
            }
        }
        false
    }

    /// Finishes an active quality slider drag (or consumes a pending `WM_LBUTTONUP` after a
    /// mid-drag cancellation). Returns `true` when the up event was consumed.
    pub fn handle_mouse_up(&mut self, x: f32, _y: f32) -> bool {
        if let Some(prev) = self.media_seek_drag.take() {
            self.media_vol_drag = None;
            let mut f = prev;
            if let Some(rail) = self.media_seek_rail {
                let w = (rail.right - rail.left).max(1.0);
                if x >= rail.left - 6.0 && x <= rail.right + 6.0 {
                    f = ((x - rail.left) / w).clamp(0.0, 1.0);
                } else if x < rail.left - 6.0 {
                    f = 0.0;
                } else {
                    f = 1.0;
                }
            }
            let duration = self.media_duration_secs.max(0.0);
            if duration > 0.1 {
                self.media_pending_actions
                    .push(IslandAction::MediaSeek(f as f64 * duration));
            }
            self.render_dirty = true;
            return true;
        }
        if self.media_vol_drag.take().is_some() {
            if let Some(rail) = self.media_vol_rail {
                let w = (rail.right - rail.left).max(1.0);
                let f = ((x - rail.left) / w).clamp(0.0, 1.0);
                self.media_pending_actions
                    .push(IslandAction::SetVolume(f));
            }
            self.render_dirty = true;
            return true;
        }
        let consumed = self.converter_ui.finish_or_consume_slider_up(x);
        if consumed {
            self.render_dirty = true;
        }
        consumed
    }

    pub fn cancel_pointer_drag(&mut self) {
        self.end_slider_drag(true);
        self.cancel_media_drags();
    }

    pub fn is_fully_hidden(&self) -> bool {
        self.is_hidden && self.hide_spring.value >= 0.98
    }

    pub fn set_scale(
        &mut self,
        _gfx: &GfxContext,
        _hwnd: HWND,
        scale: f32,
    ) -> windows::core::Result<()> {
        let w = (ISLAND_HOST_W as f32 * scale).round().max(1.0) as u32;
        let h = (ISLAND_HOST_H as f32 * scale).round().max(1.0) as u32;
        self.surface.resize(w, h, scale)?;
        self.hits_dirty = true;
        Ok(())
    }

    pub fn timer_toggle(&mut self) {
        if self.timer.toggle_at(Instant::now()) {
            self.post_toast(
                "Timer Complete".into(),
                "Focus session finished".into(),
                4000,
            );
        }
    }

    pub fn timer_reset(&mut self) {
        self.timer.reset();
    }

    pub fn timer_set_preset(&mut self, mins: u32) {
        self.timer.set_preset(mins);
    }

    fn post_hud_toast(&mut self, toast: IslandToast) {
        self.close_weather_search();
        self.close_web_search();
        self.close_ticker_input();
        self.close_output_picker();
        self.end_slider_drag(true);
        apply_hud_toast_state(
            &mut self.expanded,
            &mut self.web_search_focused,
            &mut self.toast,
            &mut self.toast_avatar,
            &mut self.notif_hover_anchor,
            &mut self.render_dirty,
            toast,
        );
    }

    pub fn post_volume_hud(&mut self, audio: AudioState) {
        self.post_hud_toast(build_volume_toast(audio, Instant::now()));
    }

    pub fn post_brightness_hud(&mut self, percent: u8) {
        self.post_hud_toast(build_brightness_toast(percent, Instant::now()));
    }

    pub fn post_lock_key_hud(&mut self, kind: LockKeyKind, on: bool) {
        self.post_hud_toast(build_lock_key_toast(kind, on, Instant::now()));
    }

    pub fn post_bluetooth_hud(&mut self, device_name: &str, connected: bool) {
        self.post_hud_toast(build_bluetooth_toast(device_name, connected, Instant::now()));
    }

    pub fn post_power_hud(&mut self, ev: PowerEvent) {
        self.post_hud_toast(build_power_toast(ev, Instant::now()));
    }

    pub fn post_color_hud(
        &mut self,
        r: u8,
        g: u8,
        b: u8,
        hex: &str,
        copied: bool,
        saved_to_shelf: bool,
    ) {
        self.post_hud_toast(build_color_toast(
            r,
            g,
            b,
            hex,
            copied,
            saved_to_shelf,
            Instant::now(),
        ));
    }

    pub fn post_snip_hud(&mut self, width: u32, height: u32, copied: bool, saved_to_shelf: bool) {
        self.post_hud_toast(build_snip_toast(
            width,
            height,
            copied,
            saved_to_shelf,
            Instant::now(),
        ));
    }

    pub fn post_dnd_hud(&mut self, on: bool) {
        self.post_hud_toast(build_dnd_toast(on, Instant::now()));
    }

    pub fn set_dnd_active(&mut self, active: bool) {
        if self.dnd_active != active {
            self.dnd_active = active;
            self.render_dirty = true;
        }
    }

    pub fn post_ocr_hud(
        &mut self,
        word_count: usize,
        preview: &str,
        copied: bool,
        saved_to_shelf: bool,
    ) {
        self.post_hud_toast(build_ocr_toast(
            word_count,
            preview,
            copied,
            saved_to_shelf,
            Instant::now(),
        ));
    }

    pub fn post_awake_hud(&mut self, label: &str, active: bool) {
        self.post_hud_toast(build_awake_toast(label, active, Instant::now()));
    }

    pub fn set_awake_active(&mut self, active: bool) {
        if self.awake_active != active {
            self.awake_active = active;
            self.render_dirty = true;
        }
    }

    pub fn set_mic_usage(&mut self, state: MicUsageState) -> bool {
        if self.mic_usage != state {
            self.mic_usage = state;
            self.render_dirty = true;
            true
        } else {
            false
        }
    }

    pub fn post_mic_hud(&mut self, app_name: Option<&str>, muted: bool, force: bool) {
        if !force && self.expanded {
            return;
        }
        self.post_hud_toast(build_mic_toast(app_name, muted, Instant::now()));
    }

    pub fn set_audio_outputs(&mut self, outputs: Vec<AudioDeviceInfo>) {
        self.audio_outputs = outputs;
        self.output_scroll = clamp_output_scroll(self.output_scroll, self.audio_outputs.len());
        if self.output_picker_open {
            self.hits_dirty = true;
        }
        self.render_dirty = true;
    }

    pub fn is_output_picker_open(&self) -> bool {
        self.output_picker_open
    }

    fn close_output_picker(&mut self) {
        close_output_picker_state(
            &mut self.output_picker_open,
            &mut self.output_scroll,
            &mut self.hits_dirty,
            &mut self.render_dirty,
        );
    }

    pub fn post_toast(&mut self, title: String, subtitle: String, ms: u64) {
        self.post_hud_toast(build_generic_toast(title, subtitle, ms, Instant::now()));
    }

    /// Reload memos immediately after a memo-dialog or calendar edit.
    pub fn refresh_memos_from_disk(&mut self) {
        self.memo_store = crate::sys::memo::MemoStore::load_default();
        custom_pages::prune_memo_selection(&mut self.memo_selected, self.memo_store.memos());
        self.memo_reload_epoch = Instant::now();
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    /// Poll memo reminders every 5s and raise a toast when one is due.
    pub fn poll_memo_reminders(&mut self) -> bool {
        let now = Instant::now();
        if now.duration_since(self.memo_check_epoch) < Duration::from_secs(5) {
            return false;
        }
        self.memo_check_epoch = now;
        self.memo_store = crate::sys::memo::MemoStore::load_default();
        custom_pages::prune_memo_selection(&mut self.memo_selected, self.memo_store.memos());
        if self.memo_store.load_failed() {
            return false;
        }
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let now_parts = (
            st.wYear as i32,
            st.wMonth as u32,
            st.wDay as u32,
            st.wHour as u32,
            st.wMinute as u32,
        );
        let due = self.memo_store.due_reminders(now_parts);
        if due.is_empty() {
            return false;
        }
        let today_key = crate::sys::memo::date_key(now_parts.0, now_parts.1, now_parts.2);
        let mut posted = false;
        for id in due {
            let Some(memo) = self.memo_store.find(id).cloned() else {
                continue;
            };
            if self.post_reminder_toast(&memo) {
                posted = true;
            }
            let _ = self.memo_store.mark_fired(id, &today_key);
        }
        if posted {
            self.render_dirty = true;
        }
        posted
    }

    fn post_reminder_toast(&mut self, memo: &crate::sys::memo::Memo) -> bool {
        let mut subtitle = memo.text.clone();
        if memo.has_reminder() {
            let repeat = if memo.repeat == crate::sys::memo::RepeatMode::Daily {
                tr!("Daily")
            } else {
                tr!("Once")
            };
            subtitle.push_str(&format!(" · {} · {}", memo.time_label(), repeat));
        }
        self.post_toast(tr!("Memo reminder").into(), subtitle, 6000);
        true
    }

    fn notif_feed(&mut self) -> NotifFeedState<'_> {
        NotifFeedState {
            notif_history: &mut self.notif_history,
            next_notif_seq: &mut self.next_notif_seq,
            notif_scroll_spring: &mut self.notif_scroll_spring,
            notif_max_scroll: &mut self.notif_max_scroll,
            toast: &mut self.toast,
            notif_hover_anchor: &mut self.notif_hover_anchor,
        }
    }

    /// Records an incoming system notification into the scrollable Notifications history tab.
    /// Deduplicates by `notif.id` when `notif.id > 0` (and avoids back-to-back synthetic duplicates).
    /// Returns `true` and stamps `notif.event_id` when accepted; returns `false` if deduplicated.
    pub fn record_notification(&mut self, gfx: &GfxContext, notif: &mut SystemNotification) -> bool {
        if is_duplicate_notification(&self.notif_history, notif) {
            return false;
        }
        let avatar = notif
            .avatar_bgra
            .as_ref()
            .filter(|(w, h, pixels)| {
                *w > 0
                    && *h > 0
                    && pixels.len() == (*w as usize).saturating_mul(*h as usize).saturating_mul(4)
            })
            .and_then(|(w, h, pixels)| {
                gfx.load_bitmap_from_bgra(&self.surface.dc, *w, *h, pixels)
                    .ok()
            });
        let viewing_notifications =
            self.expanded && self.current_page() == IslandPage::Notifications && self.module_vis.alerts;
        if self
            .notif_feed()
            .record_notification(notif, viewing_notifications, avatar)
            .is_some()
        {
            self.render_dirty = true;
            true
        } else {
            false
        }
    }

    pub fn clear_notifications(&mut self) {
        self.notif_feed().clear_notifications();
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn unread_notification_count(&self) -> usize {
        self.notif_history.iter().filter(|e| e.unread).count()
    }

    fn mark_all_notifications_read(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.notif_history {
            if entry.unread {
                entry.unread = false;
                changed = true;
            }
        }
        if changed {
            self.render_dirty = true;
        }
        changed
    }

    /// Displays the floating toast banner for a notification without modifying `notif_history`.
    /// Callers must record arrivals once via `record_notification`.
    pub fn post_notification(&mut self, gfx: &GfxContext, notif: &SystemNotification) {
        self.close_output_picker();
        self.toast_avatar = notif
            .avatar_bgra
            .as_ref()
            .filter(|(w, h, pixels)| {
                *w > 0
                    && *h > 0
                    && pixels.len() == (*w as usize).saturating_mul(*h as usize).saturating_mul(4)
            })
            .and_then(|(w, h, pixels)| {
                gfx.load_bitmap_from_bgra(&self.surface.dc, *w, *h, pixels)
                    .ok()
            });
        let now = Instant::now();
        let hovering_pill = self
            .mouse_pos
            .map(|(mx, my)| point_in_rect(mx, my, self.pill_rect))
            .unwrap_or(false);
        self.notif_feed()
            .post_notification(notif, hovering_pill, now);
    }

    pub fn has_any_toast(&self) -> bool {
        self.toast.is_some()
    }

    pub fn has_notification_toast(&self) -> bool {
        self.toast.as_ref().is_some_and(IslandToast::is_notification)
    }

    pub fn dismiss_notification_toast(&mut self) {
        if self.has_notification_toast() {
            self.toast = None;
            self.toast_avatar = None;
            self.notif_hover_anchor = None;
            self.render_dirty = true;
        }
    }

    pub fn dismiss_toast(&mut self) {
        self.toast = None;
        self.toast_avatar = None;
        self.notif_hover_anchor = None;
        self.render_dirty = true;
    }

    pub fn move_page(&mut self, delta: isize) {
        let n = IslandPage::ALL.len() as isize;
        let step = if delta >= 0 { 1 } else { -1 };
        let mut cursor = self.page_index as isize;
        for _ in 0..IslandPage::ALL.len() {
            cursor = (cursor + step).rem_euclid(n);
            let candidate = IslandPage::ALL[cursor as usize];
            if self.module_vis.is_page_visible(candidate) {
                self.select_page(cursor as usize);
                return;
            }
        }
        self.select_page(IslandPage::HUB_INDEX);
    }

    pub fn sync_module_visibility(&mut self, cfg: &AppConfig) {
        let next_vis = IslandModuleVisibility::from_cfg(cfg);
        let next_show_media = cfg.widget_media.on_island();
        let next_show_weather = cfg.widget_weather.on_island();
        let next_show_timer = cfg.widget_timer.on_island();
        let next_show_awake = cfg.widget_awake.on_island();
        let next_show_ai = cfg.widget_ai.on_island();
        let next_show_shelf = cfg.widget_shelf.on_island();
        if next_vis != self.module_vis
            || next_show_media != self.show_idle_media
            || next_show_weather != self.show_idle_weather
            || next_show_timer != self.show_idle_timer
            || next_show_awake != self.show_idle_awake
            || next_show_ai != self.show_idle_ai
            || next_show_shelf != self.show_idle_shelf
        {
            self.module_vis = next_vis;
            self.show_idle_media = next_show_media;
            self.show_idle_weather = next_show_weather;
            self.show_idle_timer = next_show_timer;
            self.show_idle_awake = next_show_awake;
            self.show_idle_ai = next_show_ai;
            self.show_idle_shelf = next_show_shelf;
            self.hits_dirty = true;
            self.render_dirty = true;
        }
        self.reconcile_active_page();
    }

    fn reconcile_active_page(&mut self) {
        if reconcile_page_for_visibility(
            self.module_vis,
            &mut self.page_index,
            self.expanded,
            &mut self.dock_detail_page,
        ) {
            self.tab_lens_slot.target = self.page_index as f32;
            self.close_weather_search();
            self.close_output_picker();
            self.end_slider_drag(true);
            self.close_ticker_input();
            self.web_search_focused = false;
            self.hits.clear();
            self.hits_dirty = true;
            self.render_dirty = true;
        }
    }

    fn apply_page_transition(&mut self, next: usize) {
        if next != self.page_index {
            self.page_index = next;
            self.tab_lens_slot.target = next as f32;
            let page = self.current_page();
            if page != IslandPage::Weather {
                self.close_weather_search();
            }
            if page != IslandPage::Media {
                self.close_output_picker();
            }
            if page != IslandPage::Converter {
                self.end_slider_drag(true);
            }
            if page != IslandPage::Ticker {
                self.close_ticker_input();
            }
            if page == IslandPage::Search && self.expanded {
                self.focus_web_search();
            } else {
                self.web_search_focused = false;
            }
            if page == IslandPage::Notifications && self.expanded && self.module_vis.alerts {
                self.mark_all_notifications_read();
            }
            self.hits.clear();
            self.hits_dirty = true;
            self.render_dirty = true;
        } else if self.current_page() == IslandPage::Notifications
            && self.expanded
            && self.module_vis.alerts
        {
            self.mark_all_notifications_read();
        }
    }

    pub fn select_page(&mut self, idx: usize) {
        self.dock_detail_page = None;
        let next = resolve_hub_page_selection(self.module_vis, idx);
        self.apply_page_transition(next);
    }

    pub fn is_weather_search_open(&self) -> bool {
        self.weather_search_open
    }

    fn is_web_search_active(&self) -> bool {
        self.expanded && self.current_page() == IslandPage::Search && self.web_search_focused
    }

    /// Returns `true` when inline Weather city search, Instant Web Search, Ticker message
    /// input, or a custom island modal (API Key / stock / alert / AI chat) is actively
    /// accepting keyboard input.
    pub fn is_keyboard_input_active(&self) -> bool {
        self.is_custom_modal_open()
            || is_keyboard_input_active_state(
                self.weather_search_open,
                self.expanded,
                self.current_page(),
                self.web_search_focused,
            )
            || (self.expanded
                && self.current_page() == IslandPage::Ticker
                && self.ticker_ui.input_focused)
    }

    pub fn close_ticker_input(&mut self) {
        if self.ticker_ui.blur_input() {
            self.render_dirty = true;
        }
    }

    fn focus_web_search(&mut self) {
        self.web_search_focused = true;
        self.web_search_caret_epoch = Instant::now();
        self.web_search_caret_on = true;
        self.render_dirty = true;
    }

    pub fn close_web_search(&mut self) {
        if self.web_search_focused {
            self.web_search_focused = false;
            self.render_dirty = true;
        }
    }

    pub fn sync_weather_search(&mut self, state: &WeatherSearchState) {
        if weather_search_sync(
            &mut self.weather_search_open,
            &self.weather_search_query,
            &mut self.weather_search_results,
            &mut self.weather_search_loading,
            &mut self.weather_search_error,
            &mut self.weather_search_selected,
            &mut self.weather_search_version,
            state,
        ) {
            self.hits.clear();
            self.hits_dirty = true;
        }
    }

    pub fn close_weather_search(&mut self) {
        if weather_search_close(
            &mut self.weather_search_open,
            &mut self.weather_search_query,
            &mut self.weather_search_results,
            &mut self.weather_search_loading,
            &mut self.weather_search_error,
            &mut self.weather_search_selected,
            &mut self.weather_search_version,
        ) {
            self.hits.clear();
            self.hits_dirty = true;
        }
    }

    fn open_weather_search(&mut self) {
        let was_open = self.weather_search_open;
        self.weather_search_open = true;
        self.weather_search_selected = 0;
        self.weather_search_caret_epoch = Instant::now();
        self.weather_search_caret_on = true;
        if !was_open {
            self.weather_search_version = u64::MAX;
            self.hits.clear();
            self.hits_dirty = true;
        }
    }

    pub fn on_char(&mut self, ch: char) -> Option<IslandAction> {
        if self.is_custom_modal_open() {
            self.custom_modal_on_char(ch);
            return None;
        }
        if self.current_page() == IslandPage::Weather && self.weather_search_open {
            let act = weather_search_on_char(
                self.weather_search_open,
                &mut self.weather_search_query,
                &mut self.weather_search_results,
                &mut self.weather_search_loading,
                &mut self.weather_search_error,
                &mut self.weather_search_selected,
                ch,
            );
            if act.is_some() {
                self.hits.clear();
                self.hits_dirty = true;
                self.weather_search_caret_epoch = Instant::now();
                self.weather_search_caret_on = true;
            }
            return act;
        }

        if self.expanded && self.current_page() == IslandPage::Search {
            if !self.web_search_focused {
                self.web_search_focused = true;
            }
            if web_search_on_char(&mut self.web_search_query, ch) {
                self.web_search_caret_epoch = Instant::now();
                self.web_search_caret_on = true;
                self.hits_dirty = true;
                self.render_dirty = true;
            }
        } else if self.expanded
            && self.current_page() == IslandPage::Ticker
            && self.ticker_ui.input_focused
            && self.ticker_ui.on_char(ch)
        {
            self.hits_dirty = true;
            self.render_dirty = true;
        }
        None
    }

    pub fn on_key_down(&mut self, vk: u32) -> Option<IslandAction> {
        if self.is_custom_modal_open() {
            if vk == 0x08 {
                self.custom_modal_on_backspace();
                return None;
            }
            if vk == VK_ESCAPE {
                self.close_custom_modal();
                return None;
            }
            if vk == 0x0D {
                return self.handle_custom_hit(HitTarget::CustomModalConfirm);
            }
        }
        if self.current_page() == IslandPage::Weather && self.weather_search_open {
            let was_open = self.weather_search_open;
            let act = weather_search_on_key_down(
                &mut self.weather_search_open,
                &mut self.weather_search_query,
                &mut self.weather_search_results,
                &mut self.weather_search_loading,
                &mut self.weather_search_error,
                &mut self.weather_search_selected,
                &mut self.weather_search_version,
                vk,
            );
            if was_open && !self.weather_search_open {
                self.hits.clear();
                self.hits_dirty = true;
            } else if vk == VK_BACK && act.is_some() {
                self.hits.clear();
                self.hits_dirty = true;
                self.weather_search_caret_epoch = Instant::now();
                self.weather_search_caret_on = true;
            }
            return act;
        }

        if self.expanded && self.current_page() == IslandPage::Search {
            let (changed, action) = web_search_on_key_down(
                &mut self.web_search_query,
                &mut self.recent_web_searches,
                &mut self.web_search_focused,
                &mut self.expanded,
                vk,
            );
            if changed {
                self.web_search_caret_epoch = Instant::now();
                self.web_search_caret_on = true;
                self.hits_dirty = true;
                self.render_dirty = true;
            }
            return action;
        }

        if self.expanded
            && self.current_page() == IslandPage::Ticker
            && self.ticker_ui.input_focused
        {
            let (changed, submitted) = self.ticker_ui.on_key_down(vk, Instant::now());
            if submitted {
                self.expanded = false;
                self.page_index = IslandPage::HUB_INDEX;
                self.tab_lens_slot.target = self.page_index as f32;
                self.hits.clear();
                self.hits_dirty = true;
                self.render_dirty = true;
                return Some(IslandAction::TickerInputFocusChanged(false));
            }
            if changed {
                self.hits_dirty = true;
                self.render_dirty = true;
                if !self.ticker_ui.input_focused {
                    return Some(IslandAction::TickerInputFocusChanged(false));
                }
            }
        }

        None
    }

    /// 右键是否落在播放列表区域内(列表为空时 rect 仍有效,便于空列表也能导入)。
    pub fn music_list_hit(&self, x: f32, y: f32) -> bool {
        self.music_list_rect
            .is_some_and(|r| point_in_rect(x, y, r))
    }

    fn music_list_max_start(&self) -> Option<usize> {
        let visible = 3;
        if self.music_track_count > visible {
            Some(self.music_track_count.saturating_sub(visible))
        } else {
            Some(0)
        }
    }

    /// Handles mouse wheel scrolling inside Notifications and Shelf when scrollable;
    /// otherwise switches Dynamic Island pages cleanly. Returns `true` when state changed.
    pub fn on_wheel(&mut self, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let step_dir: isize = if delta > 0 { -1 } else { 1 };
        let over_upper_tabs = self.mouse_pos.is_some_and(|(_, my)| {
            my >= self.pill_rect.top && my <= self.pill_rect.top + CONTENT_TOP_OFFSET - 2.0
        });

        if self.expanded && self.toast.is_none() && !over_upper_tabs {
            match self.current_page() {
                IslandPage::Media
                    if self.output_picker_open
                        && self.audio_outputs.len() > AUDIO_OUTPUT_VISIBLE_ROWS =>
                {
                    if let Some(next) = scroll_output_offset(
                        self.output_scroll,
                        self.audio_outputs.len(),
                        step_dir,
                    ) {
                        self.output_scroll = next;
                        self.hits_dirty = true;
                        self.render_dirty = true;
                        return true;
                    }
                    return false;
                }
                IslandPage::Media if !self.output_picker_open && self.music_track_count > 3 => {
                    let over_list = self.mouse_pos.is_some_and(|(mx, my)| {
                        self.music_list_rect
                            .map(|r| point_in_rect(mx, my, r))
                            .unwrap_or(false)
                    });
                    if !over_list || self.music_list_rect.is_none() {
                        self.move_page(step_dir);
                        return true;
                    }
                    let Some(max_start) = self.music_list_max_start() else {
                        return false;
                    };
                    let next = (self.music_scroll as isize + step_dir)
                        .clamp(0, max_start as isize) as usize;
                    if next != self.music_scroll {
                        self.music_scroll = next;
                        self.hits_dirty = true;
                        self.render_dirty = true;
                        return true;
                    }
                    return false;
                }
                IslandPage::Notifications if self.notif_max_scroll > 0.5 => {
                    let next = (self.notif_scroll_spring.target + (step_dir as f32) * 48.0)
                        .clamp(0.0, self.notif_max_scroll);
                    self.notif_scroll_spring.target = next;
                    self.render_dirty = true;
                    return true;
                }
                IslandPage::Shelf if self.shelf_len > SHELF_VISIBLE_ROWS => {
                    self.scroll_shelf(step_dir);
                    self.render_dirty = true;
                    return true;
                }
                IslandPage::Converter if self.converter_ui.queue_max_scroll > 0.5 => {
                    if self.converter_ui.scroll_queue(step_dir) {
                        self.hits_dirty = true;
                        self.render_dirty = true;
                        return true;
                    }
                    return false;
                }
                IslandPage::QrTransfer if self.qr_ui.list_max_scroll > 0.5 => {
                    if self.qr_ui.scroll_list(step_dir) {
                        self.hits_dirty = true;
                        self.render_dirty = true;
                        return true;
                    }
                    return false;
                }
                IslandPage::ScreenTime
                    if self.screentime_most_used_mode == MostUsedMode::Apps
                        && self.screentime_data.top_apps.len() > SCREENTIME_VISIBLE_APPS =>
                {
                    let max_scroll = self
                        .screentime_data
                        .top_apps
                        .len()
                        .saturating_sub(SCREENTIME_VISIBLE_APPS);
                    let next = if step_dir < 0 {
                        self.screentime_scroll
                            .saturating_sub(step_dir.unsigned_abs())
                    } else {
                        self.screentime_scroll.saturating_add(step_dir as usize)
                    }
                    .min(max_scroll);
                    if next != self.screentime_scroll {
                        self.screentime_scroll = next;
                        self.render_dirty = true;
                        return true;
                    }
                    return false;
                }
                _ => {}
            }
        }

        if !self.expanded && self.toast.is_none() {
            let next_page = step_collapsed_page_with_modules(
                self.current_page(),
                step_dir,
                self.module_vis,
            );
            self.select_page(page_index_of(next_page));
            self.render_dirty = true;
            return true;
        }

        self.move_page(step_dir);
        self.render_dirty = true;
        true
    }

    pub fn select_shelf_page(&mut self) {
        self.select_page(IslandPage::SHELF_INDEX);
    }

    /// Expands the Dynamic Island directly to the specified `IslandPage` (Hub/Island-eligible).
    #[allow(dead_code)]
    pub fn open_to_page(&mut self, page: IslandPage) {
        self.dismiss_toast();
        self.is_hidden = false;
        self.hide_spring.target = 0.0;
        self.expanded = true;
        self.auto_expanded_for_drag = false;
        self.select_page(page_index_of(page));
        self.hits.clear();
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    /// Explicitly opens a Dock-accessible detail view (allowing Dock-only widgets without
    /// exposing them in Hub tiles, wheel cycling, or stale SelectPage inputs).
    fn open_to_dock_page(&mut self, page: IslandPage) -> bool {
        let Some((idx, dock_only_tag)) = resolve_dock_detail_open(self.module_vis, page) else {
            return false;
        };
        self.dismiss_toast();
        self.is_hidden = false;
        self.hide_spring.target = 0.0;
        self.expanded = true;
        self.auto_expanded_for_drag = false;
        self.dock_detail_page = dock_only_tag;
        self.apply_page_transition(idx);
        self.hits.clear();
        self.hits_dirty = true;
        self.render_dirty = true;
        true
    }

    /// Expands the Dynamic Island directly to the Media tab from a Dock widget click.
    pub fn expand_to_media(&mut self) -> bool {
        self.open_to_dock_page(IslandPage::Media)
    }

    /// Expands the Dynamic Island directly to the Weather tab from a Dock widget click.
    pub fn expand_to_weather(&mut self) -> bool {
        self.open_to_dock_page(IslandPage::Weather)
    }

    /// Expands the Dynamic Island directly to the Stock tab from a Dock widget click.
    pub fn expand_to_stock(&mut self) -> bool {
        self.open_to_dock_page(IslandPage::Stock)
    }

    /// Expands the Dynamic Island directly to the AI tab from a Dock widget click.
    pub fn expand_to_ai(&mut self) -> bool {
        self.open_to_dock_page(IslandPage::Ai)
    }

    /// Expands the Dynamic Island directly to the Shelf tab from a Dock widget click.
    pub fn expand_to_shelf(&mut self) -> bool {
        self.open_to_dock_page(IslandPage::Shelf)
    }

    /// Expands the Dynamic Island directly to the Timer tab from a Dock widget click.
    pub fn expand_to_timer(&mut self) -> bool {
        self.open_to_dock_page(IslandPage::Timer)
    }

    /// Expands the Dynamic Island to the Home Hub.
    #[allow(dead_code)]
    pub fn expand_to_hub(&mut self) {
        self.open_to_page(IslandPage::Hub);
    }

    /// Expands the Dynamic Island directly to the System Stats view.
    #[allow(dead_code)]
    pub fn expand_to_stats(&mut self) {
        self.open_to_page(IslandPage::Stats);
    }

    /// Expands the Dynamic Island directly to the File Converter view.
    #[allow(dead_code)]
    pub fn expand_to_converter(&mut self) {
        self.open_to_page(IslandPage::Converter);
    }

    pub fn set_battery_health(&mut self, health: BatteryHealth) {
        let health = merge_battery_health_preserving_live(self.battery_health, health, false);
        if self.battery_health != health {
            self.battery_health = health;
            if !health.has_battery {
                self.battery_details = None;
                self.battery_history = None;
            }
            if matches!(
                self.current_page(),
                IslandPage::Stats | IslandPage::Battery | IslandPage::Hub
            ) {
                self.render_dirty = true;
            }
        }
    }

    pub fn set_battery_telemetry(
        &mut self,
        health: BatteryHealth,
        details: Option<BatteryDetails>,
        history: Option<BatteryHistory7d>,
        connected_batteries: Vec<ConnectedBatteryDevice>,
    ) {
        let is_detailed = details.is_some() || history.is_some();
        let health = merge_battery_health_preserving_live(self.battery_health, health, is_detailed);
        let mut changed = false;
        if self.battery_health != health {
            self.battery_health = health;
            changed = true;
        }
        let next_connected =
            merge_connected_batteries(&self.connected_batteries, connected_batteries, is_detailed);
        if self.connected_batteries != next_connected {
            self.connected_batteries = next_connected;
            changed = true;
        }
        if !health.has_battery {
            if self.battery_details.take().is_some() {
                changed = true;
            }
            if self.battery_history.take().is_some() {
                changed = true;
            }
        } else {
            if details.is_some() && self.battery_details != details {
                self.battery_details = details;
                changed = true;
            }
            if history.is_some() && self.battery_history != history {
                self.battery_history = history;
                changed = true;
            }
        }
        if changed
            && matches!(
                self.current_page(),
                IslandPage::Stats | IslandPage::Battery | IslandPage::Hub
            )
        {
            self.render_dirty = true;
        }
    }

    pub fn sync_converter_and_ticker_config(&mut self, cfg: &AppConfig) {
        self.converter_ui
            .set_output_dir(cfg.converter_output_dir.as_deref().map(PathBuf::from));
        self.ticker_ui.sync_from_config(cfg);
        self.render_dirty = true;
    }

    pub fn set_converter_output_dir(&mut self, dir: Option<PathBuf>) {
        self.converter_ui.set_output_dir(dir);
        self.render_dirty = true;
    }

    pub fn set_converter_batch(&mut self, batch: ConvertBatchSnapshot) {
        if self.converter_ui.batch != batch {
            self.converter_ui.batch = batch;
            self.hits_dirty = true;
            self.render_dirty = true;
        }
    }

    pub fn add_converter_files(&mut self, paths: &[PathBuf]) -> usize {
        let added = self.converter_ui.add_files(paths);
        if added > 0 {
            self.hits_dirty = true;
            self.render_dirty = true;
        }
        added
    }

    pub fn open_converter_with_files(&mut self, paths: Vec<PathBuf>) {
        self.drag_in_progress = false;
        self.drag_onto_qr_page = false;
        self.auto_expanded_for_drag = false;
        self.drag_has_convertible = None;
        self.converter_ui.add_files(&paths);
        self.open_to_page(IslandPage::Converter);
    }

    pub fn set_qr_snapshot(&mut self, snap: QrSnapshot) {
        if self.qr_ui.snapshot != snap {
            self.qr_ui.set_snapshot(snap);
            self.hits_dirty = true;
            self.render_dirty = true;
        }
    }

    pub fn add_qr_staged_files(&mut self, paths: &[PathBuf]) -> usize {
        let added = self.qr_ui.add_staged_files(paths);
        if added > 0 {
            self.hits_dirty = true;
            self.render_dirty = true;
        }
        added
    }

    pub fn open_qr_with_send_files(&mut self, paths: Vec<PathBuf>) {
        self.drag_in_progress = false;
        self.drag_onto_qr_page = false;
        self.auto_expanded_for_drag = false;
        self.drag_has_convertible = None;
        self.qr_ui.set_mode(QrMode::Send);
        self.qr_ui.replace_staged_files(&paths);
        self.open_to_page(IslandPage::QrTransfer);
    }

    pub fn finish_qr_drop_keep_open(&mut self) {
        self.drag_in_progress = false;
        self.drag_onto_qr_page = false;
        self.auto_expanded_for_drag = false;
        self.drag_has_convertible = None;
        self.drag_drop_zone = DropZone::Shelf;
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn qr_staged_paths(&self) -> &[PathBuf] {
        &self.qr_ui.staged_paths
    }

    pub fn qr_selected_mode(&self) -> QrMode {
        self.qr_ui.selected_mode
    }

    pub fn mark_qr_received_added_to_shelf(&mut self, path: &std::path::Path) {
        self.qr_ui.mark_added_to_shelf(path);
        self.render_dirty = true;
    }

    pub(super) fn drag_allows_convert(&self) -> bool {
        self.drag_has_convertible.unwrap_or(false)
    }

    pub fn update_drag_cursor(&mut self, cursor_dip: Option<(f32, f32)>) -> bool {
        if !self.drag_in_progress {
            return false;
        }
        if self.drag_onto_qr_page {
            return false;
        }
        let next = drop_zone_for_cursor(self.pill_rect, cursor_dip, self.drag_allows_convert());
        if next != self.drag_drop_zone {
            self.drag_drop_zone = next;
            self.render_dirty = true;
            true
        } else {
            false
        }
    }

    pub fn resolve_file_drop(
        &self,
        paths: &[PathBuf],
        has_convertible: bool,
        drop_dip: Option<(f32, f32)>,
    ) -> DropRoute {
        if self.drag_onto_qr_page {
            let files: Vec<PathBuf> = paths.iter().take(MAX_QR_SEND_FILES).cloned().collect();
            if !files.is_empty() {
                return DropRoute::QrDrop(files);
            }
            return DropRoute::Shelf;
        }
        resolve_drop_route_at_point(self.pill_rect, paths, has_convertible, drop_dip)
    }

    /// Returns `(running, formatted_mmss, remaining_fraction)` for the Focus Timer.
    pub fn timer_status_snapshot(&self) -> (bool, String, f32) {
        let rem = self.timer.remaining_at(Instant::now());
        let frac = (rem as f32 / self.timer.total_secs.max(1) as f32).clamp(0.0, 1.0);
        (self.timer.running, format_mmss(rem), frac)
    }

    pub fn expand_to_shelf_for_drag(
        &mut self,
        has_convertible: bool,
        cursor_dip: Option<(f32, f32)>,
    ) {
        self.drag_in_progress = true;
        self.drag_has_convertible = Some(has_convertible);
        // Dropping additional files directly onto the expanded QR Drop page appends to Send
        if self.expanded && self.current_page() == IslandPage::QrTransfer && self.toast.is_none() {
            self.drag_onto_qr_page = true;
            self.drag_drop_zone = DropZone::QrDrop;
            self.auto_expanded_for_drag = false;
            self.render_dirty = true;
            return;
        }
        self.drag_onto_qr_page = false;
        let target_x0 = (self.host_w - DRAG_OVERLAY_W) * 0.5;
        let target_rect = rect_f(target_x0, TOP_MARGIN, DRAG_OVERLAY_W, DRAG_OVERLAY_H);
        self.drag_drop_zone = drop_zone_for_cursor(target_rect, cursor_dip, has_convertible);
        self.dismiss_toast();
        self.close_weather_search();
        self.close_web_search();
        self.close_ticker_input();
        self.close_output_picker();
        self.end_slider_drag(true);
        if apply_drag_enter(
            &mut self.expanded,
            &mut self.page_index,
            &mut self.auto_expanded_for_drag,
        ) {
            self.tab_lens_slot.target = self.page_index as f32;
            self.hits.clear();
            self.hits_dirty = true;
        }
        self.render_dirty = true;
    }

    pub fn collapse_after_drag_leave_if_auto(&mut self) {
        self.drag_in_progress = false;
        self.drag_onto_qr_page = false;
        self.drag_drop_zone = DropZone::Shelf;
        self.drag_has_convertible = None;
        if apply_drag_leave(&mut self.expanded, &mut self.auto_expanded_for_drag) {
            self.close_weather_search();
            self.close_web_search();
            self.close_ticker_input();
            self.close_output_picker();
            self.end_slider_drag(true);
            self.hits.clear();
            self.hits_dirty = true;
        }
        self.render_dirty = true;
    }

    pub fn finish_shelf_drop(&mut self) {
        self.collapse_after_drag_leave_if_auto();
    }

    pub fn drag_hover_active(&self) -> bool {
        self.auto_expanded_for_drag
    }

    pub fn is_drag_active(&self) -> bool {
        self.drag_in_progress || self.drag_hover_active()
    }

    pub fn show_shelf_toast(&mut self, title: &str, subtitle: &str) {
        self.auto_expanded_for_drag = false;
        self.post_toast(title.to_owned(), subtitle.to_owned(), 2500);
    }

    pub fn scroll_shelf(&mut self, delta: isize) {
        let max_scroll = self.shelf_len.saturating_sub(SHELF_VISIBLE_ROWS);
        let next = if delta < 0 {
            self.shelf_scroll.saturating_sub(delta.unsigned_abs())
        } else {
            self.shelf_scroll.saturating_add(delta as usize)
        };
        self.shelf_scroll = next.min(max_scroll);
    }

    fn sync_shelf_bitmaps(&mut self, gfx: &GfxContext, shelf: &ShelfStore) {
        if shelf.version() == self.shelf_version {
            return;
        }
        self.shelf_version = shelf.version();
        self.shelf_bitmaps.clear();

        for item in shelf.items().iter().take(ISLAND_SHELF_VISIBLE_MAX) {
            let pixels = match &item.kind {
                ShelfKind::Image {
                    thumb_w,
                    thumb_h,
                    thumb_bgra,
                    ..
                } => (*thumb_w > 0
                    && *thumb_h > 0
                    && thumb_bgra.len() == (*thumb_w as usize) * (*thumb_h as usize) * 4)
                    .then_some((*thumb_w, *thumb_h, thumb_bgra.as_slice())),
                ShelfKind::File {
                    icon: Some(icon), ..
                } => (icon.width > 0
                    && icon.height > 0
                    && icon.bgra.len() == (icon.width as usize) * (icon.height as usize) * 4)
                    .then_some((icon.width, icon.height, icon.bgra.as_slice())),
                _ => None,
            };
            if let Some((w, h, bgra)) = pixels {
                if let Ok(bmp) = gfx.load_bitmap_from_bgra(&self.surface.dc, w, h, bgra) {
                    self.shelf_bitmaps.insert(item.id, bmp);
                }
            }
        }
    }

    pub fn handle_click(&mut self, x: f32, y: f32) -> Option<IslandAction> {
        if self.is_custom_modal_open() {
            if let Some(hit) = self.hits.iter().rev().find(|h| {
                x >= h.rect.left && x <= h.rect.right && y >= h.rect.top && y <= h.rect.bottom
            }) {
                if let Some(action) = self.handle_custom_hit(hit.target.clone()) {
                    return Some(action);
                }
            }
            return None;
        }
        let target = resolve_island_click(
            x,
            y,
            self.expanded,
            self.toast.is_some(),
            self.hits_dirty,
            self.pill_rect,
            &self.hits,
        )?;
        match target {
            HitTarget::DismissNotifHistory(seq_id) => {
                let dismissed = self
                    .notif_history
                    .iter()
                    .find(|e| e.seq_id == seq_id)
                    .map(|e| (e.seq_id, e.app_name.clone(), e.notif_id));
                self.notif_history.retain(|e| e.seq_id != seq_id);
                self.hits_dirty = true;
                self.render_dirty = true;
                dismissed.map(|(seq_id, app_name, notif_id)| {
                    IslandAction::NotificationHistoryDismissed {
                        seq_id,
                        app_name,
                        notif_id,
                    }
                })
            }
            HitTarget::ClearNotifHistory => {
                self.clear_notifications();
                Some(IslandAction::NotificationHistoryCleared)
            }
            HitTarget::SelectAiProvider(idx) => {
                self.ai_provider_index = idx % AiProvider::ALL.len();
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::ClearWebSearchQuery => {
                self.web_search_query.clear();
                self.focus_web_search();
                self.hits_dirty = true;
                Some(IslandAction::WebSearchFocusChanged(true))
            }
            HitTarget::SubmitWebSearch => {
                let q = self.web_search_query.trim().to_string();
                if q.is_empty() {
                    self.focus_web_search();
                    Some(IslandAction::WebSearchFocusChanged(true))
                } else {
                    push_recent_web_search(&mut self.recent_web_searches, &q);
                    self.web_search_query.clear();
                    self.web_search_focused = false;
                    self.expanded = false;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                    Some(IslandAction::WebSearch(q))
                }
            }
            HitTarget::RunRecentWebSearch(term) => {
                push_recent_web_search(&mut self.recent_web_searches, &term);
                self.web_search_query.clear();
                self.web_search_focused = false;
                self.expanded = false;
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::WebSearch(term))
            }
            HitTarget::ToggleAudioOutputPicker => toggle_output_picker_state(
                &mut self.output_picker_open,
                &mut self.output_scroll,
                &mut self.hits_dirty,
                &mut self.render_dirty,
            ),
            HitTarget::ToggleMicMute => Some(IslandAction::ToggleMicMute),
            HitTarget::SelectStatsMetric(metric) => {
                if self.stats_selected_metric != metric {
                    self.stats_selected_metric = metric;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::ConverterSetFormat(fmt) => {
                if self.converter_ui.format != fmt {
                    self.converter_ui.format = fmt;
                    if fmt == ConvertFormat::Png {
                        self.end_slider_drag(true);
                    }
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::ConverterQualityRail(rail) => {
                if self
                    .converter_ui
                    .set_quality_pct(quality_pct_from_x(x, rail))
                {
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::ConverterSetSize(sz) => {
                if self.converter_ui.size != sz {
                    self.converter_ui.size = sz;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::ConverterToggleStripMetadata => {
                self.converter_ui.strip_metadata = !self.converter_ui.strip_metadata;
                self.render_dirty = true;
                None
            }
            HitTarget::ConverterAddFile(path) => {
                self.converter_ui.add_files(&[path]);
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::ConverterRemoveAt(idx) => {
                if self.converter_ui.remove_at(idx) {
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::ConverterClear => {
                self.converter_ui.clear_all();
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::ClearConvertBatch)
            }
            HitTarget::TickerApplyPreset(preset, icon) => {
                self.ticker_ui.draft_text = preset.to_string();
                self.ticker_ui.icon = icon;
                self.ticker_ui.caret_epoch = Instant::now();
                self.ticker_ui.caret_on = true;
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::SetTickerIcon(icon))
            }
            HitTarget::TickerIcon(icon) => {
                self.ticker_ui.icon = icon;
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::SetTickerIcon(icon))
            }
            HitTarget::TickerAccent(accent) => {
                self.ticker_ui.accent = accent;
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::SetTickerAccent(accent))
            }
            HitTarget::TickerClearDraft => {
                self.ticker_ui.draft_text.clear();
                self.ticker_ui.focus_input();
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::TickerInputFocusChanged(true))
            }
            HitTarget::TickerSetTimerPreset(mins_opt) => {
                let changed_mins = self.ticker_ui.set_timer_preset(mins_opt);
                self.hits_dirty = true;
                self.render_dirty = true;
                changed_mins.map(IslandAction::SetTickerDefaultMins)
            }
            HitTarget::TickerStepMins(delta) => {
                let mins = self.ticker_ui.step_duration(delta);
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::SetTickerDefaultMins(mins))
            }
            HitTarget::TickerShow => {
                if self.ticker_ui.start_at(Instant::now()) {
                    self.expanded = false;
                    self.page_index = IslandPage::HUB_INDEX;
                    self.tab_lens_slot.target = self.page_index as f32;
                    self.hits.clear();
                    self.hits_dirty = true;
                    self.render_dirty = true;
                    return Some(IslandAction::TickerInputFocusChanged(false));
                }
                None
            }
            HitTarget::TickerStop => {
                self.ticker_ui.stop();
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::ScreenTimeSetRange(range) => {
                if self.screentime_range != range || self.screentime_offset != 0 {
                    self.screentime_range = range;
                    self.screentime_offset = 0;
                    self.screentime_scroll = 0;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::ScreenTimeStepOffset(delta) => {
                let next = (self.screentime_offset + delta).min(0);
                if next != self.screentime_offset {
                    self.screentime_offset = next;
                    self.screentime_scroll = 0;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::ScreenTimeSetMostUsedMode(mode) => {
                if self.screentime_most_used_mode != mode {
                    self.screentime_most_used_mode = mode;
                    self.screentime_scroll = 0;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::AiSetActivityRange(range) => {
                if self.ai_activity_range != range {
                    self.ai_activity_range = range;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                None
            }
            HitTarget::AiToggleAccountBar => {
                self.ai_account_bar_open = !self.ai_account_bar_open;
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::ShelfShareQr => {
                self.qr_ui.set_mode(QrMode::Send);
                self.open_to_page(IslandPage::QrTransfer);
                Some(IslandAction::ShelfShareQr)
            }
            HitTarget::QrSelectMode(mode) => {
                let was_active_receive =
                    self.qr_ui.is_active() && self.qr_ui.snapshot.mode == QrMode::Receive;
                self.qr_ui.set_mode(mode);
                self.hits_dirty = true;
                self.render_dirty = true;
                match mode {
                    QrMode::Receive => {
                        if !(self.qr_ui.is_active() && self.qr_ui.snapshot.mode == QrMode::Receive)
                        {
                            Some(IslandAction::QrStartReceive)
                        } else {
                            None
                        }
                    }
                    QrMode::Send => {
                        if was_active_receive {
                            Some(IslandAction::QrStop)
                        } else {
                            None
                        }
                    }
                }
            }
            HitTarget::QrRetry => {
                self.hits_dirty = true;
                self.render_dirty = true;
                match self.qr_ui.selected_mode {
                    QrMode::Receive => Some(IslandAction::QrStartReceive),
                    QrMode::Send => {
                        if !self.qr_ui.staged_paths.is_empty() {
                            Some(IslandAction::QrStartSend(self.qr_ui.staged_paths.clone()))
                        } else {
                            Some(IslandAction::QrStop)
                        }
                    }
                }
            }
            HitTarget::QrAddShelfFile(path) => {
                self.hits_dirty = true;
                self.render_dirty = true;
                if self.qr_ui.is_active_send() {
                    Some(IslandAction::QrAddSendPaths(vec![path]))
                } else {
                    self.qr_ui.add_staged_files(&[path]);
                    None
                }
            }
            HitTarget::QrRemoveStaged(idx) => {
                if self.qr_ui.remove_staged_at(idx) {
                    self.hits_dirty = true;
                    self.render_dirty = true;
                    return Some(IslandAction::QrStop);
                }
                None
            }
            HitTarget::QrClearSend => {
                self.qr_ui.clear_staged();
                self.hits_dirty = true;
                self.render_dirty = true;
                Some(IslandAction::QrClearSendFiles)
            }
            target @ (HitTarget::CustomBlocker
            | HitTarget::CustomModalCancel
            | HitTarget::CustomModalConfirm
            | HitTarget::CustomModalDropdownToggle
            | HitTarget::CustomModalGlobalToggle
            | HitTarget::CustomModalProvider(_)
            | HitTarget::CustomModalProviderFilterToggle
            | HitTarget::CustomModalKeyField
            | HitTarget::CustomModalHighField
            | HitTarget::CustomModalLowField
            | HitTarget::CustomModalPctUpField
            | HitTarget::CustomModalPctDownField
            | HitTarget::CustomModalKlinePeriod(_)
            | HitTarget::CustomModalKlinePrevStock
            | HitTarget::CustomModalKlineNextStock
            | HitTarget::CustomModalKlineRetry
            | HitTarget::CustomDeleteSelectedMemos
            | HitTarget::CustomAddApiKey
            | HitTarget::CustomRefreshApiBalances
            | HitTarget::CustomSelectApiKey(_)
            | HitTarget::CustomRemoveApiKey(_)
            | HitTarget::CustomOpenApiDashboard(_)
            | HitTarget::CustomOpenAiChat
            | HitTarget::CustomModalChatConfigToggle
            | HitTarget::CustomModalChatClear
            | HitTarget::CustomModalChatBaseUrlField
            | HitTarget::CustomModalChatApiKeyField
            | HitTarget::CustomModalChatModelField
            | HitTarget::CustomModalChatInputField
            | HitTarget::CustomModalChatSend
            | HitTarget::CustomModalChatConfigSave) => {
                return self.handle_custom_hit(target);
            }
            HitTarget::External(action) => {
                match action {
                    IslandAction::DismissToast => {
                        self.dismiss_toast();
                    }
                    IslandAction::OpenNotificationsFromToast => {
                        if !self.module_vis.alerts {
                            // Guard stale action after Alerts was hidden: never expand Hub
                            // or mark notifications read.
                            return None;
                        }
                        self.dismiss_toast();
                        self.expanded = true;
                        self.select_page(page_index_of(IslandPage::Notifications));
                        self.mark_all_notifications_read();
                        self.hits.clear();
                        self.hits_dirty = true;
                        self.render_dirty = true;
                    }
                    IslandAction::TriggerAppUpdate => {
                        self.dismiss_toast();
                        self.render_dirty = true;
                    }
                    IslandAction::OpenAppSettings => {
                        self.expanded = false;
                        self.close_weather_search();
                        self.close_web_search();
                        self.close_ticker_input();
                        self.close_output_picker();
                        self.end_slider_drag(true);
                        self.hits.clear();
                        self.hits_dirty = true;
                        self.render_dirty = true;
                    }
                    IslandAction::SelectPage(idx) => {
                        let was_kb_focused = self.is_keyboard_input_active();
                        self.select_page(idx);
                        let now_web_focused = self.is_web_search_active();
                        if now_web_focused && !was_kb_focused {
                            return Some(IslandAction::WebSearchFocusChanged(true));
                        }
                        if was_kb_focused && !self.is_keyboard_input_active() {
                            return Some(IslandAction::WebSearchFocusChanged(false));
                        }
                    }
                    IslandAction::SetTickerFont(font) => {
                        self.ticker_ui.font = font;
                        self.render_dirty = true;
                    }
                    IslandAction::SetTickerMotion(motion) => {
                        self.ticker_ui.motion = motion;
                        self.ticker_ui.marquee_offset_dip = 0.0;
                        self.render_dirty = true;
                    }
                    IslandAction::SetTickerIcon(icon) => {
                        self.ticker_ui.icon = icon;
                        self.render_dirty = true;
                    }
                    IslandAction::SetTickerAccent(accent) => {
                        self.ticker_ui.accent = accent;
                        self.render_dirty = true;
                    }
                    IslandAction::SetTickerDefaultMins(mins) => {
                        self.ticker_ui.duration_mins = mins.clamp(1, 240);
                        self.ticker_ui.untimed = false;
                        self.render_dirty = true;
                    }
                    IslandAction::TickerInputFocusChanged(true) => {
                        self.ticker_ui.focus_input();
                        self.render_dirty = true;
                    }
                    IslandAction::TickerInputFocusChanged(false) => {
                        self.close_ticker_input();
                    }
                    IslandAction::WebSearchFocusChanged(true) => {
                        self.focus_web_search();
                    }
                    IslandAction::WebSearchFocusChanged(false) => {
                        self.close_web_search();
                    }
                    IslandAction::WeatherSearchFocusChanged(true) => {
                        self.open_weather_search();
                    }
                    IslandAction::WeatherSearchFocusChanged(false) => {
                        self.close_weather_search();
                    }
                    IslandAction::SearchWeatherLocations(ref q) if q.is_empty() => {
                        self.weather_search_query.clear();
                        self.weather_search_results.clear();
                        self.weather_search_loading = false;
                        self.weather_search_error = None;
                        self.weather_search_selected = 0;
                        self.weather_search_caret_epoch = Instant::now();
                        self.weather_search_caret_on = true;
                        self.hits_dirty = true;
                    }
                    IslandAction::SelectWeatherLocation(_)
                        if !weather_search_can_select(
                            self.weather_search_loading,
                            &self.weather_search_results,
                        ) =>
                    {
                        return None;
                    }
                    IslandAction::SelectWeatherLocation(_)
                    | IslandAction::ResetWeatherLocationAuto => {
                        self.close_weather_search();
                    }
                    IslandAction::SelectAudioOutput(_) => {
                        self.close_output_picker();
                    }
                    IslandAction::ToggleExpand if self.expanded => {
                        if self.weather_search_open {
                            self.close_weather_search();
                        }
                        if self.web_search_focused {
                            self.close_web_search();
                        }
                        self.close_ticker_input();
                        self.close_output_picker();
                        self.end_slider_drag(true);
                        // Keep Island-visible pages selected so collapsing minimizes into their
                        // compact pill; return Dock-only detail views cleanly to Hub.
                        if !self.module_vis.is_page_visible(self.current_page()) {
                            self.select_page(IslandPage::HUB_INDEX);
                        }
                    }
                    IslandAction::ToggleExpand if !self.expanded => {
                        if self.ticker_ui.is_active()
                            && self.toast.is_none()
                            && !self.drag_in_progress
                        {
                            self.select_page(page_index_of(IslandPage::Ticker));
                        } else if self.current_page() == IslandPage::Notifications
                            && self.module_vis.alerts
                        {
                            self.mark_all_notifications_read();
                        } else if self.current_page() == IslandPage::Search {
                            self.focus_web_search();
                        }
                    }
                    IslandAction::OpenSystemMonitor => {
                        self.expanded = false;
                        self.close_weather_search();
                        self.close_web_search();
                        self.close_ticker_input();
                        self.close_output_picker();
                        self.end_slider_drag(true);
                        self.hits.clear();
                        self.hits_dirty = true;
                        self.render_dirty = true;
                    }
                    _ => {}
                }
                Some(action)
            }
        }
    }

    fn target_size(
        &self,
        media: &MediaSnapshot,
        weather: &WeatherSnapshot,
        use_24h: bool,
    ) -> (f32, f32, f32) {
        if let Some(ref t) = self.toast {
            let (w, h) = toast_target_size(t);
            return (w, h, TOP_MARGIN);
        }
        if self.drag_in_progress && !self.drag_onto_qr_page {
            return (DRAG_OVERLAY_W, DRAG_OVERLAY_H, TOP_MARGIN);
        }
        if self.expanded {
            let page = self.current_page();
            let w = expanded_width_for_page(page);
            let h = if page == IslandPage::Hub {
                hub_expanded_height_for_count(self.module_vis.visible_hub_count())
            } else {
                expanded_height_for_page(
                    page,
                    self.output_picker_open,
                    self.audio_outputs.len(),
                )
            };
            return (w, h, TOP_MARGIN);
        }
        if let Some(active_text) = self.ticker_ui.active_text.as_deref() {
            if !active_text.is_empty() {
                return ticker_idle_pill_target_size(
                    active_text,
                    self.ticker_ui.expires_at.is_some(),
                    self.mouse_pos.is_some(),
                );
            }
        }
        if self.is_compact_timer_pill(media) {
            return (188.0, 38.0, TOP_MARGIN);
        }
        if self.is_idle_pill(media) {
            return idle_pill_target_size_full(
                weather.has_data && self.show_idle_weather,
                self.unread_notification_count() > 0,
                self.dnd_active,
                self.awake_active && self.show_idle_awake,
                self.update_available,
                self.mic_usage.active,
                self.mouse_pos.is_some(),
                use_24h,
            );
        }
        (COMPACT_W, COMPACT_H, TOP_MARGIN)
    }

    fn compact_mode_is_idle_pill(&self, media: &MediaSnapshot) -> bool {
        let page = self.current_page();
        let show_compact_media = if page == IslandPage::Hub {
            media.is_playing
        } else {
            media.has_session
        };
        let hidden_ai_or_shelf = self.toast.is_none()
            && !(self.timer.running && self.show_idle_timer)
            && ((page == IslandPage::Ai && !self.show_idle_ai)
                || (page == IslandPage::Shelf && !self.show_idle_shelf));
        hidden_ai_or_shelf
            || compact_mode_shows_idle_pill(
                self.toast.is_some(),
                self.timer.running,
                self.show_idle_timer,
                page,
                show_compact_media,
                self.show_idle_media,
                self.show_idle_weather,
            )
    }

    fn compact_mode_is_timer_pill(&self, media: &MediaSnapshot) -> bool {
        let page = self.current_page();
        let show_compact_media = if page == IslandPage::Hub {
            media.is_playing
        } else {
            media.has_session
        };
        let fallback_ai_or_shelf = self.toast.is_none()
            && self.show_idle_timer
            && self.timer.running
            && ((page == IslandPage::Ai && !self.show_idle_ai)
                || (page == IslandPage::Shelf && !self.show_idle_shelf));
        fallback_ai_or_shelf
            || compact_mode_shows_timer_pill(
                self.toast.is_some(),
                self.timer.running,
                self.show_idle_timer,
                page,
                show_compact_media,
                self.show_idle_media,
                self.show_idle_weather,
            )
    }

    fn is_idle_pill(&self, media: &MediaSnapshot) -> bool {
        !self.expanded && self.compact_mode_is_idle_pill(media)
    }

    fn is_compact_timer_pill(&self, media: &MediaSnapshot) -> bool {
        !self.expanded && self.compact_mode_is_timer_pill(media)
    }

    /// Returns `(spring_animating, wave_active, timer_redraw)`:
    /// - `spring_animating`: requires smooth 60fps VSync (`DwmFlush`)
    /// - `wave_active`: gentle ~18fps equalizer tick when playing on Media page
    /// - `timer_redraw`: 1-Hz timer / caret blink / internal state redraw
    pub fn tick(
        &mut self,
        dt: f32,
        media: &MediaSnapshot,
        weather: &WeatherSnapshot,
        dock_hidden: bool,
        cursor_at_top_edge: bool,
    ) -> (bool, bool, bool) {
        let mut animating = false;
        let (completed, timer_redraw) = self.timer.advance(Instant::now());
        if completed {
            self.post_toast(
                "Timer Complete".into(),
                "Focus session finished".into(),
                4000,
            );
            if self.alarm_enabled {
                crate::sys::alarm::play_timer_alarm(&self.alarm_sound);
            }
            if self.alarm_flash {
                self.alarm_flash_until = Some(Instant::now() + Duration::from_secs(3));
            }
            animating = true;
        }

        let now = Instant::now();
        let hovering_pill = self
            .mouse_pos
            .map(|(mx, my)| point_in_rect(mx, my, self.pill_rect))
            .unwrap_or(false);
        if tick_toast_expiry(
            &mut self.toast,
            hovering_pill,
            now,
            &mut self.notif_hover_anchor,
        ) {
            self.dismiss_toast();
            animating = true;
        }

        // Resolve Dynamic Island auto-hide according to visibility_mode (with configurable hover-leave grace delay)
        let hovering_or_edge = self.mouse_pos.is_some() || cursor_at_top_edge;
        let has_live_activity = island_has_live_activity(
            media.is_playing,
            self.timer.running,
            self.mic_usage.active,
            self.is_drag_active(),
        ) || self.ticker_ui.is_active();
        let want_hide = resolve_island_auto_hide(
            self.visibility_mode,
            dock_hidden,
            has_live_activity,
            self.expanded,
            self.toast.is_some(),
            hovering_or_edge,
            self.hover_hide_delay_ms,
            now,
            &mut self.was_hovering_or_edge,
            &mut self.hide_grace_until,
        );
        self.is_hidden = want_hide;
        self.hide_spring.target = if want_hide { 1.0 } else { 0.0 };
        if self.hide_spring.step(dt) {
            animating = true;
        }

        let (tw, th, ty) = self.target_size(media, weather, false);

        self.width_spring.target = tw;
        self.height_spring.target = th;
        self.top_y_spring.target = ty;
        self.expand_alpha.target = if self.expanded && self.toast.is_none() {
            1.0
        } else {
            0.0
        };
        self.tab_lens_slot.target = self.page_index as f32;

        if self.width_spring.step(dt) {
            animating = true;
        }
        if self.height_spring.step(dt) {
            animating = true;
        }
        if self.top_y_spring.step(dt) {
            animating = true;
        }
        if self.expand_alpha.step(dt) {
            animating = true;
        }
        if self.tab_lens_slot.step(dt) {
            animating = true;
        }
        if self.notif_scroll_spring.step(dt) {
            animating = true;
        }

        // Auto-sync page-bound modes
        self.reconcile_active_page();
        if !self.expanded || self.current_page() != IslandPage::Weather || self.toast.is_some() {
            self.close_weather_search();
        }
        if !self.expanded || self.current_page() != IslandPage::Search || self.toast.is_some() {
            self.web_search_focused = false;
        }
        if !self.expanded || self.current_page() != IslandPage::Ticker || self.toast.is_some() {
            self.ticker_ui.blur_input();
        }
        if !self.expanded
            || self.current_page() != IslandPage::Converter
            || self.toast.is_some()
            || self.converter_ui.batch.working
            || self.converter_ui.format == ConvertFormat::Png
        {
            self.end_slider_drag(true);
        }
        if !self.expanded || self.current_page() != IslandPage::Media || self.toast.is_some() {
            self.close_output_picker();
        }
        if self.expanded
            && self.current_page() == IslandPage::Notifications
            && self.module_vis.alerts
            && self.toast.is_none()
        {
            self.mark_all_notifications_read();
        }

        // Smooth 5-bar waveform ticks at ~18fps when live Now Playing waveform is visible
        let wave_active = should_animate_media_waveform(
            self.effectively_visible,
            self.hide_spring.value < 0.98,
            media.is_playing,
            self.toast.is_none() && !self.drag_in_progress,
            self.expanded,
            self.current_page(),
            self.show_idle_media,
            self.ticker_ui.is_active(),
            self.compact_mode_is_timer_pill(media),
            self.compact_mode_is_idle_pill(media),
        );
        if wave_active {
            self.wave_phase += dt * 7.2;
        }

        let mut caret_redraw = false;
        if self.hide_spring.value < 0.98 {
            if self.weather_search_open {
                let caret_on = (self.weather_search_caret_epoch.elapsed().as_millis()
                    / SEARCH_CARET_BLINK_MS)
                    .is_multiple_of(2);
                if caret_on != self.weather_search_caret_on {
                    self.weather_search_caret_on = caret_on;
                    caret_redraw = true;
                }
            }
            if self.is_web_search_active() {
                let caret_on = (self.web_search_caret_epoch.elapsed().as_millis()
                    / SEARCH_CARET_BLINK_MS)
                    .is_multiple_of(2);
                if caret_on != self.web_search_caret_on {
                    self.web_search_caret_on = caret_on;
                    caret_redraw = true;
                }
            }
        }

        if self.converter_ui.poll_metadata() {
            self.render_dirty = true;
        }
        if self.qr_ui.poll_metadata() {
            self.render_dirty = true;
        }

        // Subtle refractive prism shimmer only while batch conversion is actively running and visible
        if self.effectively_visible
            && self.hide_spring.value < 0.98
            && !self.is_hidden
            && self.expanded
            && self.current_page() == IslandPage::Converter
            && self.converter_ui.batch.working
            && self.toast.is_none()
            && !self.drag_in_progress
        {
            self.converter_ui.prism_phase += dt * 3.2;
            animating = true;
        }

        // Ticker auto-expiry, 1-Hz countdown redraw, caret blink, and 60Hz Marquee (strictly gated)
        let (ticker_anim, ticker_redraw) = self.ticker_ui.advance(
            dt,
            now,
            self.expanded,
            self.current_page() == IslandPage::Ticker,
            self.effectively_visible,
            self.is_hidden || self.hide_spring.value >= 0.98,
            self.toast.is_some() || self.drag_in_progress,
        );
        if ticker_anim {
            animating = true;
        }

        let dirty = std::mem::take(&mut self.render_dirty);
        (
            animating,
            wave_active,
            timer_redraw || caret_redraw || ticker_redraw || dirty,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        media: &MediaSnapshot,
        audio: AudioState,
        ai: &AiQuotaManager,
        weather: &WeatherSnapshot,
        shelf: &ShelfStore,
        stats: &SystemSnapshot,
        battery: &BatteryHealth,
        update_status: &UpdateStatus,
    ) {
        self.set_visibility_mode(cfg.island_visibility_mode);
        self.set_hover_hide_delay_ms(cfg.island_hover_hide_delay_ms);
        self.update_available = matches!(update_status, UpdateStatus::Available(_));
        self.sync_module_visibility(cfg);
        self.sync_shelf_bitmaps(gfx, shelf);
        if self.expanded
            && self.current_page() == IslandPage::ScreenTime
            && self.screentime_icons.sync_for_rows(
                gfx,
                &self.surface.dc,
                &self.screentime_data.top_apps,
            )
        {
            self.render_dirty = true;
        }
        self.converter_ui.poll_metadata();
        self.qr_ui.poll_metadata();
        self.shelf_len = shelf.items().len().min(ISLAND_SHELF_VISIBLE_MAX);
        let (_, _, _) = shelf_visible_range(self.shelf_len, self.shelf_scroll, SHELF_VISIBLE_ROWS);
        self.shelf_scroll = self
            .shelf_scroll
            .min(self.shelf_len.saturating_sub(SHELF_VISIBLE_ROWS));

        // Sync album art bitmap when track changes
        if media.art_key != self.art_key {
            self.art_key = media.art_key.clone();
            self.art_bmp = media
                .art_bytes
                .as_deref()
                .map(|v| v.as_slice())
                .and_then(|b| gfx.load_bitmap_from_bytes(&self.surface.dc, b).ok());
        }

        let idle_pill = self.is_idle_pill(media);
        let w = self.width_spring.value;
        let h = self.height_spring.value;
        let x0 = (self.host_w - w) * 0.5;
        let base_y = self.top_y_spring.value;
        let slide_up = self.hide_spring.value * (h + base_y.max(0.0) + 24.0);
        let y0 = base_y - slide_up;
        self.pill_rect = rect_f(x0, y0, w, h);
        let radius = if self.toast.is_some() {
            h * 0.5
        } else if h > COMPACT_H + 14.0 {
            28.0
        } else {
            h * 0.5
        };

        self.hits.clear();
        self.hits_dirty = false;
        self.modal_card_rect = None;
        if !self.expanded || self.current_page() != IslandPage::Media {
            self.media_seek_rail = None;
            self.media_vol_rail = None;
            self.media_seek_drag = None;
            self.media_vol_drag = None;
        }
        self.surface.begin_draw();

        if self.hide_spring.value >= 0.99 {
            self.surface.end_draw();
            return;
        }

        let glass_op = if idle_pill {
            (cfg.dynamic_island_opacity + 0.06).min(0.94)
        } else {
            cfg.dynamic_island_opacity
        };
        let flash_pulse = match self.alarm_flash_until {
            Some(until) if Instant::now() < until => {
                0.55 + 0.45 * (0.5 + 0.5 * (until.duration_since(Instant::now()).as_millis() as f32 / 100.0).sin())
            }
            Some(_) => {
                self.alarm_flash_until = None;
                1.0
            }
            None => 1.0,
        };
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::IslandPill,
            self.pill_rect,
            radius,
            glass_op * flash_pulse,
            true,
        );

        let mut clipped = self.surface.push_rounded_clip(self.pill_rect, radius);

        if let Some(toast) = self.toast.clone() {
            self.draw_toast(cfg, &toast, x0, y0, w, h);
        } else if self.drag_in_progress && !self.drag_onto_qr_page {
            self.draw_drag_drop_overlay(cfg, x0, y0, w, h, 1.0);
        } else {
            let page = self.current_page();
            let (compact_alpha, expanded_alpha) = crossfade_alphas(self.expand_alpha.value);
            let effective_battery = if self.battery_health.has_battery
                || self.battery_health.ac_online
                || self.battery_health.rate_mw.is_some()
            {
                self.battery_health
            } else {
                *battery
            };

            // Compact layer: fades out cleanly before expanded layer fades in
            if compact_alpha > 0.01 {
                if self.ticker_ui.is_active() {
                    self.draw_ticker_idle_pill(cfg, x0, y0, w, h, compact_alpha);
                } else if self.compact_mode_is_timer_pill(media) {
                    self.draw_compact_timer_pill(x0, y0, w, h, compact_alpha);
                } else if self.compact_mode_is_idle_pill(media) {
                    self.draw_idle_pill(cfg, weather, x0, y0, w, h, compact_alpha);
                } else if w > 210.0 {
                    self.draw_compact_header(
                        cfg,
                        page,
                        x0,
                        y0,
                        w,
                        media,
                        ai,
                        weather,
                        shelf,
                        stats,
                        &effective_battery,
                        compact_alpha,
                    );
                }
            }

            // Expanded layer: content strictly below top header bar (y0 + 50.0)
            if expanded_alpha > 0.01 {
                let content_y = y0 + CONTENT_TOP_OFFSET;
                let content_bounds = rect_f(
                    self.pill_rect.left,
                    content_y,
                    self.pill_rect.right - self.pill_rect.left,
                    (self.pill_rect.bottom - content_y).max(0.0),
                );
                let content_clipped = self.surface.push_rounded_clip(content_bounds, 0.0);
                match page {
                    IslandPage::Hub => self.draw_expanded_hub_grid(
                        cfg,
                        x0,
                        content_y,
                        w,
                        expanded_alpha,
                        media,
                        ai,
                        weather,
                        shelf,
                        stats,
                        &effective_battery,
                    ),
                    IslandPage::Media => self.draw_expanded_media(
                        x0,
                        content_y,
                        w,
                        expanded_alpha,
                        cfg,
                        media,
                        audio,
                    ),
                    IslandPage::Notifications => {
                        self.draw_expanded_notifications(
                            cfg,
                            x0,
                            content_y,
                            w,
                            h,
                            expanded_alpha,
                            update_status,
                        );
                    }
                    IslandPage::Search => {
                        self.draw_expanded_search(gfx, cfg, x0, content_y, w, expanded_alpha);
                    }
                    IslandPage::Shelf => {
                        self.draw_expanded_shelf(cfg, x0, content_y, w, expanded_alpha, shelf);
                    }
                    IslandPage::Weather => {
                        self.draw_expanded_weather_v2(
                            gfx,
                            cfg,
                            x0,
                            content_y,
                            w,
                            expanded_alpha,
                            weather,
                        );
                    }
                    IslandPage::Ai => {
                        self.draw_configured_ai_page(cfg, x0, content_y, w, expanded_alpha);
                    }
                    IslandPage::Timer => {
                        self.draw_expanded_timer(cfg, x0, content_y, w, expanded_alpha);
                    }
                    IslandPage::Stats => {
                        self.draw_expanded_stats(
                            cfg,
                            x0,
                            content_y,
                            w,
                            expanded_alpha,
                            stats,
                            &effective_battery,
                        );
                    }
                    IslandPage::Converter => {
                        self.draw_expanded_converter(
                            cfg,
                            x0,
                            content_y,
                            w,
                            expanded_alpha,
                            shelf,
                        );
                    }
                    IslandPage::ScreenTime => {
                        self.draw_expanded_screentime(cfg, x0, content_y, w, expanded_alpha);
                    }
                    IslandPage::Ticker => {
                        self.draw_expanded_ticker(cfg, x0, content_y, w, expanded_alpha);
                    }
                    IslandPage::Battery => {
                        self.draw_expanded_battery(
                            cfg,
                            x0,
                            content_y,
                            w,
                            expanded_alpha,
                            &effective_battery,
                        );
                    }
                    IslandPage::Memo => {
                        self.draw_expanded_memos(cfg, x0, content_y, w, h, expanded_alpha, update_status);
                    }
                    IslandPage::Stock => {
                        self.draw_expanded_stock(cfg, x0, content_y, w, expanded_alpha);
                    }
                    IslandPage::QrTransfer => {
                        self.draw_expanded_qr(
                            cfg,
                            x0,
                            content_y,
                            w,
                            expanded_alpha,
                            shelf,
                        );
                    }
                }
                if content_clipped {
                    self.surface.pop_rounded_clip();
                }

                // Clamp expanded content hitboxes strictly below the top header
                self.hits.retain_mut(|hit| {
                    if let Some(clamped) = clip_hit_rect(hit.rect, content_bounds) {
                        hit.rect = clamped;
                        true
                    } else {
                        false
                    }
                });

                let nav_hit_start = self.hits.len();
                let draw_unclipped_hdr = clipped && expanded_alpha >= 0.35 && w >= EXPANDED_W * 0.88;
                if draw_unclipped_hdr {
                    self.surface.pop_rounded_clip();
                    clipped = false;
                }
                if page == IslandPage::Hub {
                    self.draw_hub_header(cfg, x0, y0, w, expanded_alpha, self.update_available);
                } else {
                    self.draw_unified_detail_header(
                        cfg,
                        page,
                        x0,
                        y0,
                        w,
                        expanded_alpha,
                        weather,
                        &effective_battery,
                        self.update_available,
                    );
                }

                if !self.expanded || expanded_alpha < 0.25 {
                    self.hits.clear();
                } else {
                    let bounds = self.pill_rect;
                    let mut idx = nav_hit_start;
                    while idx < self.hits.len() {
                        if let Some(clamped) = clip_hit_rect(self.hits[idx].rect, bounds) {
                            self.hits[idx].rect = clamped;
                            idx += 1;
                        } else {
                            self.hits.remove(idx);
                        }
                    }
                }

                // Custom modal overlay (AI Key config / stock add / alert / K-line / AI chat).
                if self.is_custom_modal_open() {
                    self.draw_modal_overlay(cfg, x0, y0, w, h, expanded_alpha);
                }
            }
        }

        if clipped {
            self.surface.pop_rounded_clip();
        }
        self.surface.end_draw();
    }

    /// Airy recessed smoked-glass plate (`rgba(16, 18, 24, fill_a)` + delicate top specular hairline,
    /// zero harsh white box borders).
    fn draw_glass_plate(&self, rect: D2D_RECT_F, radius: f32, alpha: f32, fill_a: f32) {
        self.surface.fill_rounded_rect(
            rect,
            radius,
            (16.0 / 255.0, 18.0 / 255.0, 24.0 / 255.0, fill_a * alpha),
        );
        self.surface
            .stroke_rounded_rect(rect, radius, 0.8, (1.0, 1.0, 1.0, 0.075 * alpha));
        let lip_l = rect.left + radius * 0.72;
        let lip_r = rect.right - radius * 0.72;
        if lip_r > lip_l + 6.0 {
            self.surface.draw_line(
                lip_l,
                rect.top + 0.85,
                lip_r,
                rect.top + 0.85,
                0.8,
                (1.0, 1.0, 1.0, 0.14 * alpha),
            );
        }
    }

    fn draw_hud_sun_glyph(&self, cx: f32, cy: f32, accent: (f32, f32, f32)) {
        self.surface
            .fill_ellipse(cx, cy, 9.6, 9.6, (accent.0, accent.1, accent.2, 0.16));
        self.surface
            .fill_ellipse(cx, cy, 5.8, 5.8, (accent.0, accent.1, accent.2, 0.28));
        self.surface
            .fill_ellipse(cx, cy, 3.8, 3.8, (accent.0, accent.1, accent.2, 0.98));
        for i in 0..8 {
            let a = (i as f32 * 45.0).to_radians();
            let r0 = 5.6;
            let r1 = 8.4;
            self.surface.draw_line(
                cx + r0 * a.cos(),
                cy + r0 * a.sin(),
                cx + r1 * a.cos(),
                cy + r1 * a.sin(),
                1.45,
                (accent.0, accent.1, accent.2, 0.94),
            );
        }
    }

    fn draw_hud_lock_key_badge(
        &self,
        badge: D2D_RECT_F,
        kind: LockKeyKind,
        on: bool,
        accent: (f32, f32, f32),
    ) {
        let bcx = badge.left + 14.0;
        let bcy = badge.top + 14.0;
        if on {
            self.surface.fill_ellipse(
                bcx,
                bcy,
                14.5,
                14.5,
                (accent.0, accent.1, accent.2, 0.14),
            );
        }
        self.surface.fill_rounded_rect(
            badge,
            8.0,
            (accent.0, accent.1, accent.2, if on { 0.20 } else { 0.12 }),
        );
        self.surface.stroke_rounded_rect(
            rect_f(badge.left + 2.5, badge.top + 2.5, 23.0, 23.0),
            6.0,
            1.15,
            (accent.0, accent.1, accent.2, if on { 0.72 } else { 0.44 }),
        );
        self.surface.draw_line(
            badge.left + 6.5,
            badge.bottom - 4.2,
            badge.right - 6.5,
            badge.bottom - 4.2,
            0.85,
            (accent.0, accent.1, accent.2, if on { 0.34 } else { 0.18 }),
        );

        let ink = if on {
            (0.92, 1.0, 0.96, 0.98)
        } else {
            (0.80, 0.83, 0.89, 0.88)
        };
        match kind {
            LockKeyKind::CapsLock => {
                // Crisp vector 'A' on left + up-arrow on right inside the rounded keycap
                let ax = bcx - 3.2;
                let ay = bcy + 0.2;
                self.surface
                    .draw_line(ax - 3.8, ay + 4.4, ax, ay - 4.6, 1.45, ink);
                self.surface
                    .draw_line(ax, ay - 4.6, ax + 3.8, ay + 4.4, 1.45, ink);
                self.surface
                    .draw_line(ax - 2.3, ay + 1.3, ax + 2.3, ay + 1.3, 1.25, ink);

                let ux = bcx + 5.6;
                let uy = bcy - 0.2;
                self.surface
                    .draw_line(ux, uy - 3.8, ux, uy + 3.8, 1.35, ink);
                self.surface
                    .draw_line(ux - 2.4, uy - 1.3, ux, uy - 3.9, 1.35, ink);
                self.surface
                    .draw_line(ux + 2.4, uy - 1.3, ux, uy - 3.9, 1.35, ink);
            }
            LockKeyKind::NumLock => {
                // Crisp vector '1' badge inside the rounded keycap
                self.surface
                    .draw_line(bcx + 0.5, bcy - 4.8, bcx + 0.5, bcy + 4.8, 1.7, ink);
                self.surface
                    .draw_line(bcx - 2.5, bcy - 2.5, bcx + 0.5, bcy - 4.8, 1.5, ink);
                self.surface
                    .draw_line(bcx - 2.8, bcy + 4.8, bcx + 3.5, bcy + 4.8, 1.5, ink);
            }
        }
    }

    fn draw_hud_bluetooth_badge(
        &self,
        cx: f32,
        cy: f32,
        connected: bool,
        accent: (f32, f32, f32),
    ) {
        if connected {
            self.surface.fill_ellipse(
                cx,
                cy,
                15.5,
                15.5,
                (accent.0, accent.1, accent.2, 0.15),
            );
        }
        self.surface.fill_ellipse(
            cx,
            cy,
            14.0,
            14.0,
            (
                accent.0,
                accent.1,
                accent.2,
                if connected { 0.22 } else { 0.14 },
            ),
        );
        self.surface.stroke_ellipse(
            cx,
            cy,
            13.5,
            13.5,
            1.0,
            (
                accent.0,
                accent.1,
                accent.2,
                if connected { 0.60 } else { 0.30 },
            ),
        );

        let rune = if connected {
            (0.90, 0.96, 1.0, 0.98)
        } else {
            (0.76, 0.80, 0.88, 0.86)
        };
        self.surface
            .draw_line(cx, cy - 7.0, cx, cy + 7.0, 1.45, rune);
        self.surface
            .draw_line(cx, cy - 7.0, cx + 4.2, cy - 3.4, 1.45, rune);
        self.surface
            .draw_line(cx + 4.2, cy - 3.4, cx - 4.2, cy + 3.4, 1.45, rune);
        self.surface
            .draw_line(cx, cy + 7.0, cx + 4.2, cy + 3.4, 1.45, rune);
        self.surface
            .draw_line(cx + 4.2, cy + 3.4, cx - 4.2, cy - 3.4, 1.45, rune);
    }

    fn draw_hud_power_badge(
        &self,
        badge: D2D_RECT_F,
        fill_p: f32,
        charging: bool,
        accent: (f32, f32, f32),
    ) {
        let bcx = badge.left + 14.0;
        let bcy = badge.top + 14.0;
        let is_low_alert = !charging && accent.0 > 0.93 && accent.2 < 0.50;
        let is_plugged_green = accent.1 > 0.80 && accent.0 < 0.30;
        if charging || is_plugged_green || is_low_alert {
            self.surface.fill_ellipse(
                bcx,
                bcy,
                14.5,
                14.5,
                (accent.0, accent.1, accent.2, if is_low_alert { 0.22 } else { 0.18 }),
            );
            self.surface.stroke_rounded_rect(
                badge,
                9.0,
                0.85,
                (accent.0, accent.1, accent.2, if is_low_alert { 0.44 } else { 0.36 }),
            );
        } else {
            self.surface
                .stroke_rounded_rect(badge, 9.0, 0.8, (1.0, 1.0, 1.0, 0.16));
        }

        let ac = (accent.0, accent.1, accent.2, 0.96);
        let bx = badge.left + 5.8;
        let by = bcy - 4.8;
        self.surface
            .stroke_rounded_rect(rect_f(bx, by, 14.8, 9.6), 2.4, 1.3, ac);
        self.surface
            .fill_rounded_rect(rect_f(bx + 15.2, by + 2.8, 1.8, 4.0), 0.8, ac);
        let clamped_fill = fill_p.clamp(0.08, 1.0);
        self.surface.fill_rounded_rect(
            rect_f(bx + 2.0, by + 2.0, 10.8 * clamped_fill, 5.6),
            1.1,
            ac,
        );
        if charging {
            let bolt_glow = (0.24, 0.96, 0.58, 0.44);
            let bolt_core = (0.96, 1.0, 0.98, 0.99);
            for (w, col) in [(2.7, bolt_glow), (1.45, bolt_core)] {
                self.surface
                    .draw_line(bx + 8.3, by - 2.3, bx + 5.7, by + 4.8, w, col);
                self.surface
                    .draw_line(bx + 5.7, by + 4.8, bx + 9.3, by + 4.8, w, col);
                self.surface
                    .draw_line(bx + 9.3, by + 4.8, bx + 6.7, by + 11.7, w, col);
            }
        }
    }

    fn draw_crescent_moon_glyph(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        stroke: f32,
        rgba: (f32, f32, f32, f32),
        glow_rgba: Option<(f32, f32, f32, f32)>,
    ) {
        if let Some(glow) = glow_rgba {
            self.surface
                .draw_arc(cx, cy, radius, 34.0, 218.0, stroke * 1.9, glow);
        }
        self.surface
            .draw_arc(cx, cy, radius, 34.0, 218.0, stroke, rgba);
        self.surface.draw_arc(
            cx - 0.16 * radius,
            cy + 0.10 * radius,
            0.76 * radius,
            54.0,
            178.0,
            stroke * 0.72,
            rgba,
        );
    }

    fn draw_hud_color_badge(
        &self,
        cx: f32,
        cy: f32,
        r: u8,
        g: u8,
        b: u8,
        accent: (f32, f32, f32),
    ) {
        self.surface
            .fill_ellipse(cx, cy, 15.8, 15.8, (accent.0, accent.1, accent.2, 0.22));
        self.surface
            .fill_ellipse(cx, cy, 13.4, 13.4, (accent.0, accent.1, accent.2, 0.34));
        self.surface.fill_ellipse(
            cx,
            cy,
            11.4,
            11.4,
            (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0),
        );
        self.surface
            .stroke_ellipse(cx, cy, 11.4, 11.4, 1.2, (1.0, 1.0, 1.0, 0.92));
    }

    fn draw_hud_snip_badge(&self, cx: f32, cy: f32, accent: (f32, f32, f32)) {
        self.surface
            .fill_ellipse(cx, cy, 15.2, 15.2, (accent.0, accent.1, accent.2, 0.14));
        self.surface
            .fill_ellipse(cx, cy, 13.8, 13.8, (accent.0, accent.1, accent.2, 0.20));
        self.surface
            .stroke_ellipse(cx, cy, 13.3, 13.3, 1.0, (0.76, 0.89, 1.0, 0.48));
        self.surface.fill_rounded_rect(
            rect_f(cx - 3.2, cy - 2.6, 6.4, 5.2),
            1.1,
            (0.76, 0.90, 1.0, 0.22),
        );
        let r = 5.4;
        let arm = 3.1;
        let ink = (0.94, 0.98, 1.0, 0.98);
        for (sx, sy) in [(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let kx = cx + sx * r;
            let ky = cy + sy * r;
            self.surface
                .draw_line(kx, ky, kx - sx * arm, ky, 1.45, ink);
            self.surface
                .draw_line(kx, ky, kx, ky - sy * arm, 1.45, ink);
        }
    }

    fn draw_hud_dnd_badge(&self, cx: f32, cy: f32, on: bool, accent: (f32, f32, f32)) {
        if on {
            self.surface
                .fill_ellipse(cx, cy, 15.5, 15.5, (accent.0, accent.1, accent.2, 0.16));
        }
        self.surface.fill_ellipse(
            cx,
            cy,
            14.0,
            14.0,
            (accent.0, accent.1, accent.2, if on { 0.24 } else { 0.13 }),
        );
        self.surface.stroke_ellipse(
            cx,
            cy,
            13.5,
            13.5,
            1.0,
            (accent.0, accent.1, accent.2, if on { 0.62 } else { 0.30 }),
        );
        let moon_col = if on {
            (0.92, 0.88, 1.0, 0.98)
        } else {
            (0.76, 0.80, 0.88, 0.86)
        };
        let glow = if on {
            Some((accent.0, accent.1, accent.2, 0.32))
        } else {
            None
        };
        self.draw_crescent_moon_glyph(cx + 0.5, cy, 5.9, 1.85, moon_col, glow);
    }

    fn draw_coffee_cup_glyph(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
        glow_rgba: Option<(f32, f32, f32, f32)>,
    ) {
        let s = scale;
        if let Some(glow) = glow_rgba {
            self.surface
                .fill_ellipse(cx, cy + 0.5 * s, 5.8 * s, 5.8 * s, glow);
        }
        let cup_x = cx - 4.4 * s;
        let cup_y = cy - 1.1 * s;
        let cup_w = 7.4 * s;
        let cup_h = 6.0 * s;
        self.surface.fill_rounded_rect(
            rect_f(cup_x, cup_y, cup_w, cup_h),
            1.7 * s,
            (col.0, col.1, col.2, col.3 * 0.22),
        );
        self.surface.stroke_rounded_rect(
            rect_f(cup_x, cup_y, cup_w, cup_h),
            1.7 * s,
            (1.3 * s).max(1.0),
            col,
        );
        self.surface.draw_arc(
            cx + 3.0 * s,
            cup_y + 2.8 * s,
            2.0 * s,
            -90.0,
            180.0,
            (1.2 * s).max(0.95),
            col,
        );
        self.surface.draw_line(
            cx - 5.1 * s,
            cup_y + cup_h + 1.4 * s,
            cx + 3.8 * s,
            cup_y + cup_h + 1.4 * s,
            (1.2 * s).max(0.95),
            col,
        );
        self.surface.draw_line(
            cx - 2.1 * s,
            cup_y - 1.4 * s,
            cx - 1.5 * s,
            cup_y - 3.7 * s,
            (1.05 * s).max(0.9),
            col,
        );
        self.surface.draw_line(
            cx + 0.6 * s,
            cup_y - 1.4 * s,
            cx + 1.2 * s,
            cup_y - 3.7 * s,
            (1.05 * s).max(0.9),
            col,
        );
    }

    fn draw_hud_ocr_badge(&self, cx: f32, cy: f32, accent: (f32, f32, f32)) {
        let detected = accent.2 > 0.90;
        if detected {
            self.surface
                .fill_ellipse(cx, cy, 15.2, 15.2, (accent.0, accent.1, accent.2, 0.14));
        }
        self.surface
            .fill_ellipse(cx, cy, 14.0, 14.0, (accent.0, accent.1, accent.2, if detected { 0.20 } else { 0.13 }));
        self.surface
            .stroke_ellipse(cx, cy, 13.5, 13.5, 1.0, (accent.0, accent.1, accent.2, if detected { 0.52 } else { 0.30 }));
        let ink = if detected {
            (0.94, 0.98, 1.0, 0.98)
        } else {
            (0.76, 0.80, 0.88, 0.86)
        };
        // Crisp vector [T] text-scan glyph
        self.surface
            .draw_line(cx - 5.4, cy - 5.0, cx - 3.6, cy - 5.0, 1.35, ink);
        self.surface
            .draw_line(cx - 5.4, cy - 5.0, cx - 5.4, cy + 5.0, 1.35, ink);
        self.surface
            .draw_line(cx - 5.4, cy + 5.0, cx - 3.6, cy + 5.0, 1.35, ink);
        self.surface
            .draw_line(cx + 3.6, cy - 5.0, cx + 5.4, cy - 5.0, 1.35, ink);
        self.surface
            .draw_line(cx + 5.4, cy - 5.0, cx + 5.4, cy + 5.0, 1.35, ink);
        self.surface
            .draw_line(cx + 3.6, cy + 5.0, cx + 5.4, cy + 5.0, 1.35, ink);
        self.surface
            .draw_line(cx - 2.7, cy - 3.1, cx + 2.7, cy - 3.1, 1.45, ink);
        self.surface
            .draw_line(cx, cy - 3.1, cx, cy + 3.5, 1.45, ink);
    }

    fn draw_hud_awake_badge(&self, cx: f32, cy: f32, active: bool, accent: (f32, f32, f32)) {
        if active {
            self.surface
                .fill_ellipse(cx, cy, 15.5, 15.5, (accent.0, accent.1, accent.2, 0.16));
        }
        self.surface.fill_ellipse(
            cx,
            cy,
            14.0,
            14.0,
            (accent.0, accent.1, accent.2, if active { 0.24 } else { 0.13 }),
        );
        self.surface.stroke_ellipse(
            cx,
            cy,
            13.5,
            13.5,
            1.0,
            (accent.0, accent.1, accent.2, if active { 0.62 } else { 0.30 }),
        );
        let cup_col = if active {
            (1.0, 0.90, 0.68, 0.98)
        } else {
            (0.76, 0.80, 0.88, 0.86)
        };
        let glow = if active {
            Some((accent.0, accent.1, accent.2, 0.28))
        } else {
            None
        };
        self.draw_coffee_cup_glyph(cx + 0.4, cy, 1.04, cup_col, glow);
    }

    fn draw_hud_mic_badge(&self, cx: f32, cy: f32, muted: bool, accent: (f32, f32, f32)) {
        if !muted {
            self.surface
                .fill_ellipse(cx, cy, 15.5, 15.5, (accent.0, accent.1, accent.2, 0.18));
        }
        self.surface.fill_ellipse(
            cx,
            cy,
            14.0,
            14.0,
            (accent.0, accent.1, accent.2, if muted { 0.20 } else { 0.26 }),
        );
        self.surface.stroke_ellipse(
            cx,
            cy,
            13.5,
            13.5,
            1.0,
            (accent.0, accent.1, accent.2, if muted { 0.48 } else { 0.68 }),
        );
        let mic_col = if muted {
            (1.0, 0.72, 0.74, 0.96)
        } else {
            (1.0, 0.90, 0.78, 0.98)
        };
        // Microphone capsule + U cradle + stand
        self.surface
            .fill_rounded_rect(rect_f(cx - 2.3, cy - 6.0, 4.6, 7.6), 2.3, mic_col);
        self.surface
            .draw_arc(cx, cy - 1.0, 4.4, 10.0, 160.0, 1.35, mic_col);
        self.surface
            .draw_line(cx, cy + 3.4, cx, cy + 5.7, 1.35, mic_col);
        self.surface
            .draw_line(cx - 2.6, cy + 5.7, cx + 2.6, cy + 5.7, 1.35, mic_col);
        if muted {
            self.surface.draw_line(
                cx - 5.2,
                cy + 5.2,
                cx + 5.2,
                cy - 5.2,
                1.6,
                (1.0, 0.44, 0.46, 0.98),
            );
        } else {
            self.surface
                .fill_ellipse(cx + 6.4, cy - 5.6, 2.2, 2.2, (1.0, 0.56, 0.22, 0.98));
        }
    }

    fn draw_headphones_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_arc(cx, cy + 0.6, 5.2, 180.0, 180.0, 1.45, col);
        self.surface
            .fill_rounded_rect(rect_f(cx - 6.3, cy + 0.3, 2.7, 4.8), 1.2, col);
        self.surface
            .fill_rounded_rect(rect_f(cx + 3.6, cy + 0.3, 2.7, 4.8), 1.2, col);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_hud_status_pill(
        &self,
        x0: f32,
        w: f32,
        mid_y: f32,
        on: bool,
        accent: (f32, f32, f32),
        on_text_col: (f32, f32, f32, f32),
    ) {
        let pill_r = rect_f(x0 + w - 70.0, mid_y - 11.0, 54.0, 22.0);
        self.surface.fill_rounded_rect(
            pill_r,
            11.0,
            if on {
                (accent.0, accent.1, accent.2, 0.18)
            } else {
                (1.0, 1.0, 1.0, 0.06)
            },
        );
        self.surface.stroke_rounded_rect(
            pill_r,
            11.0,
            0.9,
            (accent.0, accent.1, accent.2, if on { 0.46 } else { 0.24 }),
        );
        let dot_x = pill_r.left + 12.0;
        if on {
            self.surface.fill_ellipse(
                dot_x,
                mid_y,
                4.8,
                4.8,
                (accent.0, accent.1, accent.2, 0.30),
            );
        }
        self.surface.fill_ellipse(
            dot_x,
            mid_y,
            2.6,
            2.6,
            (accent.0, accent.1, accent.2, if on { 0.98 } else { 0.58 }),
        );
        self.surface.draw_text(
            if on { "ON" } else { "OFF" },
            &self.fmt_tiny_center,
            rect_f(pill_r.left + 17.0, mid_y - 6.5, 31.0, 14.0),
            if on {
                on_text_col
            } else {
                (0.74, 0.77, 0.83, 0.88)
            },
        );
    }

    fn draw_hud_progress_bar(
        &self,
        track_x: f32,
        mid_y: f32,
        track_w: f32,
        progress: f32,
        accent: (f32, f32, f32),
        glowing: bool,
    ) {
        let track = rect_f(track_x, mid_y - 3.0, track_w, 6.0);
        self.surface
            .fill_rounded_rect(track, 3.0, (1.0, 1.0, 1.0, 0.16));
        let fill_w = (track_w * progress.clamp(0.0, 1.0)).max(0.0);
        if fill_w > 1.0 {
            if glowing {
                self.surface.fill_rounded_rect(
                    rect_f(track_x - 1.5, mid_y - 5.0, fill_w + 3.0, 10.0),
                    5.0,
                    (accent.0, accent.1, accent.2, 0.24),
                );
            }
            self.surface.fill_rounded_rect(
                rect_f(track_x, mid_y - 3.0, fill_w, 6.0),
                3.0,
                (accent.0, accent.1, accent.2, 0.96),
            );
            if glowing && fill_w > 4.0 {
                self.surface.draw_line(
                    track_x + 2.0,
                    mid_y - 2.0,
                    track_x + fill_w - 2.0,
                    mid_y - 2.0,
                    0.8,
                    (1.0, 1.0, 1.0, 0.42),
                );
            }
        }
    }

    fn draw_toast(&mut self, cfg: &AppConfig, toast: &IslandToast, x0: f32, y0: f32, w: f32, h: f32) {
        if toast.is_notification() {
            self.draw_notification_toast(cfg, toast, x0, y0, w, h);
            return;
        }
        let mid_y = y0 + h * 0.5;
        let badge = rect_f(x0 + 13.0, mid_y - 14.0, 28.0, 28.0);
        let bcx = badge.left + 14.0;
        let bcy = mid_y;
        let ac = (toast.accent.0, toast.accent.1, toast.accent.2, 0.96);

        match toast.hud_kind {
            HudKind::Volume => {
                self.surface.fill_rounded_rect(
                    badge,
                    9.0,
                    (toast.accent.0, toast.accent.1, toast.accent.2, 0.16),
                );
                self.surface.draw_speaker_icon(
                    badge.left + 6.0,
                    mid_y,
                    toast.progress.unwrap_or(0.5),
                    toast.muted_speaker,
                    ac,
                );
            }
            HudKind::Brightness => {
                self.surface.fill_rounded_rect(
                    badge,
                    9.0,
                    (toast.accent.0, toast.accent.1, toast.accent.2, 0.16),
                );
                self.surface.stroke_rounded_rect(
                    badge,
                    9.0,
                    0.8,
                    (toast.accent.0, toast.accent.1, toast.accent.2, 0.30),
                );
                self.draw_hud_sun_glyph(bcx, bcy, toast.accent);
            }
            HudKind::Power { charging } => {
                self.surface.fill_rounded_rect(
                    badge,
                    9.0,
                    (toast.accent.0, toast.accent.1, toast.accent.2, 0.16),
                );
                self.draw_hud_power_badge(
                    badge,
                    toast.progress.unwrap_or(0.5),
                    charging,
                    toast.accent,
                );
            }
            HudKind::LockKey { kind, on } => {
                self.draw_hud_lock_key_badge(badge, kind, on, toast.accent);
            }
            HudKind::Bluetooth { connected } => {
                self.draw_hud_bluetooth_badge(bcx, bcy, connected, toast.accent);
            }
            HudKind::ColorPick { r, g, b } => {
                self.draw_hud_color_badge(bcx, bcy, r, g, b, toast.accent);
            }
            HudKind::Snip => {
                self.draw_hud_snip_badge(bcx, bcy, toast.accent);
            }
            HudKind::Dnd { on } => {
                self.draw_hud_dnd_badge(bcx, bcy, on, toast.accent);
            }
            HudKind::Ocr => {
                self.draw_hud_ocr_badge(bcx, bcy, toast.accent);
            }
            HudKind::Awake { active } => {
                self.draw_hud_awake_badge(bcx, bcy, active, toast.accent);
            }
            HudKind::Mic { muted } => {
                self.draw_hud_mic_badge(bcx, bcy, muted, toast.accent);
            }
            HudKind::Generic => {
                self.surface.fill_rounded_rect(
                    badge,
                    9.0,
                    (toast.accent.0, toast.accent.1, toast.accent.2, 0.16),
                );
                self.surface.fill_rounded_rect(
                    rect_f(badge.left + 9.0, mid_y - 5.0, 10.0, 10.0),
                    5.0,
                    ac,
                );
            }
            HudKind::Notification => {}
        }

        let right_w = match toast.hud_kind {
            HudKind::Brightness => 114.0,
            HudKind::Volume | HudKind::Power { .. } => 112.0,
            HudKind::LockKey { .. } | HudKind::Dnd { .. } | HudKind::Awake { .. } => 78.0,
            HudKind::Mic { .. } => 82.0,
            HudKind::Bluetooth { .. } => 34.0,
            HudKind::ColorPick { .. }
            | HudKind::Snip
            | HudKind::Ocr
            | HudKind::Generic
            | HudKind::Notification => 22.0,
        };
        let sub_color = match toast.hud_kind {
            HudKind::LockKey { on: true, .. } => (0.64, 0.94, 0.78, 0.95),
            HudKind::Bluetooth { connected: true } => (0.64, 0.80, 1.0, 0.95),
            HudKind::Brightness => (0.98, 0.90, 0.64, 0.95),
            HudKind::Snip => (0.72, 0.88, 1.0, 0.95),
            HudKind::Ocr if toast.accent.2 > 0.90 => (0.76, 0.90, 1.0, 0.95),
            HudKind::Dnd { on: true } => (0.78, 0.68, 1.0, 0.95),
            HudKind::Awake { active: true } => (0.98, 0.82, 0.46, 0.95),
            HudKind::Mic { muted: false } => (1.0, 0.72, 0.42, 0.96),
            HudKind::Mic { muted: true } => (1.0, 0.62, 0.64, 0.95),
            _ => (0.68, 0.71, 0.76, 0.9),
        };
        self.surface.draw_text(
            &toast.title,
            &self.fmt_title,
            rect_f(x0 + 51.0, y0 + 8.0, w - 58.0 - right_w, 18.0),
            (0.97, 0.98, 1.0, 0.98),
        );
        self.surface.draw_text(
            &toast.subtitle,
            &self.fmt_sub,
            rect_f(x0 + 51.0, y0 + 26.0, w - 58.0 - right_w, 16.0),
            sub_color,
        );

        match toast.hud_kind {
            HudKind::Brightness => {
                let p = toast.progress.unwrap_or(0.0);
                self.draw_hud_progress_bar(x0 + w - 110.0, mid_y, 94.0, p, toast.accent, true);
            }
            HudKind::Volume | HudKind::Power { .. } => {
                if let Some(p) = toast.progress {
                    let track_x = x0 + w - 110.0;
                    let glowing = matches!(toast.hud_kind, HudKind::Power { .. });
                    self.draw_hud_progress_bar(track_x, mid_y, 62.0, p, toast.accent, glowing);
                    self.surface.draw_text(
                        &format!("{}%", (p * 100.0).round() as i32),
                        &self.fmt_right,
                        rect_f(track_x + 66.0, y0, 34.0, h),
                        (0.97, 0.98, 1.0, 0.96),
                    );
                }
            }
            HudKind::LockKey { on, .. } => {
                self.draw_hud_status_pill(
                    x0,
                    w,
                    mid_y,
                    on,
                    toast.accent,
                    (0.72, 0.99, 0.85, 0.98),
                );
            }
            HudKind::Dnd { on } => {
                self.draw_hud_status_pill(
                    x0,
                    w,
                    mid_y,
                    on,
                    toast.accent,
                    (0.86, 0.78, 1.0, 0.98),
                );
            }
            HudKind::Awake { active } => {
                self.draw_hud_status_pill(
                    x0,
                    w,
                    mid_y,
                    active,
                    toast.accent,
                    (1.0, 0.90, 0.66, 0.98),
                );
            }
            HudKind::Mic { muted } => {
                let pill_w = 60.0;
                let pill_r = rect_f(x0 + w - pill_w - 14.0, mid_y - 11.5, pill_w, 23.0);
                let pill_hov = self
                    .mouse_pos
                    .map(|(mx, my)| point_in_rect(mx, my, pill_r))
                    .unwrap_or(false);
                self.surface.fill_rounded_rect(
                    pill_r,
                    11.5,
                    (
                        toast.accent.0,
                        toast.accent.1,
                        toast.accent.2,
                        if pill_hov { 0.30 } else { 0.20 },
                    ),
                );
                self.surface.stroke_rounded_rect(
                    pill_r,
                    11.5,
                    0.9,
                    (
                        toast.accent.0,
                        toast.accent.1,
                        toast.accent.2,
                        if pill_hov { 0.72 } else { 0.48 },
                    ),
                );
                self.surface.draw_text(
                    if muted { "Unmute" } else { "Mute" },
                    &self.fmt_tiny_center,
                    rect_f(pill_r.left, mid_y - 6.5, pill_w, 14.0),
                    if muted {
                        (1.0, 0.80, 0.82, 0.98)
                    } else {
                        (1.0, 0.90, 0.78, 0.98)
                    },
                );
                self.hits.push(HitBox {
                    rect: pill_r,
                    target: HitTarget::ToggleMicMute,
                });
            }
            HudKind::Bluetooth { connected } => {
                let dot_x = x0 + w - 24.0;
                if connected {
                    self.surface.fill_ellipse(
                        dot_x,
                        mid_y,
                        5.8,
                        5.8,
                        (toast.accent.0, toast.accent.1, toast.accent.2, 0.28),
                    );
                    self.surface.fill_ellipse(dot_x, mid_y, 2.8, 2.8, ac);
                } else {
                    self.surface.stroke_ellipse(
                        dot_x,
                        mid_y,
                        3.0,
                        3.0,
                        1.2,
                        (toast.accent.0, toast.accent.1, toast.accent.2, 0.55),
                    );
                }
            }
            HudKind::ColorPick { .. }
            | HudKind::Snip
            | HudKind::Ocr
            | HudKind::Generic
            | HudKind::Notification => {}
        }
    }

    fn draw_notification_toast(
        &mut self,
        cfg: &AppConfig,
        toast: &IslandToast,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
    ) {
        let alpha = ((w - 190.0) / 100.0).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            return;
        }

        let hovered = self
            .mouse_pos
            .map(|(mx, my)| point_in_rect(mx, my, self.pill_rect))
            .unwrap_or(false);

        self.hits.push(HitBox {
            rect: self.pill_rect,
            target: HitTarget::External(notification_toast_body_action(
                toast.is_update_notif,
                self.module_vis.alerts,
            )),
        });

        let avatar_y = y0 + (h - 34.0) * 0.5;
        let avatar_r = rect_f(x0 + 13.0, avatar_y, 34.0, 34.0);
        let acx = avatar_r.left + 17.0;
        let acy = avatar_r.top + 17.0;

        if let Some(ref bmp) = self.toast_avatar {
            let av_clip = self.surface.push_rounded_clip(avatar_r, 17.0);
            self.surface.draw_bitmap(bmp, avatar_r, alpha);
            if av_clip {
                self.surface.pop_rounded_clip();
            }
            self.surface.stroke_ellipse(
                acx,
                acy,
                16.5,
                16.5,
                1.0,
                (1.0, 1.0, 1.0, if hovered { 0.22 } else { 0.16 } * alpha),
            );
        } else {
            self.surface.fill_ellipse(
                acx,
                acy,
                17.0,
                17.0,
                (1.0, 1.0, 1.0, if hovered { 0.11 } else { 0.08 } * alpha),
            );
            self.surface.stroke_ellipse(
                acx,
                acy,
                16.5,
                16.5,
                1.0,
                (1.0, 1.0, 1.0, if hovered { 0.18 } else { 0.12 } * alpha),
            );
            self.draw_bell_icon_colored(acx, acy, 1.0, (0.90, 0.92, 0.96, alpha));
        }

        let text_x = x0 + 57.0;
        let action_reserve = if toast.is_update_notif { 36.0 } else { 32.0 };
        let text_w = (w - 75.0 - action_reserve).max(0.0);
        let has_body = !toast.subtitle.trim().is_empty();
        let line1_y = if has_body {
            y0 + 11.0
        } else {
            y0 + (h - 18.0) * 0.5
        };

        let (title_w, app_w) = notif_line1_widths(text_w, toast.app_name.as_deref());
        if title_w > 0.0 {
            self.surface.draw_text(
                &toast.title,
                &self.fmt_notif_title,
                rect_f(text_x, line1_y, title_w, 18.0),
                (0.961, 0.969, 0.984, 0.98 * alpha),
            );
        }
        if app_w > 0.0 {
            if let Some(ref app) = toast.app_name {
                self.surface.draw_text(
                    app,
                    &self.fmt_notif_app,
                    rect_f(text_x + text_w - app_w, line1_y, app_w, 18.0),
                    (0.549, 0.569, 0.620, 0.92 * alpha),
                );
            }
        }

        if has_body && text_w > 0.0 {
            self.surface.draw_text(
                &toast.subtitle,
                &self.fmt_notif_body,
                rect_f(text_x, y0 + 30.0, text_w, 17.0),
                (0.706, 0.725, 0.776, 0.94 * alpha),
            );
        }

        if toast.is_update_notif && w > 240.0 {
            let btn_sz = 28.0;
            let btn_r = rect_f(
                x0 + w - 13.0 - btn_sz,
                y0 + (h - btn_sz) * 0.5,
                btn_sz,
                btn_sz,
            );
            self.surface.draw_glass_button_capsule(
                cfg,
                btn_r,
                btn_sz * 0.5,
                GlassButtonStyle::LightGlass,
                if hovered { 0.75 } else { 0.0 },
                0.0,
                alpha,
            );
            let bcx = (btn_r.left + btn_r.right) * 0.5;
            let bcy = (btn_r.top + btn_r.bottom) * 0.5;
            self.draw_download_arrow_icon(
                bcx,
                bcy,
                0.95,
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, 0.96 * alpha),
            );
        } else if !toast.is_update_notif && w > 220.0 {
            let btn_sz = 24.0;
            let btn_r = rect_f(
                x0 + w - 12.0 - btn_sz,
                y0 + (h - btn_sz) * 0.5,
                btn_sz,
                btn_sz,
            );
            let close_hov = self
                .mouse_pos
                .map(|(mx, my)| point_in_rect(mx, my, btn_r))
                .unwrap_or(false);
            self.surface.fill_rounded_rect(
                btn_r,
                btn_sz * 0.5,
                (1.0, 1.0, 1.0, if close_hov { 0.16 } else { 0.08 } * alpha),
            );
            let bcx = (btn_r.left + btn_r.right) * 0.5;
            let bcy = (btn_r.top + btn_r.bottom) * 0.5;
            let cc = if close_hov {
                (0.96, 0.97, 0.99, 0.95 * alpha)
            } else {
                (0.75, 0.78, 0.84, 0.85 * alpha)
            };
            self.surface
                .draw_line(bcx - 3.6, bcy - 3.6, bcx + 3.6, bcy + 3.6, 1.3, cc);
            self.surface
                .draw_line(bcx + 3.6, bcy - 3.6, bcx - 3.6, bcy + 3.6, 1.3, cc);
            self.hits.push(HitBox {
                rect: btn_r,
                target: HitTarget::External(IslandAction::DismissToast),
            });
        }
    }

    fn draw_download_arrow_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        let sw = (1.5 * s).max(1.1);
        // Vertical shaft
        self.surface
            .draw_line(cx, cy - 4.6 * s, cx, cy + 2.2 * s, sw, col);
        // Chevron arrowhead
        self.surface
            .draw_line(cx - 3.1 * s, cy - 0.8 * s, cx, cy + 2.4 * s, sw, col);
        self.surface
            .draw_line(cx + 3.1 * s, cy - 0.8 * s, cx, cy + 2.4 * s, sw, col);
        // Tray base with upturned ends
        self.surface
            .draw_line(cx - 4.3 * s, cy + 4.7 * s, cx + 4.3 * s, cy + 4.7 * s, sw, col);
        self.surface
            .draw_line(cx - 4.3 * s, cy + 3.2 * s, cx - 4.3 * s, cy + 4.7 * s, sw, col);
        self.surface
            .draw_line(cx + 4.3 * s, cy + 3.2 * s, cx + 4.3 * s, cy + 4.7 * s, sw, col);
    }

    fn draw_bell_icon_colored(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        let cy = cy + 0.3 * s;
        let fill = (col.0, col.1, col.2, col.3 * 0.14);
        let sw = (1.45 * s).max(1.1);

        self.surface.fill_ellipse(cx, cy - 1.5 * s, 3.6 * s, 3.6 * s, fill);
        self.surface.fill_rounded_rect(
            rect_f(cx - 4.5 * s, cy - 1.5 * s, 9.0 * s, 4.9 * s),
            1.2 * s,
            fill,
        );

        self.surface.fill_ellipse(cx, cy - 6.6 * s, 1.25 * s, 1.25 * s, col);
        self.surface
            .draw_arc(cx, cy - 1.5 * s, 4.3 * s, 180.0, 180.0, sw, col);

        self.surface.draw_line(
            cx - 4.3 * s,
            cy - 1.5 * s,
            cx - 5.2 * s,
            cy + 2.6 * s,
            sw,
            col,
        );
        self.surface.draw_line(
            cx + 4.3 * s,
            cy - 1.5 * s,
            cx + 5.2 * s,
            cy + 2.6 * s,
            sw,
            col,
        );
        self.surface.draw_line(
            cx - 5.2 * s,
            cy + 2.6 * s,
            cx - 6.2 * s,
            cy + 3.7 * s,
            sw,
            col,
        );
        self.surface.draw_line(
            cx + 5.2 * s,
            cy + 2.6 * s,
            cx + 6.2 * s,
            cy + 3.7 * s,
            sw,
            col,
        );

        self.surface.fill_rounded_rect(
            rect_f(cx - 6.5 * s, cy + 3.1 * s, 13.0 * s, 1.5 * s),
            0.75 * s,
            col,
        );
        self.surface
            .draw_arc(cx, cy + 4.8 * s, 1.8 * s, 15.0, 150.0, (1.35 * s).max(1.0), col);
    }

    fn draw_sparkle_icon(&self, cx: f32, cy: f32, scale: f32, col: (f32, f32, f32, f32)) {
        let s = scale;
        // Main 4-point star
        let r = 5.4 * s;
        let w = 1.55 * s;
        let sx = cx - 1.0 * s;
        let sy = cy + 0.6 * s;
        self.surface
            .fill_triangle((sx, sy - r), (sx - w, sy), (sx + w, sy), col);
        self.surface
            .fill_triangle((sx, sy + r), (sx - w, sy), (sx + w, sy), col);
        self.surface
            .fill_triangle((sx - r, sy), (sx, sy - w), (sx, sy + w), col);
        self.surface
            .fill_triangle((sx + r, sy), (sx, sy - w), (sx, sy + w), col);

        // Secondary accent sparkle at top-right
        let ax = cx + 4.2 * s;
        let ay = cy - 4.0 * s;
        let ar = 2.6 * s;
        let aw = 0.85 * s;
        self.surface
            .fill_triangle((ax, ay - ar), (ax - aw, ay), (ax + aw, ay), col);
        self.surface
            .fill_triangle((ax, ay + ar), (ax - aw, ay), (ax + aw, ay), col);
        self.surface
            .fill_triangle((ax - ar, ay), (ax, ay - aw), (ax, ay + aw), col);
        self.surface
            .fill_triangle((ax + ar, ay), (ax, ay - aw), (ax, ay + aw), col);
    }

    fn draw_trash_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 1.6, cy - 5.0, cx + 1.6, cy - 5.0, 1.2, col);
        self.surface
            .draw_line(cx - 4.6, cy - 3.2, cx + 4.6, cy - 3.2, 1.3, col);
        self.surface
            .stroke_rounded_rect(rect_f(cx - 3.4, cy - 2.5, 6.8, 7.4), 1.4, 1.25, col);
        self.surface
            .draw_line(cx - 1.2, cy - 0.7, cx - 1.2, cy + 3.0, 1.05, col);
        self.surface
            .draw_line(cx + 1.2, cy - 0.7, cx + 1.2, cy + 3.0, 1.05, col);
    }

    fn draw_arrow_right_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 4.5, cy, cx + 4.2, cy, 1.6, col);
        self.surface
            .draw_line(cx + 0.8, cy - 3.6, cx + 4.5, cy, 1.6, col);
        self.surface
            .draw_line(cx + 0.8, cy + 3.6, cx + 4.5, cy, 1.6, col);
    }

    /// Compact live Focus Timer pill shown at top-center while a timer is counting down.
    fn draw_compact_timer_pill(&self, x0: f32, y0: f32, w: f32, h: f32, alpha: f32) {
        let a = alpha.clamp(0.0, 1.0);
        let mid_y = y0 + h * 0.5;
        let amber = (0.98, 0.72, 0.24, 0.96 * a);
        let cx = x0 + 21.0;
        let frac = if self.timer.total_secs > 0 {
            (self.timer.remaining / self.timer.total_secs as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.surface
            .stroke_ellipse(cx, mid_y, 7.5, 7.5, 2.0, (1.0, 1.0, 1.0, 0.14 * a));
        self.surface
            .draw_arc(cx, mid_y, 7.5, -90.0, 360.0 * frac, 2.0, amber);

        self.surface.draw_text(
            "Focus",
            &self.fmt_sub,
            rect_f(x0 + 36.0, y0, 52.0, h),
            (0.76, 0.80, 0.88, 0.92 * a),
        );
        self.surface.draw_text(
            &format_mmss(self.timer.remaining as f64),
            &self.fmt_right,
            rect_f(x0 + w - 74.0, y0, 58.0, h),
            amber,
        );
    }

    /// Floating full-stadium Glanceable Liquid Glass Pill shown when idle with no active media.
    #[allow(clippy::too_many_arguments)]
    fn draw_idle_mic_badge(&mut self, cx: f32, y0: f32, h: f32, a: f32) {
        let mid_y = y0 + h * 0.5;
        if self.mic_usage.muted {
            self.surface
                .fill_ellipse(cx, mid_y, 7.0, 7.0, (0.96, 0.40, 0.42, 0.20 * a));
            self.surface
                .fill_ellipse(cx, mid_y, 3.6, 3.6, (0.96, 0.40, 0.42, 0.28 * a));
            self.surface
                .stroke_ellipse(cx, mid_y, 3.6, 3.6, 1.2, (0.96, 0.40, 0.42, 0.95 * a));
            self.surface.draw_line(
                cx - 3.6,
                mid_y + 3.6,
                cx + 3.6,
                mid_y - 3.6,
                1.4,
                (0.96, 0.40, 0.42, 0.95 * a),
            );
        } else {
            self.surface
                .fill_ellipse(cx, mid_y, 7.0, 7.0, (1.0, 0.45, 0.14, 0.26 * a));
            self.surface
                .fill_ellipse(cx, mid_y, 3.8, 3.8, (1.0, 0.48, 0.16, 0.98 * a));
        }
        let mic_hit = rect_f(cx - 9.0, y0 + 2.0, 18.0, (h - 4.0).max(16.0));
        self.hits.push(HitBox {
            rect: mic_hit,
            target: HitTarget::ToggleMicMute,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_idle_pill(
        &mut self,
        cfg: &AppConfig,
        weather: &WeatherSnapshot,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        if h <= 4.0 || w <= 8.0 {
            return;
        }
        let hovered = self.mouse_pos.is_some();
        let mid_y = y0 + h * 0.5;
        let radius = h * 0.5;

        if hovered {
            self.surface.stroke_rounded_rect(
                rect_f(x0 + 0.75, y0 + 0.75, w - 1.5, h - 1.5),
                (radius - 0.75).max(0.0),
                1.0,
                (1.0, 1.0, 1.0, 0.12 * a),
            );
            let sheen_x0 = x0 + radius * 0.8;
            let sheen_x1 = x0 + w - radius * 0.8;
            if sheen_x1 > sheen_x0 {
                self.surface.draw_line(
                    sheen_x0,
                    y0 + 1.3,
                    sheen_x1,
                    y0 + 1.3,
                    1.0,
                    (1.0, 1.0, 1.0, 0.12 * a),
                );
            }
        }

        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let use_24h = crate::sys::stats::effective_uses_24h();
        let clock_str = format_idle_clock(st.wHour, st.wMinute, use_24h);
        let has_unread = self.unread_notification_count() > 0;
        let text_col = (0.97, 0.98, 1.0, 0.96 * a);
        let show_weather_data = idle_pill_shows_weather(weather.has_data, cfg.widget_weather);
        let show_awake = self.awake_active && self.show_idle_awake;
        let mic_active = self.mic_usage.active;
        let (weather_reveal, hover_pad) = idle_pill_reveal_and_padding_full(
            w,
            show_weather_data,
            has_unread,
            self.dnd_active,
            show_awake,
            self.update_available,
            mic_active,
            use_24h,
        );
        let show_weather = show_weather_data && weather_reveal >= 0.15;

        if show_weather {
            let wa = a * ((weather_reveal - 0.15) / 0.85).clamp(0.0, 1.0);
            let left_pad = 13.0 + hover_pad;
            let right_pad = 13.0 + hover_pad;
            let mut cursor_x = x0 + left_pad;
            if self.dnd_active {
                let moon_cx = cursor_x + 5.0;
                self.draw_crescent_moon_glyph(
                    moon_cx,
                    mid_y,
                    4.2,
                    1.45,
                    (0.68, 0.54, 1.0, 0.96 * a),
                    Some((0.64, 0.48, 1.0, 0.22 * a)),
                );
                cursor_x += 16.0;
            } else if has_unread {
                let dot_cx = cursor_x + 2.5;
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 5.0, 5.0, (1.0, 0.36, 0.36, 0.24 * a));
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 2.5, 2.5, (1.0, 0.36, 0.36, 0.96 * a));
                cursor_x += 10.0;
            }
            if self.update_available {
                let dot_cx = cursor_x + 2.5;
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 5.0, 5.0, (0.894, 0.894, 0.906, 0.28 * a));
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 2.5, 2.5, (0.94, 0.95, 0.97, 0.98 * a));
                cursor_x += if has_unread && !self.dnd_active { 9.0 } else { 10.0 };
            }
            if show_awake {
                self.draw_coffee_cup_glyph(
                    cursor_x + 5.5,
                    mid_y,
                    0.72,
                    (0.96, 0.72, 0.24, 0.96 * a),
                    Some((0.96, 0.68, 0.18, 0.20 * a)),
                );
                cursor_x += 16.0;
            }
            if mic_active {
                self.draw_idle_mic_badge(cursor_x + 8.0, y0, h, a);
                cursor_x += 20.0;
            }
            let clock_x = cursor_x;

            let clock_zone_w = if use_24h { 48.0 } else { 62.0 };
            self.surface.draw_text(
                &clock_str,
                &self.fmt_idle_clock,
                rect_f(clock_x, y0, clock_zone_w + 4.0, h),
                text_col,
            );

            let x_div = clock_x + clock_zone_w + 7.0;
            let div_h = idle_pill_divider_height(h);
            if div_h > 0.5 && wa > 0.01 {
                let div_y0 = y0 + (h - div_h) * 0.5;
                self.surface.draw_line(
                    x_div,
                    div_y0,
                    x_div,
                    div_y0 + div_h,
                    1.0,
                    (1.0, 1.0, 1.0, 0.18 * wa),
                );
            }

            if wa > 0.01 {
                let icon_cx = x_div + 17.0;
                self.draw_weather_icon(icon_cx, mid_y, 0.56, weather.kind, wa);

                let temp_str = format_temp(weather.temp_c, cfg.weather_use_fahrenheit);
                let temp_x = icon_cx + 9.0;
                let temp_w = ((x0 + w - right_pad) - temp_x).max(0.0);
                let temp_col = if weather.error.is_some() {
                    (0.90, 0.92, 0.96, 0.88 * wa)
                } else {
                    (0.97, 0.98, 1.0, 0.96 * wa)
                };
                self.surface.draw_text(
                    &temp_str,
                    &self.fmt_right,
                    rect_f(temp_x, y0, temp_w, h),
                    temp_col,
                );
            }
        } else if self.dnd_active || has_unread || self.update_available || show_awake || mic_active {
            let mut badge_x = x0 + 12.0 + hover_pad;
            if self.dnd_active {
                let moon_cx = badge_x + 5.0;
                self.draw_crescent_moon_glyph(
                    moon_cx,
                    mid_y,
                    4.2,
                    1.45,
                    (0.68, 0.54, 1.0, 0.96 * a),
                    Some((0.64, 0.48, 1.0, 0.22 * a)),
                );
                badge_x += 16.0;
            } else if has_unread {
                let dot_cx = badge_x + 2.5;
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 5.0, 5.0, (1.0, 0.36, 0.36, 0.24 * a));
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 2.5, 2.5, (1.0, 0.36, 0.36, 0.96 * a));
                badge_x += 9.5;
            }
            if self.update_available {
                let dot_cx = badge_x + 2.5;
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 5.0, 5.0, (0.894, 0.894, 0.906, 0.28 * a));
                self.surface
                    .fill_ellipse(dot_cx, mid_y, 2.5, 2.5, (0.94, 0.95, 0.97, 0.98 * a));
                badge_x += if has_unread && !self.dnd_active { 9.0 } else { 9.5 };
            }
            if show_awake {
                self.draw_coffee_cup_glyph(
                    badge_x + 5.5,
                    mid_y,
                    0.72,
                    (0.96, 0.72, 0.24, 0.96 * a),
                    Some((0.96, 0.68, 0.18, 0.20 * a)),
                );
                badge_x += 16.0;
            }
            if mic_active {
                self.draw_idle_mic_badge(badge_x + 8.0, y0, h, a);
                badge_x += 20.0;
            }
            let text_x = badge_x - 1.0;
            let text_w = ((x0 + w - (10.0 + hover_pad)) - text_x).max(0.0);
            self.surface.draw_text(
                &clock_str,
                &self.fmt_idle_center,
                rect_f(text_x, y0, text_w, h),
                text_col,
            );
        } else {
            self.surface.draw_text(
                &clock_str,
                &self.fmt_idle_center,
                rect_f(x0 + 8.0, y0, (w - 16.0).max(0.0), h),
                text_col,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_compact_header(
        &mut self,
        cfg: &AppConfig,
        page: IslandPage,
        x0: f32,
        y0: f32,
        w: f32,
        media: &MediaSnapshot,
        ai: &AiQuotaManager,
        weather: &WeatherSnapshot,
        shelf: &ShelfStore,
        stats: &SystemSnapshot,
        battery: &BatteryHealth,
        alpha: f32,
    ) {
        let h = COMPACT_H;
        let mid_y = y0 + h * 0.5;
        let a = alpha.clamp(0.0, 1.0);

        // 收缩为播放小条且正在播放时：用浅蓝色背景填充表示播放进度，
        // 例如播放到 30% 则岛的左侧 30% 显示浅蓝底色。
        if matches!(page, IslandPage::Hub | IslandPage::Media)
            && media.has_session
            && media.is_playing
            && media.duration_secs > 0.1
        {
            let live_pos = (media.position_secs + media.sampled_at.elapsed().as_secs_f64())
                .min(media.duration_secs);
            let frac = (live_pos / media.duration_secs).clamp(0.0, 1.0) as f32;
            if frac > 0.001 {
                self.surface.fill_rounded_rect(
                    rect_f(x0, y0, w * frac, h),
                    0.0,
                    (0.36, 0.70, 1.0, 0.30 * a),
                );
            }
        }

        match page {
            IslandPage::Memo | IslandPage::Stock => {
                self.surface.draw_text(page.title(), &self.fmt_title, rect_f(x0 + 14.0, y0 + 12.0, 160.0, 24.0), (1.0, 1.0, 1.0, a));
            }
            IslandPage::Hub | IslandPage::Media => {
                let art_r = rect_f(x0 + 13.0, mid_y - 14.0, 28.0, 28.0);
                if let Some(bmp) = &self.art_bmp {
                    self.surface.draw_bitmap_rounded(bmp, art_r, 7.0, a);
                } else {
                    self.surface.fill_rounded_rect(
                        art_r,
                        8.0,
                        (
                            media.accent_rgb.0,
                            media.accent_rgb.1,
                            media.accent_rgb.2,
                            0.35 * a,
                        ),
                    );
                }

                let title = if media.has_session {
                    media.title.as_str()
                } else {
                    "No Media Playing"
                };
                let artist = if media.has_session {
                    media.artist.as_str()
                } else {
                    "Click to browse pages"
                };

                let action_w = 88.0;
                let text_right = x0 + w - action_w - 10.0;
                self.surface.draw_text(
                    title,
                    &self.fmt_title,
                    rect_f(x0 + 50.0, y0 + 6.0, (text_right - x0 - 50.0).max(0.0), 18.0),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    artist,
                    &self.fmt_sub,
                    rect_f(x0 + 50.0, y0 + 23.0, (text_right - x0 - 50.0).max(0.0), 15.0),
                    (0.68, 0.71, 0.76, 0.85 * a),
                );

                // 与 v35 一致：折叠态音乐条右侧带上一首 / 播放暂停 / 下一首按钮
                let btn_y = mid_y - 12.0;
                let prev_r = rect_f(x0 + w - action_w, btn_y, 26.0, 24.0);
                let play_r = rect_f(x0 + w - action_w + 31.0, btn_y - 1.0, 26.0, 26.0);
                let next_r = rect_f(x0 + w - action_w + 62.0, btn_y, 26.0, 24.0);

                let prev_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, prev_r));
                let play_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, play_r));
                let next_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, next_r));

                self.surface.draw_glass_button_capsule(
                    cfg,
                    prev_r,
                    12.0,
                    GlassButtonStyle::DarkGlass,
                    if prev_hov { 1.0 } else { 0.0 },
                    0.0,
                    a,
                );
                self.surface.draw_glass_button_capsule(
                    cfg,
                    next_r,
                    12.0,
                    GlassButtonStyle::DarkGlass,
                    if next_hov { 1.0 } else { 0.0 },
                    0.0,
                    a,
                );
                self.surface.draw_glass_button_capsule(
                    cfg,
                    play_r,
                    13.0,
                    GlassButtonStyle::LightGlass,
                    if play_hov { 1.0 } else { 0.0 },
                    0.0,
                    a,
                );

                let dark_ink = (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a);
                let soft_w = (0.94, 0.96, 1.0, 0.94 * a);
                let play_cx = (play_r.left + play_r.right) * 0.5;
                if media.is_playing {
                    self.surface.fill_rounded_rect(
                        rect_f(play_cx - 4.4, mid_y - 5.8, 3.0, 11.6),
                        1.2,
                        dark_ink,
                    );
                    self.surface.fill_rounded_rect(
                        rect_f(play_cx + 1.4, mid_y - 5.8, 3.0, 11.6),
                        1.2,
                        dark_ink,
                    );
                } else {
                    self.surface.fill_triangle(
                        (play_cx - 3.6, mid_y - 6.2),
                        (play_cx - 3.6, mid_y + 6.2),
                        (play_cx + 6.2, mid_y),
                        dark_ink,
                    );
                }

                let prx = (prev_r.left + prev_r.right) * 0.5;
                self.surface
                    .fill_rounded_rect(rect_f(prx - 5.4, mid_y - 4.2, 1.8, 8.4), 0.8, soft_w);
                self.surface.fill_triangle(
                    (prx + 4.1, mid_y - 4.5),
                    (prx + 4.1, mid_y + 4.5),
                    (prx - 3.1, mid_y),
                    soft_w,
                );

                let nrx = (next_r.left + next_r.right) * 0.5;
                self.surface.fill_triangle(
                    (nrx - 4.1, mid_y - 4.5),
                    (nrx - 4.1, mid_y + 4.5),
                    (nrx + 3.1, mid_y),
                    soft_w,
                );
                self.surface
                    .fill_rounded_rect(rect_f(nrx + 3.6, mid_y - 4.2, 1.8, 8.4), 0.8, soft_w);

                self.hits.push(HitBox {
                    rect: prev_r,
                    target: HitTarget::External(IslandAction::MediaPrev),
                });
                self.hits.push(HitBox {
                    rect: play_r,
                    target: HitTarget::External(IslandAction::MediaToggle),
                });
                self.hits.push(HitBox {
                    rect: next_r,
                    target: HitTarget::External(IslandAction::MediaNext),
                });
            }
            IslandPage::Notifications => {
                let bx = x0 + 24.0;
                self.draw_bell_icon_colored(bx, mid_y, 0.92, (0.94, 0.96, 1.0, 0.95 * a));
                let unread = self.unread_notification_count();
                if unread > 0 {
                    self.surface
                        .fill_ellipse(bx + 6.5, mid_y - 6.0, 2.8, 2.8, (1.0, 0.36, 0.36, a));
                }
                self.surface.draw_text(
                    "Notifications",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 140.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                let right_lbl = if unread > 0 {
                    format!("{unread} new")
                } else if self.notif_history.is_empty() {
                    "Clear".to_string()
                } else {
                    format!("{}", self.notif_history.len())
                };
                self.surface.draw_text(
                    &right_lbl,
                    &self.fmt_right,
                    rect_f(x0 + w - 92.0, y0, 76.0, h),
                    if unread > 0 {
                        (1.0, 0.56, 0.56, 0.95 * a)
                    } else {
                        (0.72, 0.76, 0.82, 0.88 * a)
                    },
                );
            }
            IslandPage::Search => {
                self.draw_search_icon(x0 + 24.0, mid_y, 1.0, (0.94, 0.96, 1.0, 0.95 * a));
                self.surface.draw_text(
                    "Web Search",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 140.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    "Click to search",
                    &self.fmt_right,
                    rect_f(x0 + w - 116.0, y0, 100.0, h),
                    (0.68, 0.72, 0.78, 0.84 * a),
                );
            }
            IslandPage::Shelf => {
                let bx = x0 + 15.0;
                let by = mid_y - 9.0;
                self.surface.fill_rounded_rect(
                    rect_f(bx, by, 20.0, 18.0),
                    6.0,
                    (1.0, 1.0, 1.0, 0.12 * a),
                );
                self.draw_shelf_tray_icon(
                    bx + 10.0,
                    mid_y,
                    0.85,
                    (0.894, 0.894, 0.906, 0.95 * a),
                );
                self.surface.draw_text(
                    "Shelf",
                    &self.fmt_title,
                    rect_f(x0 + 43.0, y0, 140.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    &format!("{}/{}", shelf.items().len(), MAX_SHELF_ITEMS),
                    &self.fmt_right,
                    rect_f(x0 + w - 92.0, y0, 76.0, h),
                    (0.76, 0.79, 0.84, 0.90 * a),
                );
            }
            IslandPage::Weather => {
                let kind = if weather.has_data {
                    weather.kind
                } else {
                    WeatherKind::PartlyCloudyDay
                };
                self.draw_weather_icon(x0 + 25.0, mid_y, 0.76, kind, a);
                let title = if weather.has_data && !weather.city.is_empty() {
                    weather.city.as_str()
                } else {
                    "Weather"
                };
                let now_unix = crate::sys::weather::now_unix_secs();
                let stale = weather.is_hourly_stale(now_unix);
                let offline = weather.error.is_some();
                let (right_txt, right_col) = if weather.has_data {
                    let temp_lbl = format_temp(weather.temp_c, cfg.weather_use_fahrenheit);
                    if offline {
                        (
                            format!("{temp_lbl} · Offline"),
                            (0.95, 0.74, 0.34, 0.88 * a),
                        )
                    } else if stale {
                        (
                            format!("{temp_lbl} · Cached"),
                            (0.70, 0.74, 0.82, 0.86 * a),
                        )
                    } else {
                        (temp_lbl, (0.96, 0.97, 1.0, 0.96 * a))
                    }
                } else if weather.loading {
                    ("···".to_string(), (0.76, 0.80, 0.88, 0.88 * a))
                } else {
                    ("—".to_string(), (0.76, 0.80, 0.88, 0.88 * a))
                };
                self.surface.draw_text(
                    title,
                    &self.fmt_title,
                    rect_f(x0 + 46.0, y0, w - 176.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    &right_txt,
                    &self.fmt_right,
                    rect_f(x0 + w - 128.0, y0, 112.0, h),
                    right_col,
                );
            }
            IslandPage::Ai => {
                let prov = self.configured_api_provider();
                let name = custom_pages::api_provider_cn(prov);
                let bal = self.api_provider_balance_text(prov);
                self.draw_sparkle_icon(x0 + 24.0, mid_y, 0.95, (0.94, 0.96, 1.0, a));
                self.surface.draw_text(
                    name,
                    &self.fmt_title,
                    rect_f(x0 + 42.0, y0, 115.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text_themed(
                    cfg,
                    &bal,
                    &self.fmt_right,
                    rect_f(x0 + w - 108.0, y0, 92.0, h),
                    (0.74, 0.80, 0.90, 0.92 * a),
                );
            }
            IslandPage::Timer => {
                let cx = x0 + 24.0;
                let col = if self.timer.running {
                    (0.98, 0.72, 0.24, 0.96 * a)
                } else {
                    (0.88, 0.91, 0.96, 0.92 * a)
                };
                let frac = if self.timer.total_secs > 0 {
                    (self.timer.remaining / self.timer.total_secs as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                self.surface
                    .stroke_ellipse(cx, mid_y, 7.5, 7.5, 1.9, (1.0, 1.0, 1.0, 0.14 * a));
                self.surface
                    .draw_arc(cx, mid_y, 7.5, -90.0, 360.0 * frac, 1.9, col);
                self.surface.draw_text(
                    "Focus Timer",
                    &self.fmt_title,
                    rect_f(x0 + 42.0, y0, 140.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    &format_mmss(self.timer.remaining as f64),
                    &self.fmt_right,
                    rect_f(x0 + w - 92.0, y0, 76.0, h),
                    col,
                );
            }
            IslandPage::Stats => {
                self.draw_stats_pulse_icon(x0 + 24.0, mid_y, 0.95, (0.28, 0.66, 1.0, 0.95 * a));
                self.surface.draw_text(
                    "System Stats",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 120.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    &format!("{}% · {}%", stats.cpu_pct, stats.ram_pct),
                    &self.fmt_right,
                    rect_f(x0 + w - 108.0, y0, 92.0, h),
                    (0.76, 0.82, 0.92, 0.90 * a),
                );
            }
            IslandPage::Converter => {
                self.draw_convert_icon(x0 + 24.0, mid_y, 0.95, (0.88, 0.92, 0.98, 0.95 * a));
                self.surface.draw_text(
                    "Convert",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 120.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    "JPG · PNG · PDF",
                    &self.fmt_right,
                    rect_f(x0 + w - 122.0, y0, 106.0, h),
                    (0.72, 0.76, 0.84, 0.88 * a),
                );
            }
            IslandPage::ScreenTime => {
                self.draw_hourglass_icon(
                    x0 + 24.0,
                    mid_y,
                    0.95,
                    (6.0 / 255.0, 182.0 / 255.0, 212.0 / 255.0, 0.95 * a),
                );
                self.surface.draw_text(
                    "Screen Time",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 120.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                let right_lbl = if !cfg.screen_time_enabled {
                    "Paused".to_string()
                } else {
                    format_duration_short(self.screentime_today_total_secs)
                };
                self.surface.draw_text(
                    &right_lbl,
                    &self.fmt_right,
                    rect_f(x0 + w - 108.0, y0, 92.0, h),
                    (0.76, 0.82, 0.92, 0.90 * a),
                );
            }
            IslandPage::Ticker => {
                self.draw_ticker_module_icon(x0 + 24.0, mid_y, 0.95, (0.94, 0.96, 1.0, 0.95 * a));
                self.surface.draw_text(
                    "Ticker",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 110.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                let right_lbl = if self.ticker_ui.is_active() {
                    self.ticker_ui
                        .remaining_secs_at(Instant::now())
                        .map(format_ticker_countdown)
                        .unwrap_or_else(|| "Active".to_string())
                } else {
                    "Idle banner".to_string()
                };
                self.surface.draw_text(
                    &right_lbl,
                    &self.fmt_right,
                    rect_f(x0 + w - 118.0, y0, 102.0, h),
                    (0.76, 0.82, 0.92, 0.90 * a),
                );
            }
            IslandPage::Battery => {
                self.draw_battery_module_icon(
                    x0 + 24.0,
                    mid_y,
                    1.0,
                    (0.92, 0.94, 0.98, 0.95 * a),
                    battery,
                );
                self.surface.draw_text(
                    "Battery",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 100.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                let right_lbl = format_hub_battery_subtitle(battery);
                self.surface.draw_text(
                    &right_lbl,
                    &self.fmt_right,
                    rect_f(x0 + w - 134.0, y0, 118.0, h),
                    (0.76, 0.82, 0.92, 0.90 * a),
                );
            }
            IslandPage::QrTransfer => {
                self.draw_qr_icon(x0 + 24.0, mid_y, 0.96, (0.92, 0.94, 0.98, 0.95 * a));
                self.surface.draw_text(
                    "QR Drop",
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 110.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                let right_lbl = if self.qr_ui.is_active() {
                    format_qr_countdown(self.qr_ui.snapshot.remaining_secs)
                } else {
                    "Send · Receive".to_string()
                };
                self.surface.draw_text(
                    &right_lbl,
                    &self.fmt_right,
                    rect_f(x0 + w - 134.0, y0, 118.0, h),
                    (0.76, 0.82, 0.92, 0.90 * a),
                );
            }
        }
    }

    fn draw_back_chevron_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx + 2.2, cy - 4.4, cx - 2.4, cy, 1.6, col);
        self.surface
            .draw_line(cx - 2.4, cy, cx + 2.2, cy + 4.4, 1.6, col);
    }

    fn draw_header_settings_button(
        &mut self,
        cfg: &AppConfig,
        gear_r: D2D_RECT_F,
        a: f32,
        update_available: bool,
    ) {
        let gear_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, gear_r));
        let rad = (gear_r.right - gear_r.left) * 0.5;
        self.surface.draw_glass_button_capsule(
            cfg,
            gear_r,
            rad,
            GlassButtonStyle::DarkGlass,
            if gear_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let gcx = (gear_r.left + gear_r.right) * 0.5;
        let gcy = (gear_r.top + gear_r.bottom) * 0.5;
        let gear_col = if gear_hov {
            (0.98, 0.99, 1.0, 0.98 * a)
        } else {
            (0.88, 0.90, 0.94, 0.90 * a)
        };
        self.draw_settings_gear_icon(gcx, gcy, gear_col);
        if update_available {
            let dot_x = gear_r.right - 4.5;
            let dot_y = gear_r.top + 4.5;
            self.surface
                .fill_ellipse(dot_x, dot_y, 4.2, 4.2, (0.04, 0.05, 0.08, 0.72 * a));
            self.surface
                .fill_ellipse(dot_x, dot_y, 2.7, 2.7, (0.92, 0.93, 0.96, 0.98 * a));
        }
        self.hits.push(HitBox {
            rect: gear_r,
            target: HitTarget::External(IslandAction::OpenAppSettings),
        });
    }

    /// Home Hub top bar: subtle clock/title + live mini status pills + icon-only Settings gear.
    fn draw_hub_header(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
        update_available: bool,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let clock_str = format_idle_clock(
            st.wHour,
            st.wMinute,
            crate::sys::stats::effective_uses_24h(),
        );
        let header_y = y0 + DETAIL_HEADER_TOP;
        let pad = 14.0;

        self.surface.draw_text_themed(
            cfg,
            "ChalzDock",
            &self.fmt_title_lg,
            rect_f(x0 + pad, header_y + 5.0, 88.0, 22.0),
            (0.96, 0.97, 1.0, 0.96 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            &format!("·  {clock_str}"),
            &self.fmt_sub,
            rect_f(x0 + pad + 86.0, header_y + 8.0, 86.0, 18.0),
            (0.66, 0.70, 0.78, 0.88 * a),
        );

        let gear_r = detail_header_settings_rect(x0, y0, w);
        let qr_btn_r = hub_header_qr_rect(x0, y0, w);
        let qr_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, qr_btn_r));
        let qr_rad = (qr_btn_r.right - qr_btn_r.left) * 0.5;
        self.surface.draw_glass_button_capsule(
            cfg,
            qr_btn_r,
            qr_rad,
            GlassButtonStyle::DarkGlass,
            if qr_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.draw_qr_icon(
            (qr_btn_r.left + qr_btn_r.right) * 0.5,
            (qr_btn_r.top + qr_btn_r.bottom) * 0.5,
            0.94,
            if qr_hov {
                (0.98, 0.99, 1.0, 0.98 * a)
            } else {
                (0.88, 0.90, 0.95, 0.92 * a)
            },
        );
        if self.qr_ui.is_active() {
            let dot_x = qr_btn_r.right - 4.5;
            let dot_y = qr_btn_r.top + 4.5;
            self.surface
                .fill_ellipse(dot_x, dot_y, 4.0, 4.0, (0.04, 0.05, 0.08, 0.72 * a));
            self.surface
                .fill_ellipse(dot_x, dot_y, 2.6, 2.6, (0.24, 0.88, 0.54, 0.98 * a));
        }
        self.hits.push(HitBox {
            rect: qr_btn_r,
            target: HitTarget::External(IslandAction::SelectPage(page_index_of(
                IslandPage::QrTransfer,
            ))),
        });

        let pill_right = qr_btn_r.left - 8.0;
        let vis = IslandModuleVisibility::from_cfg(cfg);

        if vis.timer && self.timer.running {
            let timer_str = format_mmss(self.timer.remaining as f64);
            let pill_w = 56.0;
            let pill_r = rect_f(pill_right - pill_w, header_y + 4.0, pill_w, 24.0);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, pill_r));
            self.surface.fill_rounded_rect(
                pill_r,
                12.0,
                (0.96, 0.68, 0.18, if hov { 0.28 } else { 0.18 } * a),
            );
            self.surface
                .stroke_rounded_rect(pill_r, 12.0, 0.8, (0.98, 0.74, 0.28, 0.42 * a));
            self.surface.draw_text_themed(
                cfg,
                &timer_str,
                &self.fmt_tiny_center,
                pill_r,
                (0.99, 0.84, 0.46, 0.98 * a),
            );
            self.hits.push(HitBox {
                rect: pill_r,
                target: HitTarget::External(IslandAction::SelectPage(page_index_of(
                    IslandPage::Timer,
                ))),
            });
        }

        let unread = self.unread_notification_count();
        if let Some(pill_r) = hub_header_alerts_pill_rect(
            x0,
            y0,
            w,
            vis,
            self.timer.running,
            unread,
        ) {
            let lbl = format!("{unread} new");
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, pill_r));
            self.surface.fill_rounded_rect(
                pill_r,
                12.0,
                (0.96, 0.34, 0.36, if hov { 0.28 } else { 0.18 } * a),
            );
            self.surface
                .stroke_rounded_rect(pill_r, 12.0, 0.8, (1.0, 0.44, 0.44, 0.42 * a));
            self.surface.draw_text_themed(
                cfg,
                &lbl,
                &self.fmt_tiny_center,
                pill_r,
                (1.0, 0.74, 0.74, 0.98 * a),
            );
            self.hits.push(HitBox {
                rect: pill_r,
                target: HitTarget::External(IslandAction::SelectPage(page_index_of(
                    IslandPage::Notifications,
                ))),
            });
        }

        // Direct entry for the v35 custom Stock page (Memo now lives as a Hub tile).
        for (page, label, btn_r) in [(
            IslandPage::Stock,
            tr!("Stock"),
            hub_header_stock_rect(x0, y0, w),
        )] {
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, btn_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                btn_r,
                12.0,
                GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.draw_text_themed(
                cfg,
                label,
                &self.fmt_tiny_center,
                btn_r,
                (0.94, 0.96, 1.0, 0.94 * a),
            );
            self.hits.push(HitBox {
                rect: btn_r,
                target: HitTarget::External(IslandAction::SelectPage(page_index_of(page))),
            });
        }

        self.draw_header_settings_button(cfg, gear_r, a, update_available);
    }

    /// Home Hub adaptive Bento tile grid (auto-reflows cleanly when modules are hidden).
    #[allow(clippy::too_many_arguments)]
    fn draw_expanded_hub_grid(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        media: &MediaSnapshot,
        ai: &AiQuotaManager,
        weather: &WeatherSnapshot,
        shelf: &ShelfStore,
        stats: &SystemSnapshot,
        battery: &BatteryHealth,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let vis = IslandModuleVisibility::from_cfg(cfg);
        let unread = self.unread_notification_count();

        let media_sub = if media.has_session && !media.title.is_empty() {
            media.title.clone()
        } else {
            "Idle".to_string()
        };
        let weather_sub = if weather.has_data {
            format!(
                "{} \u{00B7} {}",
                format_temp(weather.temp_c, cfg.weather_use_fahrenheit),
                weather.condition
            )
        } else if weather.loading {
            "Updating...".to_string()
        } else {
            "Offline".to_string()
        };
        let stats_sub = format!("{}% CPU \u{00B7} {}%", stats.cpu_pct, stats.ram_pct);
        let screentime_sub =
            format_hub_screentime_subtitle(cfg.screen_time_enabled, self.screentime_today_total_secs);
        let ai_prov = self.configured_api_provider();
        let ai_bal = self.api_provider_balance_text(ai_prov);
        let ai_sub = format!("{} \u{00B7} {}", custom_pages::api_provider_cn(ai_prov), ai_bal);
        let convert_sub = if self.converter_ui.batch.working {
            format!(
                "{}/{}...",
                (self.converter_ui.batch.current_index + 1).min(self.converter_ui.batch.total.max(1)),
                self.converter_ui.batch.total.max(1)
            )
        } else if self.converter_ui.batch.total_saved_bytes() > 0 {
            "Saved".to_string()
        } else if !self.converter_ui.queue.is_empty() {
            format!("{} queued", self.converter_ui.queue.len())
        } else {
            "IMG \u{00B7} PDF".to_string()
        };
        let shelf_count = shelf.items().len();
        let shelf_sub = if shelf_count == 0 {
            "Drop or copy".to_string()
        } else if shelf_count == 1 {
            "1 item".to_string()
        } else {
            format!("{shelf_count} items")
        };
        let timer_sub = if self.timer.running {
            format_mmss(self.timer.remaining as f64)
        } else {
            "Focus".to_string()
        };
        let memo_total = self.memo_store.memos().len();
        let memo_sub = if memo_total > 0 {
            tr!("{} memos").replace("{}", &memo_total.to_string())
        } else {
            tr!("Add a memo").to_string()
        };
        let ticker_sub = if let Some(active) = self.ticker_ui.active_text.as_deref() {
            if let Some(secs) = self.ticker_ui.remaining_secs_at(Instant::now()) {
                format!("{active} \u{00B7} {}", format_ticker_countdown(secs))
            } else {
                active.to_string()
            }
        } else {
            "Custom pill banner".to_string()
        };

        let battery_sub = format_hub_battery_subtitle(battery);

        let all_entries: [(IslandPage, &str, String); 12] = [
            (IslandPage::Media, "Media", media_sub),
            (IslandPage::Weather, "Weather", weather_sub),
            (IslandPage::Stats, "Stats", stats_sub),
            (IslandPage::ScreenTime, "Screen Time", screentime_sub),
            (IslandPage::Ai, "AI", ai_sub),
            (IslandPage::Converter, "Convert", convert_sub),
            (IslandPage::Shelf, "Shelf", shelf_sub),
            (IslandPage::Timer, "Timer", timer_sub),
            (IslandPage::Memo, "Memos", memo_sub),
            (IslandPage::Search, "Search", "Web & URLs".to_string()),
            (IslandPage::Ticker, "Ticker", ticker_sub),
            (IslandPage::Battery, "Battery", battery_sub),
        ];

        let entries: Vec<(IslandPage, &str, String)> = all_entries
            .into_iter()
            .filter(|(page, _, _)| vis.is_page_visible(*page))
            .collect();

        if entries.is_empty() {
            let empty_r = rect_f(x0 + 14.0, content_y + 4.0, (w - 28.0).max(200.0), 74.0);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, empty_r));
            self.surface.fill_rounded_rect(
                empty_r,
                13.0,
                if cfg.is_liquid_glass() {
                    (
                        16.0 / 255.0,
                        18.0 / 255.0,
                        24.0 / 255.0,
                        if hov { 0.44 } else { 0.30 } * a,
                    )
                } else {
                    (
                        22.0 / 255.0,
                        23.0 / 255.0,
                        28.0 / 255.0,
                        if hov { 0.88 } else { 0.68 } * a,
                    )
                },
            );
            self.surface.stroke_rounded_rect(
                empty_r,
                13.0,
                0.9,
                (1.0, 1.0, 1.0, if hov { 0.18 } else { 0.08 } * a),
            );
            self.surface.draw_text_themed(
                cfg,
                "All Hub modules hidden",
                &self.fmt_title,
                rect_f(empty_r.left + 16.0, empty_r.top + 18.0, empty_r.right - empty_r.left - 32.0, 18.0),
                (0.94, 0.96, 0.99, 0.92 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                "Click to open Settings \u{2192} Widgets and enable modules.",
                &self.fmt_tiny,
                rect_f(empty_r.left + 16.0, empty_r.top + 38.0, empty_r.right - empty_r.left - 32.0, 16.0),
                (0.64, 0.68, 0.76, 0.88 * a),
            );
            self.hits.push(HitBox {
                rect: empty_r,
                target: HitTarget::External(hub_empty_state_action()),
            });
            return;
        }

        let tiles = hub_tile_rects_for_count(x0, content_y, w, entries.len());

        for (tile_r, (target_page, title, subtitle)) in tiles.iter().zip(entries.iter()) {
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, *tile_r));
            let fill = if cfg.is_liquid_glass() {
                (
                    16.0 / 255.0,
                    18.0 / 255.0,
                    24.0 / 255.0,
                    if hov { 0.44 } else { 0.30 } * a,
                )
            } else {
                (
                    22.0 / 255.0,
                    23.0 / 255.0,
                    28.0 / 255.0,
                    if hov { 0.88 } else { 0.68 } * a,
                )
            };
            self.surface.fill_rounded_rect(*tile_r, 13.0, fill);
            self.surface.stroke_rounded_rect(
                *tile_r,
                13.0,
                0.9,
                (1.0, 1.0, 1.0, if hov { 0.18 } else { 0.08 } * a),
            );
            if hov {
                self.surface.draw_line(
                    tile_r.left + 10.0,
                    tile_r.top + 0.9,
                    tile_r.right - 10.0,
                    tile_r.top + 0.9,
                    0.85,
                    (1.0, 1.0, 1.0, 0.20 * a),
                );
            }

            let icon_box = rect_f(tile_r.left + 10.0, tile_r.top + 8.0, 26.0, 26.0);
            self.surface.fill_rounded_rect(
                icon_box,
                8.0,
                (1.0, 1.0, 1.0, if hov { 0.12 } else { 0.07 } * a),
            );
            let icx = (icon_box.left + icon_box.right) * 0.5;
            let icy = (icon_box.top + icon_box.bottom) * 0.5;
            let ic = if hov {
                (0.98, 0.99, 1.0, 0.98 * a)
            } else {
                (0.90, 0.92, 0.96, 0.92 * a)
            };
            self.draw_module_icon(*target_page, icx, icy, ic, weather, battery, unread);

            let tx = tile_r.left + 10.0;
            let tw = (tile_r.right - 10.0 - tx).max(40.0);
            self.surface.draw_text_themed(
                cfg,
                title,
                &self.fmt_title,
                rect_f(tx, tile_r.top + 38.0, tw, 16.0),
                (0.96, 0.97, 0.99, 0.98 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                subtitle,
                &self.fmt_tiny,
                rect_f(tx, tile_r.top + 55.0, tw, 14.0),
                (0.64, 0.68, 0.76, 0.88 * a),
            );

            self.hits.push(HitBox {
                rect: *tile_r,
                target: HitTarget::External(IslandAction::SelectPage(page_index_of(*target_page))),
            });
        }
    }

    /// Unified Detail Header shown on every non-Hub expanded page:
    /// Left: icon-only `<` Back button + module glyph + module title (or Claude/ChatGPT switcher on AI).
    /// Right: module-specific compact controls + icon-only Settings gear.
    #[allow(clippy::too_many_arguments)]
    fn draw_unified_detail_header(
        &mut self,
        cfg: &AppConfig,
        page: IslandPage,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
        weather: &WeatherSnapshot,
        battery: &BatteryHealth,
        update_available: bool,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let back_r = detail_header_back_rect(x0, y0);
        if back_r.right <= x0 + w {
            let back_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, back_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                back_r,
                14.0,
                GlassButtonStyle::DarkGlass,
                if back_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.draw_back_chevron_icon(
                (back_r.left + back_r.right) * 0.5,
                (back_r.top + back_r.bottom) * 0.5,
                if back_hov {
                    (0.98, 0.99, 1.0, a)
                } else {
                    (0.88, 0.90, 0.95, 0.92 * a)
                },
            );
            self.hits.push(HitBox {
                rect: back_r,
                target: HitTarget::External(IslandAction::SelectPage(IslandPage::HUB_INDEX)),
            });
        }

        if page == IslandPage::Ai {
            self.draw_configured_ai_header(cfg, x0, y0, w, a);
        } else {
            let mid_y = (back_r.top + back_r.bottom) * 0.5;
            let icon_cx = back_r.right + 16.0;
            let unread = self.unread_notification_count();
            self.draw_module_icon(
                page,
                icon_cx,
                mid_y,
                (0.94, 0.96, 1.0, 0.95 * a),
                weather,
                battery,
                unread,
            );

            self.surface.draw_text_themed(
                cfg,
                page.title(),
                &self.fmt_title_lg,
                rect_f(icon_cx + 15.0, y0 + DETAIL_HEADER_TOP + 5.0, 130.0, 22.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );

            // Module-specific right-side header controls
            match page {
                IslandPage::Weather => {
                    self.draw_weather_header_right(cfg, x0, y0, w, a, weather);
                }
                IslandPage::Stats => {
                    self.draw_stats_header_right(cfg, x0, y0, w, a);
                }
                IslandPage::Converter => {
                    self.draw_converter_header_right(cfg, x0, y0, w, a);
                }
                IslandPage::ScreenTime => {
                    self.draw_screentime_header_right(cfg, x0, y0, w, a);
                }
                IslandPage::Ticker => {
                    self.draw_ticker_header_right(cfg, x0, y0, w, a);
                }
                IslandPage::Battery => {
                    self.draw_battery_header_right(cfg, x0, y0, w, a, battery);
                }
                IslandPage::QrTransfer => {
                    self.draw_qr_header_right(cfg, x0, y0, w, a);
                }
                _ => {}
            }
        }

        // Rightmost icon-only Settings gear button (omitted when too narrow to keep >= 6 DIP clearance)
        if let Some(gear_r) = detail_header_settings_rect_opt(x0, y0, w) {
            self.draw_header_settings_button(cfg, gear_r, a, update_available);
        }
    }

    fn draw_settings_gear_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        // Crisp monochrome platinum gear vector glyph (inner hub + body ring + 8 radial teeth)
        self.surface.stroke_ellipse(cx, cy, 2.2, 2.2, 1.35, rgba);
        self.surface.stroke_ellipse(cx, cy, 4.9, 4.9, 1.45, rgba);
        for i in 0..8 {
            let angle = (i as f32 * 45.0).to_radians();
            let (s, c) = angle.sin_cos();
            self.surface.draw_line(
                cx + 4.9 * c,
                cy + 4.9 * s,
                cx + 6.8 * c,
                cy + 6.8 * s,
                1.5,
                rgba,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_module_icon(
        &self,
        page: IslandPage,
        icx: f32,
        icy: f32,
        ic: (f32, f32, f32, f32),
        weather: &WeatherSnapshot,
        battery: &BatteryHealth,
        unread_count: usize,
    ) {
        match page {
            IslandPage::Memo => {
                self.surface.fill_rounded_rect(rect_f(icx - 5.0, icy - 6.0, 10.0, 12.0), 1.5, ic);
                self.surface.fill_rounded_rect(rect_f(icx - 3.0, icy - 4.0, 6.0, 1.2), 0.4, ic);
            }
            IslandPage::Stock => {
                self.surface.fill_rounded_rect(rect_f(icx - 5.0, icy + 1.0, 2.0, 5.0), 0.6, ic);
                self.surface.fill_rounded_rect(rect_f(icx - 1.5, icy - 2.0, 2.0, 8.0), 0.6, ic);
                self.surface.fill_rounded_rect(rect_f(icx + 2.0, icy - 5.0, 2.0, 11.0), 0.6, ic);
            }
            IslandPage::Hub => {
                // Crisp 2x2 grid icon
                for (dx, dy) in [(-3.4, -3.4), (1.0, -3.4), (-3.4, 1.0), (1.0, 1.0)] {
                    self.surface
                        .fill_rounded_rect(rect_f(icx + dx, icy + dy, 3.0, 3.0), 0.8, ic);
                }
            }
            IslandPage::Media => {
                // Crisp beamed eighth-note vector icon
                self.surface
                    .draw_line(icx - 2.3, icy + 3.6, icx - 2.3, icy - 4.1, 1.4, ic);
                self.surface
                    .draw_line(icx + 4.1, icy + 2.4, icx + 4.1, icy - 5.3, 1.4, ic);
                self.surface
                    .draw_line(icx - 2.6, icy - 4.1, icx + 4.4, icy - 5.3, 1.85, ic);
                self.surface.fill_ellipse(icx - 3.9, icy + 3.8, 2.25, 1.75, ic);
                self.surface.fill_ellipse(icx + 2.5, icy + 2.6, 2.25, 1.75, ic);
            }
            IslandPage::Notifications => {
                self.draw_bell_icon_colored(icx, icy, 0.88, ic);
                if unread_count > 0 {
                    // Coral unread badge dot
                    let bx = icx + 5.6;
                    let by = icy - 5.0;
                    self.surface
                        .fill_ellipse(bx, by, 2.8, 2.8, (1.0, 0.36, 0.36, ic.3.max(0.85)));
                }
            }
            IslandPage::Search => {
                self.draw_search_icon(icx, icy, 0.96, ic);
            }
            IslandPage::Shelf => {
                self.draw_shelf_tray_icon(icx, icy, 0.96, ic);
            }
            IslandPage::Weather => {
                let kind = if weather.has_data {
                    weather.kind
                } else {
                    WeatherKind::PartlyCloudyDay
                };
                self.draw_weather_icon(icx, icy, 0.72, kind, ic.3);
            }
            IslandPage::Ai => {
                self.draw_sparkle_icon(icx, icy, 0.96, ic);
            }
            IslandPage::Timer => {
                let tc = if self.timer.running {
                    (0.98, 0.72, 0.24, ic.3)
                } else {
                    ic
                };
                self.surface.stroke_ellipse(icx, icy + 0.5, 5.2, 5.2, 1.4, tc);
                self.surface
                    .draw_line(icx, icy + 0.5, icx, icy - 2.6, 1.3, tc);
                self.surface
                    .draw_line(icx, icy + 0.5, icx + 2.4, icy + 1.5, 1.3, tc);
                self.surface
                    .draw_line(icx - 1.9, icy - 6.0, icx + 1.9, icy - 6.0, 1.4, tc);
            }
            IslandPage::Stats => {
                self.draw_stats_pulse_icon(icx, icy, 0.96, (0.28, 0.66, 1.0, ic.3));
            }
            IslandPage::Converter => {
                self.draw_convert_icon(icx, icy, 0.96, ic);
            }
            IslandPage::ScreenTime => {
                self.draw_hourglass_icon(
                    icx,
                    icy,
                    0.96,
                    (6.0 / 255.0, 182.0 / 255.0, 212.0 / 255.0, ic.3),
                );
            }
            IslandPage::Ticker => {
                self.draw_ticker_module_icon(icx, icy, 0.96, ic);
            }
            IslandPage::Battery => {
                self.draw_battery_module_icon(icx, icy, 1.0, ic, battery);
            }
            IslandPage::QrTransfer => {
                self.draw_qr_icon(icx, icy, 0.96, ic);
            }
        }
    }

    fn draw_shelf_tray_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        rgba: (f32, f32, f32, f32),
    ) {
        self.surface.draw_line(
            cx - 3.6 * scale,
            cy - 4.0 * scale,
            cx + 3.6 * scale,
            cy - 4.0 * scale,
            1.25,
            rgba,
        );
        self.surface.stroke_rounded_rect(
            rect_f(
                cx - 5.8 * scale,
                cy - 1.3 * scale,
                11.6 * scale,
                6.4 * scale,
            ),
            2.2 * scale,
            1.35,
            rgba,
        );
        self.surface.draw_line(
            cx - 2.4 * scale,
            cy + 1.5 * scale,
            cx + 2.4 * scale,
            cy + 1.5 * scale,
            1.2,
            rgba,
        );
    }

    fn draw_waveform(
        &self,
        start_x: f32,
        mid_y: f32,
        playing: bool,
        rgb: (f32, f32, f32),
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let base_heights = [5.0f32, 11.0, 15.0, 9.0, 5.0];
        let phase_offsets = [0.0f32, 1.2, 2.4, 3.6, 4.8];
        for i in 0..5 {
            let bh = if playing {
                let s = ((self.wave_phase + phase_offsets[i]).sin() + 1.0) * 0.5;
                4.0 + s * 13.0
            } else {
                base_heights[i] * 0.45
            };
            let bx = start_x + i as f32 * 5.4;
            self.surface.fill_rounded_rect(
                rect_f(bx, mid_y - bh * 0.5, 3.0, bh),
                1.5,
                (rgb.0, rgb.1, rgb.2, 0.95 * a),
            );
        }
    }

    /// Tab 0: Music Center (album art, interactive scrubber, balanced transport + volume bar).
    #[allow(clippy::too_many_arguments)]
    fn draw_expanded_media(
        &mut self,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        cfg: &AppConfig,
        media: &MediaSnapshot,
        audio: AudioState,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let inner_w = w - pad * 2.0;

        // Soft ambient radial glow behind 60x60 rounded album artwork tinted by accent_rgb
        let art = rect_f(x0 + pad, content_y + 4.0, 60.0, 60.0);
        let art_cx = art.left + 30.0;
        let art_cy = art.top + 30.0;
        if media.has_session {
            let (ar, ag, ab) = media.accent_rgb;
            self.surface
                .fill_ellipse(art_cx, art_cy, 40.0, 36.0, (ar, ag, ab, 0.11 * a));
            self.surface
                .fill_ellipse(art_cx, art_cy, 33.0, 31.0, (ar, ag, ab, 0.15 * a));
        }

        if let Some(bmp) = &self.art_bmp {
            self.surface.draw_bitmap_rounded(bmp, art, 12.0, a);
            self.surface
                .stroke_rounded_rect(art, 12.0, 0.85, (1.0, 1.0, 1.0, 0.16 * a));
        } else {
            self.draw_glass_plate(art, 12.0, a, 0.24);
            let nc = (0.90, 0.93, 0.98, 0.86 * a);
            let nx = art.left + 20.0;
            let ny = art.top + 17.0;
            self.surface
                .draw_line(nx + 4.0, ny + 22.0, nx + 4.0, ny + 4.0, 1.9, nc);
            self.surface
                .draw_line(nx + 18.0, ny + 19.0, nx + 18.0, ny + 1.0, 1.9, nc);
            self.surface
                .draw_line(nx + 3.5, ny + 4.0, nx + 18.5, ny + 1.0, 2.4, nc);
            self.surface.fill_ellipse(nx + 1.5, ny + 22.5, 4.0, 3.0, nc);
            self.surface
                .fill_ellipse(nx + 15.5, ny + 19.5, 4.0, 3.0, nc);
        }

        let title = if media.has_session {
            media.title.as_str()
        } else {
            "Not Playing"
        };
        let artist = if media.has_session {
            media.artist.as_str()
        } else {
            "Play music in Spotify or browser"
        };
        let text_x = art.right + 12.0;
        let text_w = (x0 + w - pad - 36.0 - text_x).max(80.0);
        self.surface.draw_text(
            title,
            &self.fmt_title_lg,
            rect_f(text_x, content_y + 11.0, text_w, 22.0),
            (0.98, 0.99, 1.0, a),
        );
        self.surface.draw_text(
            artist,
            &self.fmt_sub,
            rect_f(text_x, content_y + 35.0, text_w, 18.0),
            (0.70, 0.74, 0.80, 0.90 * a),
        );
        // Ensure waveform & progress fill stay luminous even on dark album artwork
        let (ar, ag, ab) = media.accent_rgb;
        let luma = 0.2126 * ar + 0.7152 * ag + 0.0722 * ab;
        let lifted_accent = if luma < 0.62 {
            let t = ((0.68 - luma) / 0.68).clamp(0.0, 0.85);
            (
                ar + (0.94 - ar) * t,
                ag + (0.96 - ag) * t,
                ab + (1.0 - ab) * t,
            )
        } else {
            (ar, ag, ab)
        };
        self.draw_waveform(
            x0 + w - pad - 26.0,
            content_y + 34.0,
            media.is_playing,
            lifted_accent,
            a,
        );

        // Sleek 5px interactive progress scrubber
        let bar_y = content_y + 76.0;
        let bar_x = x0 + pad + 38.0;
        let bar_w = (inner_w - 76.0).max(80.0);
        let mut live_pos = if media.is_playing {
            (media.position_secs + media.sampled_at.elapsed().as_secs_f64())
                .min(media.duration_secs.max(media.position_secs))
        } else {
            media.position_secs
        };
        self.media_duration_secs = media.duration_secs;
        self.media_seek_rail = (media.duration_secs > 1.0)
            .then(|| rect_f(bar_x, bar_y, bar_w, 5.0));
        let seek_dragging = self.media_seek_drag.is_some();
        if let Some(f) = self.media_seek_drag {
            if media.duration_secs > 0.1 {
                live_pos = (f as f64) * media.duration_secs;
            }
        }
        let frac = if media.duration_secs > 0.1 {
            (live_pos / media.duration_secs).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let scrub_hit = rect_f(bar_x, bar_y - 10.0, bar_w, 25.0);
        let scrub_hov = seek_dragging
            || self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, scrub_hit));

        self.surface.draw_text(
            &format_mmss(live_pos),
            &self.fmt_tiny,
            rect_f(x0 + pad, bar_y - 5.5, 34.0, 16.0),
            (0.76, 0.80, 0.86, 0.94 * a),
        );
        self.surface.fill_rounded_rect(
            rect_f(bar_x, bar_y, bar_w, 5.0),
            2.5,
            (1.0, 1.0, 1.0, if seek_dragging { 0.22 } else { 0.16 } * a),
        );
        let fill_col = (
            (lifted_accent.0 * 0.35 + 0.65).clamp(0.0, 1.0),
            (lifted_accent.1 * 0.35 + 0.65).clamp(0.0, 1.0),
            (lifted_accent.2 * 0.35 + 0.65).clamp(0.0, 1.0),
            0.98 * a,
        );
        let fill_w = (bar_w * frac).max(0.0);
        if fill_w > 1.0 {
            self.surface
                .fill_rounded_rect(rect_f(bar_x, bar_y, fill_w, 5.0), 2.5, fill_col);
        }
        if media.duration_secs > 1.0 {
            let dot_r = if seek_dragging {
                5.4
            } else if scrub_hov {
                4.6
            } else {
                3.2
            };
            if seek_dragging {
                self.surface.fill_ellipse(
                    bar_x + fill_w,
                    bar_y + 2.5,
                    dot_r + 4.5,
                    dot_r + 4.5,
                    (0.94, 0.96, 1.0, 0.16 * a),
                );
            }
            self.surface.fill_ellipse(
                bar_x + fill_w,
                bar_y + 2.5,
                dot_r,
                dot_r,
                (0.98, 0.99, 1.0, a),
            );
        }
        self.surface.draw_text(
            &format_mmss(media.duration_secs),
            &self.fmt_tiny_right,
            rect_f(x0 + w - pad - 34.0, bar_y - 5.5, 34.0, 16.0),
            (0.76, 0.80, 0.86, 0.94 * a),
        );
        if media.duration_secs > 1.0 {
            if let Some((mx, _)) = self.mouse_pos {
                let seek_frac = ((mx - bar_x) / bar_w).clamp(0.0, 1.0) as f64;
                self.hits.push(HitBox {
                    rect: scrub_hit,
                    target: HitTarget::External(IslandAction::MediaSeek(
                        seek_frac * media.duration_secs,
                    )),
                });
            }
        }

        // Dead-center transport controls + sleek right-side mute & volume slider
        let ctrl_y = content_y + 94.0;
        let ctrl_mid = ctrl_y + 19.0;
        let center_x = x0 + w * 0.5;

        let play_r = rect_f(center_x - 21.0, ctrl_y, 42.0, 38.0);
        let prev_r = rect_f(play_r.left - 8.0 - 36.0, ctrl_y + 2.0, 36.0, 34.0);
        let next_r = rect_f(play_r.right + 8.0, ctrl_y + 2.0, 36.0, 34.0);

        let play_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, play_r));
        let prev_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, prev_r));
        let next_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, next_r));

        self.surface.draw_glass_button_capsule(
            cfg,
            prev_r,
            17.0,
            GlassButtonStyle::DarkGlass,
            if prev_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.surface.draw_glass_button_capsule(
            cfg,
            next_r,
            17.0,
            GlassButtonStyle::DarkGlass,
            if next_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.surface.draw_glass_button_capsule(
            cfg,
            play_r,
            19.0,
            GlassButtonStyle::LightGlass,
            if play_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );

        let dark_ink = (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a);
        let soft_w = (0.94, 0.96, 1.0, 0.94 * a);
        let play_cx = (play_r.left + play_r.right) * 0.5;
        if media.is_playing {
            self.surface.fill_rounded_rect(
                rect_f(play_cx - 5.4, ctrl_mid - 6.5, 3.5, 13.0),
                1.4,
                dark_ink,
            );
            self.surface.fill_rounded_rect(
                rect_f(play_cx + 1.9, ctrl_mid - 6.5, 3.5, 13.0),
                1.4,
                dark_ink,
            );
        } else {
            self.surface.fill_triangle(
                (play_cx - 4.2, ctrl_mid - 7.0),
                (play_cx - 4.2, ctrl_mid + 7.0),
                (play_cx + 7.4, ctrl_mid),
                dark_ink,
            );
        }

        let prx = (prev_r.left + prev_r.right) * 0.5;
        self.surface
            .fill_rounded_rect(rect_f(prx - 6.8, ctrl_mid - 5.2, 2.1, 10.4), 0.9, soft_w);
        self.surface.fill_triangle(
            (prx + 5.2, ctrl_mid - 5.6),
            (prx + 5.2, ctrl_mid + 5.6),
            (prx - 4.0, ctrl_mid),
            soft_w,
        );

        let nrx = (next_r.left + next_r.right) * 0.5;
        self.surface.fill_triangle(
            (nrx - 5.2, ctrl_mid - 5.6),
            (nrx - 5.2, ctrl_mid + 5.6),
            (nrx + 4.0, ctrl_mid),
            soft_w,
        );
        self.surface
            .fill_rounded_rect(rect_f(nrx + 4.7, ctrl_mid - 5.2, 2.1, 10.4), 0.9, soft_w);

        self.hits.push(HitBox {
            rect: play_r,
            target: HitTarget::External(IslandAction::MediaToggle),
        });
        self.hits.push(HitBox {
            rect: prev_r,
            target: HitTarget::External(IslandAction::MediaPrev),
        });
        self.hits.push(HitBox {
            rect: next_r,
            target: HitTarget::External(IslandAction::MediaNext),
        });

        // Compact right-side speaker toggle + slim volume slider + 1-click output quick-switcher
        let out_btn = media_output_button_rect(x0, content_y, w);
        let sp_btn = rect_f(next_r.right + 12.0, ctrl_mid - 13.0, 26.0, 26.0);
        let vol_x = sp_btn.right + 7.0;
        let vol_w = (out_btn.left - 8.0 - vol_x).max(40.0);
        let sp_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, sp_btn));
        self.surface.draw_glass_button_capsule(
            cfg,
            sp_btn,
            13.0,
            GlassButtonStyle::DarkGlass,
            if sp_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let sp_col = if audio.muted {
            (0.96, 0.42, 0.42, a)
        } else {
            (0.90, 0.93, 0.98, 0.94 * a)
        };
        self.surface.draw_speaker_icon(
            sp_btn.left + 5.5,
            ctrl_mid,
            audio.volume,
            audio.muted,
            sp_col,
        );
        self.hits.push(HitBox {
            rect: sp_btn,
            target: HitTarget::External(IslandAction::ToggleMute),
        });

        let vol_y = ctrl_mid - 2.25;
        let vol_hit = rect_f(vol_x, vol_y - 10.0, vol_w, 24.5);
        let vol_dragging = self.media_vol_drag.is_some();
        self.media_vol_rail = Some(rect_f(vol_x, vol_y, vol_w, 4.5));
        let vol_hov = vol_dragging
            || self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, vol_hit));
        self.surface.fill_rounded_rect(
            rect_f(vol_x, vol_y, vol_w, 4.5),
            2.25,
            (1.0, 1.0, 1.0, if vol_dragging { 0.22 } else { 0.14 } * a),
        );
        let disp_vol = self
            .media_vol_drag
            .unwrap_or_else(|| audio.volume.clamp(0.0, 1.0));
        let v_fill = if audio.muted && !vol_dragging {
            0.0
        } else {
            vol_w * disp_vol
        };
        if v_fill > 1.0 {
            self.surface.fill_rounded_rect(
                rect_f(vol_x, vol_y, v_fill, 4.5),
                2.25,
                (0.92, 0.94, 0.98, 0.92 * a),
            );
        }
        if vol_hov {
            let vr = if vol_dragging { 5.4 } else { 4.2 };
            if vol_dragging {
                self.surface.fill_ellipse(
                    vol_x + v_fill,
                    ctrl_mid,
                    vr + 4.2,
                    vr + 4.2,
                    (0.94, 0.96, 1.0, 0.16 * a),
                );
            }
            self.surface.fill_ellipse(
                vol_x + v_fill,
                ctrl_mid,
                vr,
                vr,
                (0.98, 0.99, 1.0, a),
            );
        }
        if let Some((mx, _)) = self.mouse_pos {
            let v_target = ((mx - vol_x) / vol_w).clamp(0.0, 1.0);
            self.hits.push(HitBox {
                rect: vol_hit,
                target: HitTarget::External(IslandAction::SetVolume(v_target)),
            });
        }

        let out_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, out_btn));
        self.surface.draw_glass_button_capsule(
            cfg,
            out_btn,
            13.0,
            if self.output_picker_open {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if out_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let out_col = if self.output_picker_open {
            dark_ink
        } else {
            (0.90, 0.93, 0.98, 0.94 * a)
        };
        self.draw_headphones_icon((out_btn.left + out_btn.right) * 0.5, ctrl_mid, out_col);
        self.hits.push(HitBox {
            rect: out_btn,
            target: HitTarget::ToggleAudioOutputPicker,
        });

        // FolderPlayer repeat mode toggle (Loop all / Loop one / Shuffle) —
        // placed beside prev/next, leaving the left edge free for the track counter.
        let repeat_w = 62.0;
        let repeat_r = rect_f(prev_r.left - 6.0 - repeat_w, ctrl_y + 4.0, repeat_w, 30.0);
        let repeat_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, repeat_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            repeat_r,
            13.0,
            GlassButtonStyle::DarkGlass,
            if repeat_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let repeat_label = match media.repeat_mode {
            crate::sys::folder_player::RepeatMode::RepeatAll => tr!("Loop all"),
            crate::sys::folder_player::RepeatMode::RepeatOne => tr!("Loop one"),
            crate::sys::folder_player::RepeatMode::Shuffle => tr!("Shuffle"),
        };
        self.surface.draw_text(
            repeat_label,
            &self.fmt_tiny_center,
            rect_f(repeat_r.left + 3.0, repeat_r.top + 8.0, repeat_r.right - repeat_r.left - 6.0, 16.0),
            (0.90, 0.93, 0.98, 0.94 * a),
        );
        self.hits.push(HitBox {
            rect: repeat_r,
            target: HitTarget::External(IslandAction::MediaToggleRepeat),
        });

        // Local music library track list — matches the optimized 1.5.2 (v35) layout:
        // the list starts right below the controls (ctrl_y + 46) with a compact
        // `start+1 / shown_end / total` counter aligned above it.
        let list_y = ctrl_y + 46.0;
        let list_h = (content_y + 338.0 - list_y).max(104.0);
        let list_x = x0 + pad;
        let list_w = inner_w;
        self.music_list_rect = Some(rect_f(list_x, list_y, list_w, list_h));
        self.music_track_count = media.track_list.len();
        if !media.track_list.is_empty() && !self.output_picker_open {
            let row_h = 21.0;
            let visible = ((list_h - 8.0) / row_h).floor() as usize;
            let max_start = media.track_list.len().saturating_sub(visible.max(1));
            self.music_scroll = self.music_scroll.min(max_start);
            let start = self.music_scroll;
            let rows = media.track_list.len().min(visible.max(1));
            self.surface.fill_rounded_rect(
                rect_f(list_x, list_y, list_w, list_h),
                12.0,
                (1.0, 1.0, 1.0, 0.07 * a),
            );
            let clip = self.surface.push_rounded_clip(
                rect_f(list_x, list_y, list_w, list_h),
                12.0,
            );
            for (slot, track) in media.track_list.iter().enumerate().skip(start).take(rows) {
                let idx = slot;
                let row_y = list_y + 4.0 + (slot - start) as f32 * row_h;
                let row_r = rect_f(list_x + 6.0, row_y, list_w - 12.0, row_h - 3.0);
                let is_current = idx == media.current_index;
                let row_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, row_r));
                if is_current {
                    self.surface.fill_rounded_rect(
                        row_r,
                        8.0,
                        (0.95, 0.97, 1.0, 0.16 * a),
                    );
                } else if row_hov {
                    self.surface.fill_rounded_rect(
                        row_r,
                        8.0,
                        (1.0, 1.0, 1.0, 0.09 * a),
                    );
                }
                let num = format!("{:02}", idx + 1);
                self.surface.draw_text(
                    &num,
                    &self.fmt_tiny_right,
                    rect_f(row_r.left + 4.0, row_r.top + 3.0, 24.0, 16.0),
                    if is_current {
                        (0.95, 0.97, 1.0, 1.0 * a)
                    } else {
                        (0.62, 0.67, 0.75, 0.82 * a)
                    },
                );
                let title_col = if is_current {
                    (1.0, 1.0, 1.0, 1.0 * a)
                } else {
                    (0.82, 0.86, 0.92, 0.92 * a)
                };
                let status_text = if is_current {
                    tr!("Playing").to_string()
                } else {
                    String::new()
                };
                let status_w = if is_current { 54.0 } else { 0.0 };
                let title_format = if is_current {
                    &self.fmt_sub_bold
                } else {
                    &self.fmt_sub
                };
                self.surface.draw_text(
                    &track.title,
                    title_format,
                    rect_f(row_r.left + 34.0, row_r.top + 3.0, row_r.right - row_r.left - 44.0 - status_w, 16.0),
                    title_col,
                );
                if is_current {
                    self.surface.draw_text(
                        &status_text,
                        &self.fmt_tiny,
                        rect_f(row_r.right - status_w - 4.0, row_r.top + 3.0, status_w, 16.0),
                        (0.90, 0.94, 1.0, 0.92 * a),
                    );
                }
                self.hits.push(HitBox {
                    rect: row_r,
                    target: HitTarget::External(IslandAction::MediaSelectTrack(idx)),
                });
            }
            if clip {
                self.surface.pop_rounded_clip();
            }
            let shown_end = (start + rows).min(media.track_list.len());
            let stats_y = ctrl_y + 11.0;
            let stats_h = 16.0;
            let stats_left = format!("{}", start + 1);
            let stats_mid = format!("{}", shown_end);
            let stats_tail = format!("{}", media.track_list.len());
            let stats_sep = "/";
            let stats_digit_w = |text: &str| if text.len() >= 2 { 15.0 } else { 9.0 };
            let stats_left_w = stats_digit_w(&stats_left);
            let stats_sep_w = if stats_left.len() >= 2 || stats_mid.len() >= 2 || stats_tail.len() >= 2 { 5.0 } else { 4.0 };
            let stats_mid_w = stats_digit_w(&stats_mid);
            let stats_tail_w = stats_digit_w(&stats_tail) + 6.0;
            let mut stats_x = list_x + 2.0;
            let stats_cols = [
                (stats_left, stats_left_w, (0.62, 0.94, 0.72, 0.95 * a), &self.fmt_tiny_right),
                (stats_sep.to_string(), stats_sep_w, (0.48, 0.52, 0.60, 0.70 * a), &self.fmt_tiny_right),
                (stats_mid, stats_mid_w, (1.0, 0.18, 0.22, 0.95 * a), &self.fmt_tiny_right),
                (stats_sep.to_string(), stats_sep_w, (0.48, 0.52, 0.60, 0.70 * a), &self.fmt_tiny_right),
                (stats_tail, stats_tail_w, (1.0, 1.0, 1.0, 0.98 * a), &self.fmt_sub_bold),
            ];
            for (text, width, color, fmt) in stats_cols {
                self.surface.draw_text(
                    &text,
                    fmt,
                    rect_f(stats_x, stats_y, width, stats_h),
                    color,
                );
                stats_x += width;
            }
        }

        if self.output_picker_open {
            let plate_r = media_audio_drawer_rect(x0, content_y, w, self.audio_outputs.len());
            self.draw_glass_plate(plate_r, 16.0, a, 0.30);
            self.surface.draw_text(
                "AUDIO OUTPUT",
                &self.fmt_tiny,
                rect_f(plate_r.left + 12.0, plate_r.top + 8.0, inner_w - 24.0, 14.0),
                (0.66, 0.70, 0.78, 0.78 * a),
            );
            let total_outputs = self.audio_outputs.len();
            let start = clamp_output_scroll(self.output_scroll, total_outputs);
            if total_outputs > AUDIO_OUTPUT_VISIBLE_ROWS {
                let end = (start + AUDIO_OUTPUT_VISIBLE_ROWS).min(total_outputs);
                let scroll_label = format!("{}-{} / {}", start + 1, end, total_outputs);
                self.surface.draw_text(
                    &scroll_label,
                    &self.fmt_tiny_right,
                    rect_f(plate_r.left + 12.0, plate_r.top + 8.0, inner_w - 24.0, 14.0),
                    (0.66, 0.70, 0.78, 0.78 * a),
                );
            }
            if self.audio_outputs.is_empty() {
                let empty_r = media_audio_row_rect(plate_r, 0);
                self.surface.draw_text(
                    "No output devices found",
                    &self.fmt_center,
                    empty_r,
                    (0.66, 0.70, 0.78, 0.82 * a),
                );
            } else {
                let visible: Vec<(String, String, bool)> = self
                    .audio_outputs
                    .iter()
                    .skip(start)
                    .take(AUDIO_OUTPUT_VISIBLE_ROWS)
                    .map(|d| (d.id.clone(), d.name.clone(), d.is_default))
                    .collect();
                for (idx, (dev_id, dev_name, is_default)) in visible.into_iter().enumerate() {
                    let row_r = media_audio_row_rect(plate_r, idx);
                    let pill_r = rect_f(
                        row_r.left,
                        row_r.top + 1.0,
                        row_r.right - row_r.left,
                        (row_r.bottom - row_r.top - 2.0).max(1.0),
                    );
                    let hov = self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, row_r));
                    let row_cy = (pill_r.top + pill_r.bottom) * 0.5;
                    let dot_cx = pill_r.left + 13.0;
                    if is_default {
                        self.surface.fill_rounded_rect(
                            pill_r,
                            10.0,
                            (1.0, 1.0, 1.0, if hov { 0.16 * a } else { 0.12 * a }),
                        );
                        self.surface.stroke_rounded_rect(
                            pill_r,
                            10.0,
                            0.8,
                            (1.0, 1.0, 1.0, 0.20 * a),
                        );
                        self.surface.fill_ellipse(
                            dot_cx,
                            row_cy,
                            4.8,
                            4.8,
                            (0.46, 0.82, 1.0, 0.28 * a),
                        );
                        self.surface.fill_ellipse(
                            dot_cx,
                            row_cy,
                            2.5,
                            2.5,
                            (0.74, 0.92, 1.0, 0.98 * a),
                        );
                    } else if hov {
                        self.surface
                            .fill_rounded_rect(pill_r, 10.0, (1.0, 1.0, 1.0, 0.08 * a));
                        self.surface.stroke_ellipse(
                            dot_cx,
                            row_cy,
                            2.4,
                            2.4,
                            1.0,
                            (0.76, 0.80, 0.88, 0.42 * a),
                        );
                    } else {
                        self.surface.stroke_ellipse(
                            dot_cx,
                            row_cy,
                            2.4,
                            2.4,
                            1.0,
                            (0.64, 0.68, 0.76, 0.26 * a),
                        );
                    }
                    let name_w = (pill_r.right - (pill_r.left + 26.0) - 10.0).max(40.0);
                    self.surface.draw_text(
                        &dev_name,
                        if is_default {
                            &self.fmt_title
                        } else {
                            &self.fmt_sub
                        },
                        rect_f(
                            pill_r.left + 26.0,
                            pill_r.top,
                            name_w,
                            pill_r.bottom - pill_r.top,
                        ),
                        if is_default {
                            (0.97, 0.98, 1.0, 0.98 * a)
                        } else {
                            (0.80, 0.83, 0.89, 0.90 * a)
                        },
                    );
                    self.hits.push(HitBox {
                        rect: row_r,
                        target: HitTarget::External(IslandAction::SelectAudioOutput(dev_id)),
                    });
                }
            }
        }
    }

    fn draw_scrollbar_thumb(
        &self,
        vp_r: D2D_RECT_F,
        scroll_y: f32,
        max_scroll: f32,
        vp_h: f32,
        alpha: f32,
    ) {
        let track_y = vp_r.top + 10.0;
        let track_h = (vp_h - 20.0).max(20.0);
        let track_x = vp_r.right - 6.0;
        let content_h = vp_h + max_scroll;
        let thumb_h = (track_h * (vp_h / content_h)).clamp(20.0, track_h);
        let frac = if max_scroll > 0.0 {
            (scroll_y / max_scroll).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let thumb_y = track_y + (track_h - thumb_h) * frac;
        self.surface.fill_rounded_rect(
            rect_f(track_x, thumb_y, 2.8, thumb_h),
            1.4,
            (0.90, 0.92, 0.96, 0.36 * alpha),
        );
    }

    /// Tab 1: Dedicated Notifications History Tab.
    #[allow(clippy::too_many_arguments)]
    fn draw_expanded_notifications(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        _h: f32,
        alpha: f32,
        update_status: &UpdateStatus,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let inner_w = w - pad * 2.0;

        // Header: "Notifications" + tabular count pill on left, icon-only Clear All on right
        self.surface.draw_text(
            "Notifications",
            &self.fmt_title_lg,
            rect_f(x0 + pad, content_y + 2.0, 114.0, 24.0),
            (0.96, 0.97, 0.99, a),
        );
        let total = self.notif_history.len();
        if total > 0 {
            let count_r = rect_f(x0 + pad + 108.0, content_y + 4.0, 32.0, 20.0);
            self.draw_glass_plate(count_r, 10.0, a, 0.24);
            self.surface.draw_text(
                &format!("{total}"),
                &self.fmt_tiny_center,
                count_r,
                (0.90, 0.92, 0.96, 0.94 * a),
            );

            // Icon-only Clear All button (DESIGN.md rule #2 — NEVER text!)
            let clear_r = rect_f(x0 + w - pad - 26.0, content_y + 1.0, 26.0, 26.0);
            let clear_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, clear_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                clear_r,
                13.0,
                GlassButtonStyle::DarkGlass,
                if clear_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.draw_trash_icon(
                (clear_r.left + clear_r.right) * 0.5,
                (clear_r.top + clear_r.bottom) * 0.5,
                (0.90, 0.92, 0.96, if clear_hov { 1.0 } else { 0.88 } * a),
            );
            self.hits.push(HitBox {
                rect: clear_r,
                target: HitTarget::ClearNotifHistory,
            });
        }

        let update_banner_copy: Option<(String, &str, bool)> = match update_status {
            UpdateStatus::Available(info) => Some((
                format!("ChalzDock {} ready", info.tag),
                "Click to install update",
                true,
            )),
            UpdateStatus::Downloading(tag) => Some((
                format!("Downloading {tag}…"),
                "Installing automatically…",
                false,
            )),
            UpdateStatus::Installing(tag) => Some((
                format!("Restarting to {tag}…"),
                "Installing automatically…",
                false,
            )),
            _ => None,
        };

        let (banner_rect_opt, vp_r) =
            notifications_tab_layout(x0, content_y, w, update_banner_copy.is_some());

        if let (Some(banner_r), Some((banner_title, banner_sub, clickable))) =
            (banner_rect_opt, update_banner_copy)
        {
            let banner_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, banner_r));
            self.draw_glass_plate(
                banner_r,
                14.0,
                a,
                if clickable && banner_hov { 0.34 } else { 0.24 },
            );
            self.surface.stroke_rounded_rect(
                banner_r,
                14.0,
                1.0,
                (
                    0.894,
                    0.894,
                    0.906,
                    if clickable && banner_hov { 0.32 } else { 0.18 } * a,
                ),
            );

            let lcx = banner_r.left + 27.0;
            let lcy = (banner_r.top + banner_r.bottom) * 0.5;
            self.surface
                .fill_ellipse(lcx, lcy, 15.0, 15.0, (0.894, 0.894, 0.906, 0.12 * a));
            self.surface.stroke_ellipse(
                lcx,
                lcy,
                14.5,
                14.5,
                1.0,
                (0.894, 0.894, 0.906, 0.24 * a),
            );
            self.draw_download_arrow_icon(lcx, lcy, 1.0, (0.894, 0.894, 0.906, 0.96 * a));

            let b_text_x = banner_r.left + 52.0;
            let b_text_right = if clickable {
                banner_r.right - 48.0
            } else {
                banner_r.right - 14.0
            };
            let b_text_w = (b_text_right - b_text_x).max(40.0);
            self.surface.draw_text(
                &banner_title,
                &self.fmt_title,
                rect_f(b_text_x, banner_r.top + 10.0, b_text_w, 17.0),
                (0.96, 0.97, 0.99, 0.98 * a),
            );
            self.surface.draw_text(
                banner_sub,
                &self.fmt_sub,
                rect_f(b_text_x, banner_r.top + 28.0, b_text_w, 16.0),
                (0.70, 0.74, 0.80, 0.90 * a),
            );

            if clickable {
                let btn_sz = 28.0;
                let btn_r = rect_f(
                    banner_r.right - 12.0 - btn_sz,
                    banner_r.top + ((banner_r.bottom - banner_r.top) - btn_sz) * 0.5,
                    btn_sz,
                    btn_sz,
                );
                self.surface.draw_glass_button_capsule(
                    cfg,
                    btn_r,
                    btn_sz * 0.5,
                    GlassButtonStyle::LightGlass,
                    if banner_hov { 0.75 } else { 0.0 },
                    0.0,
                    a,
                );
                self.draw_download_arrow_icon(
                    (btn_r.left + btn_r.right) * 0.5,
                    (btn_r.top + btn_r.bottom) * 0.5,
                    0.95,
                    (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, 0.96 * a),
                );
                self.hits.push(HitBox {
                    rect: banner_r,
                    target: HitTarget::External(IslandAction::TriggerAppUpdate),
                });
            }
        }

        if self.notif_history.is_empty() {
            self.notif_max_scroll = 0.0;
            self.draw_glass_plate(vp_r, 16.0, a, 0.20);
            let cx = (vp_r.left + vp_r.right) * 0.5;
            let cy = (vp_r.top + vp_r.bottom) * 0.5 - 14.0;
            self.surface
                .fill_ellipse(cx, cy, 20.0, 20.0, (1.0, 1.0, 1.0, 0.06 * a));
            self.draw_bell_icon_colored(cx, cy, 1.0, (0.76, 0.80, 0.86, 0.82 * a));
            // Tiny check badge on bottom-right of empty-state bell
            self.surface
                .fill_ellipse(cx + 8.5, cy + 6.5, 5.2, 5.2, (0.16, 0.22, 0.28, 0.94 * a));
            self.surface
                .draw_line(cx + 6.3, cy + 6.5, cx + 7.9, cy + 8.1, 1.3, (0.58, 0.90, 0.72, a));
            self.surface
                .draw_line(cx + 7.9, cy + 8.1, cx + 10.9, cy + 4.9, 1.3, (0.58, 0.90, 0.72, a));
            self.surface.draw_text(
                "All caught up",
                &self.fmt_center,
                rect_f(vp_r.left + 16.0, cy + 26.0, inner_w - 32.0, 20.0),
                (0.76, 0.80, 0.86, 0.88 * a),
            );
            return;
        }

        let vp_h = vp_r.bottom - vp_r.top;
        let pitch = NOTIF_ROW_H + NOTIF_ROW_GAP;
        let total_h = (total as f32 * pitch - NOTIF_ROW_GAP).max(0.0);
        let max_scroll = (total_h - vp_h).max(0.0);
        self.notif_max_scroll = max_scroll;
        self.notif_scroll_spring.target = self.notif_scroll_spring.target.clamp(0.0, max_scroll);
        let scroll_y = self.notif_scroll_spring.value.clamp(0.0, max_scroll);
        let card_w = if max_scroll > 1.0 {
            inner_w - 8.0
        } else {
            inner_w
        };
        let now_unix = current_unix_secs();

        let vp_clip = self.surface.push_rounded_clip(vp_r, 14.0);
        let notif_hit_start = self.hits.len();

        for (i, entry) in self.notif_history.iter().enumerate() {
            let cy_top = vp_r.top + i as f32 * pitch - scroll_y;
            if cy_top + NOTIF_ROW_H < vp_r.top - 4.0 || cy_top > vp_r.bottom + 4.0 {
                continue;
            }
            let card_r = rect_f(vp_r.left, cy_top, card_w, NOTIF_ROW_H);
            let card_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, card_r));
            self.draw_glass_plate(
                card_r,
                14.0,
                a,
                if card_hov { 0.30 } else { 0.20 },
            );

            // Subtle unread dot on top-left
            if entry.unread {
                self.surface.fill_ellipse(
                    card_r.left + 7.0,
                    card_r.top + 11.0,
                    2.4,
                    2.4,
                    (0.36, 0.68, 1.0, a),
                );
            }

            // 28x28 rounded avatar or monochrome app-initial badge
            let av_r = rect_f(card_r.left + 12.0, card_r.top + 17.0, 28.0, 28.0);
            if let Some(ref bmp) = entry.avatar {
                self.surface.draw_bitmap_rounded(bmp, av_r, 9.0, a);
                self.surface
                    .stroke_rounded_rect(av_r, 9.0, 0.8, (1.0, 1.0, 1.0, 0.14 * a));
            } else {
                self.surface
                    .fill_rounded_rect(av_r, 9.0, (1.0, 1.0, 1.0, 0.09 * a));
                let initial = app_initial_badge(&entry.app_name, &entry.title);
                if let Some(ch) = initial {
                    self.surface.draw_text(
                        &ch.to_string(),
                        &self.fmt_center,
                        av_r,
                        (0.90, 0.92, 0.96, 0.94 * a),
                    );
                } else {
                    self.draw_bell_icon_colored(
                        av_r.left + 14.0,
                        av_r.top + 14.0,
                        0.72,
                        (0.88, 0.90, 0.95, 0.90 * a),
                    );
                }
            }

            // Per-item hover × dismiss button
            let dismiss_r = rect_f(card_r.right - 26.0, card_r.top + 7.0, 20.0, 20.0);
            let dismiss_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, dismiss_r));

            let text_x = av_r.right + 10.0;
            let rel_time = format_relative_time(entry.received_unix, now_unix);
            let time_right = if card_hov {
                dismiss_r.left - 4.0
            } else {
                card_r.right - 10.0
            };
            let time_w = 54.0;
            let app_w = (time_right - time_w - 6.0 - text_x).max(40.0);
            let header_label = if !entry.app_name.is_empty() {
                entry.app_name.as_str()
            } else {
                "Notification"
            };
            self.surface.draw_text(
                header_label,
                &self.fmt_tiny,
                rect_f(text_x, card_r.top + 7.0, app_w, 14.0),
                (0.76, 0.80, 0.86, 0.90 * a),
            );
            self.surface.draw_text(
                &rel_time,
                &self.fmt_tiny_right,
                rect_f(time_right - time_w, card_r.top + 7.0, time_w, 14.0),
                (0.60, 0.64, 0.72, 0.84 * a),
            );

            let body_w = (card_r.right - 12.0 - text_x).max(60.0);
            self.surface.draw_text(
                &entry.title,
                &self.fmt_title,
                rect_f(text_x, card_r.top + 22.0, body_w, 17.0),
                (0.96, 0.97, 0.99, 0.98 * a),
            );
            if !entry.body.is_empty() {
                self.surface.draw_text(
                    &entry.body,
                    &self.fmt_sub,
                    rect_f(text_x, card_r.top + 40.0, body_w, 16.0),
                    (0.70, 0.74, 0.80, 0.88 * a),
                );
            }

            if card_hov || dismiss_hov {
                let dcx = (dismiss_r.left + dismiss_r.right) * 0.5;
                let dcy = (dismiss_r.top + dismiss_r.bottom) * 0.5;
                self.surface.fill_ellipse(
                    dcx,
                    dcy,
                    9.5,
                    9.5,
                    (1.0, 1.0, 1.0, if dismiss_hov { 0.22 } else { 0.10 } * a),
                );
                self.draw_close_x_icon(
                    dcx,
                    dcy,
                    3.0,
                    (0.94, 0.96, 0.99, if dismiss_hov { 1.0 } else { 0.80 } * a),
                );
            }
            if is_clickable_update_history_card(entry, update_status) {
                self.hits.push(HitBox {
                    rect: card_r,
                    target: HitTarget::External(IslandAction::TriggerAppUpdate),
                });
            }
            self.hits.push(HitBox {
                rect: dismiss_r,
                target: HitTarget::DismissNotifHistory(entry.seq_id),
            });
        }

        if max_scroll > 1.0 {
            self.draw_scrollbar_thumb(vp_r, scroll_y, max_scroll, vp_h, a);
        }

        if vp_clip {
            self.surface.pop_rounded_clip();
        }

        // Clamp notification dismiss hitboxes strictly to viewport
        let mut idx = notif_hit_start;
        while idx < self.hits.len() {
            if let Some(clamped) = clip_hit_rect(self.hits[idx].rect, vp_r) {
                self.hits[idx].rect = clamped;
                idx += 1;
            } else {
                self.hits.remove(idx);
            }
        }
    }

    /// Tab 2: Instant Web Search Tab.
    fn draw_expanded_search(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let inner_w = w - pad * 2.0;

        // Sleek recessed glass search input pill (42px tall, 14px radius)
        let input_r = rect_f(x0 + pad, content_y + 12.0, inner_w, 42.0);
        self.surface.fill_rounded_rect(
            input_r,
            14.0,
            (12.0 / 255.0, 14.0 / 255.0, 20.0 / 255.0, 0.36 * a),
        );
        self.surface.stroke_rounded_rect(
            input_r,
            14.0,
            1.0,
            (
                1.0,
                1.0,
                1.0,
                if self.web_search_focused { 0.22 } else { 0.11 } * a,
            ),
        );
        let lip_l = input_r.left + 11.0;
        let lip_r = input_r.right - 11.0;
        if lip_r > lip_l {
            self.surface.draw_line(
                lip_l,
                input_r.top + 0.9,
                lip_r,
                input_r.top + 0.9,
                0.85,
                (1.0, 1.0, 1.0, 0.16 * a),
            );
        }

        // Left magnifying glass glyph
        self.draw_search_icon(
            input_r.left + 19.0,
            input_r.top + 21.0,
            0.98,
            if self.web_search_focused {
                (0.92, 0.95, 1.0, 0.94 * a)
            } else {
                (0.68, 0.72, 0.78, 0.84 * a)
            },
        );

        // Right luminous LightGlass icon-only submit button (30x30)
        let submit_r = rect_f(input_r.right - 36.0, input_r.top + 6.0, 30.0, 30.0);
        let submit_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, submit_r));
        let has_query = !self.web_search_query.trim().is_empty();

        // Optional icon-only × clear button when non-empty
        let clear_r = rect_f(submit_r.left - 28.0, input_r.top + 10.0, 22.0, 22.0);
        let text_right = if !self.web_search_query.is_empty() {
            clear_r.left - 6.0
        } else {
            submit_r.left - 8.0
        };
        let text_left = input_r.left + 36.0;
        let text_w = (text_right - text_left).max(40.0);
        let text_r = rect_f(text_left, input_r.top + 11.0, text_w, 20.0);
        let caret_top = input_r.top + 12.0;
        let caret_bot = input_r.bottom - 12.0;

        if self.web_search_query.is_empty() {
            self.surface.draw_text(
                "Search the web or enter URL...",
                &self.fmt_title,
                text_r,
                (0.66, 0.70, 0.78, 0.74 * a),
            );
            if self.web_search_focused && self.web_search_caret_on {
                self.surface.draw_line(
                    text_r.left + 0.5,
                    caret_top,
                    text_r.left + 0.5,
                    caret_bot,
                    1.5,
                    (0.94, 0.96, 1.0, 0.95 * a),
                );
            }
        } else {
            self.surface.draw_text(
                &self.web_search_query,
                &self.fmt_title,
                text_r,
                (0.98, 0.99, 1.0, a),
            );
            if self.web_search_focused && self.web_search_caret_on {
                let measured_w = measure_text_width_with_trailing(
                    gfx,
                    &self.web_search_query,
                    &self.fmt_title,
                );
                let caret_x = (text_r.left + measured_w + 1.5).min(text_r.right - 1.5);
                self.surface.draw_line(
                    caret_x,
                    caret_top,
                    caret_x,
                    caret_bot,
                    1.5,
                    (0.94, 0.96, 1.0, 0.96 * a),
                );
            }
        }

        // Push input pill hitbox first so clear/submit buttons on top win in reverse hit-test
        self.hits.push(HitBox {
            rect: input_r,
            target: HitTarget::External(IslandAction::WebSearchFocusChanged(true)),
        });

        if !self.web_search_query.is_empty() {
            let clear_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, clear_r));
            let ccx = (clear_r.left + clear_r.right) * 0.5;
            let ccy = (clear_r.top + clear_r.bottom) * 0.5;
            self.surface.fill_ellipse(
                ccx,
                ccy,
                10.5,
                10.5,
                (1.0, 1.0, 1.0, if clear_hov { 0.18 } else { 0.08 } * a),
            );
            self.draw_close_x_icon(
                ccx,
                ccy,
                3.4,
                (0.92, 0.94, 0.98, if clear_hov { 1.0 } else { 0.82 } * a),
            );
            self.hits.push(HitBox {
                rect: clear_r,
                target: HitTarget::ClearWebSearchQuery,
            });
        }

        self.surface.draw_glass_button_capsule(
            cfg,
            submit_r,
            15.0,
            if has_query {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if submit_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.draw_arrow_right_icon(
            (submit_r.left + submit_r.right) * 0.5,
            (submit_r.top + submit_r.bottom) * 0.5,
            if has_query {
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
            } else {
                (0.76, 0.80, 0.88, 0.72 * a)
            },
        );
        self.hits.push(HitBox {
            rect: submit_r,
            target: HitTarget::SubmitWebSearch,
        });

        // Recent search chips OR clean helper hint
        if !self.recent_web_searches.is_empty() {
            let label_y = input_r.bottom + 14.0;
            self.surface.draw_text(
                "RECENT",
                &self.fmt_tiny,
                rect_f(x0 + pad + 2.0, label_y, 80.0, 14.0),
                (0.62, 0.66, 0.74, 0.82 * a),
            );

            let chips_y = label_y + 18.0;
            let chip_h = 28.0;
            let gap = 7.0;
            let mut cx = x0 + pad;
            let mut cy = chips_y;
            let max_right = x0 + w - pad;

            let recents: Vec<String> = self
                .recent_web_searches
                .iter()
                .take(MAX_RECENT_WEB_SEARCHES)
                .cloned()
                .collect();
            for term in recents {
                let Some(chip_w) = search_recent_chip_width(&term, inner_w, gap) else {
                    break;
                };
                if cx + chip_w > max_right + 0.5 && cx > x0 + pad {
                    cx = x0 + pad;
                    cy += chip_h + gap;
                    if cy + chip_h > content_y + (SEARCH_EXPANDED_H - CONTENT_TOP_OFFSET) - 6.0 {
                        break;
                    }
                }
                let chip_r = rect_f(cx, cy, chip_w.min((max_right - cx).max(0.0)), chip_h);
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, chip_r));
                self.surface.draw_glass_button_capsule(
                    cfg,
                    chip_r,
                    14.0,
                    GlassButtonStyle::DarkGlass,
                    if hov { 1.0 } else { 0.0 },
                    0.0,
                    a,
                );
                self.draw_search_icon(
                    chip_r.left + 13.0,
                    chip_r.top + chip_h * 0.5,
                    0.68,
                    (0.72, 0.76, 0.84, 0.84 * a),
                );
                self.surface.draw_text(
                    &term,
                    &self.fmt_sub,
                    rect_f(
                        chip_r.left + 24.0,
                        chip_r.top + 6.0,
                        (chip_r.right - chip_r.left - 34.0).max(20.0),
                        16.0,
                    ),
                    (0.92, 0.94, 0.98, if hov { 1.0 } else { 0.88 } * a),
                );
                self.hits.push(HitBox {
                    rect: chip_r,
                    target: HitTarget::RunRecentWebSearch(term),
                });
                cx += (chip_r.right - chip_r.left) + gap;
            }
        } else {
            let hint_r = rect_f(x0 + pad, input_r.bottom + 24.0, inner_w, 42.0);
            self.draw_glass_plate(hint_r, 14.0, a, 0.16);
            self.surface.draw_text(
                "Press Enter to search in your default browser",
                &self.fmt_center,
                hint_r,
                (0.70, 0.74, 0.82, 0.80 * a),
            );
        }
    }

    /// Tab 3: Shelf (decluttered smoked glass plates + icon-only Clear All).
    fn draw_expanded_shelf(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        shelf: &ShelfStore,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let total_items = shelf.items().len();
        let items = island_shelf_visible_items(shelf.items());
        let (clamped_scroll, vis_start, vis_end) =
            shelf_visible_range(items.len(), self.shelf_scroll, SHELF_VISIBLE_ROWS);
        self.shelf_scroll = clamped_scroll;

        self.surface.draw_text(
            "Shelf",
            &self.fmt_title_lg,
            rect_f(x0 + pad, content_y + 2.0, 56.0, 24.0),
            (0.96, 0.97, 0.99, a),
        );
        let count_r = rect_f(x0 + pad + 48.0, content_y + 4.0, 44.0, 20.0);
        self.draw_glass_plate(count_r, 10.0, a, 0.24);
        self.surface.draw_text(
            &format!("{}/{}", total_items, MAX_SHELF_ITEMS),
            &self.fmt_tiny_center,
            count_r,
            (0.90, 0.92, 0.96, 0.94 * a),
        );

        if items.len() > SHELF_VISIBLE_ROWS {
            self.surface.draw_text(
                &format!("{}–{}", vis_start + 1, vis_end),
                &self.fmt_tiny,
                rect_f(count_r.right + 8.0, content_y + 4.0, 44.0, 20.0),
                (0.62, 0.65, 0.70, 0.84 * a),
            );
        }

        if total_items > 0 {
            let clear_r = rect_f(x0 + w - pad - 26.0, content_y + 1.0, 26.0, 26.0);
            let clear_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, clear_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                clear_r,
                13.0,
                GlassButtonStyle::DarkGlass,
                if clear_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.draw_trash_icon(
                (clear_r.left + clear_r.right) * 0.5,
                (clear_r.top + clear_r.bottom) * 0.5,
                (0.90, 0.92, 0.96, if clear_hov { 1.0 } else { 0.88 } * a),
            );
            self.hits.push(HitBox {
                rect: clear_r,
                target: HitTarget::External(IslandAction::ShelfClearAll),
            });

            let has_shelf_files = items.iter().any(|item| {
                matches!(
                    item.kind,
                    ShelfKind::File { is_dir: false, .. }
                )
            });
            if has_shelf_files {
                let qr_r = shelf_header_qr_rect(x0, content_y, w);
                let qr_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, qr_r));
                self.surface.draw_glass_button_capsule(
                    cfg,
                    qr_r,
                    13.0,
                    GlassButtonStyle::DarkGlass,
                    if qr_hov { 1.0 } else { 0.0 },
                    0.0,
                    a,
                );
                self.draw_qr_icon(
                    (qr_r.left + qr_r.right) * 0.5,
                    (qr_r.top + qr_r.bottom) * 0.5,
                    0.88,
                    (0.90, 0.92, 0.96, if qr_hov { 1.0 } else { 0.88 } * a),
                );
                self.hits.push(HitBox {
                    rect: qr_r,
                    target: HitTarget::ShelfShareQr,
                });
            }
        }

        if items.is_empty() {
            let drop_r = rect_f(x0 + pad, content_y + 34.0, w - pad * 2.0, 224.0);
            self.draw_glass_plate(drop_r, 16.0, a, 0.20);
            let dcx = drop_r.left + (drop_r.right - drop_r.left) * 0.5;
            let dcy = drop_r.top + (drop_r.bottom - drop_r.top) * 0.5 - 12.0;
            self.surface
                .fill_ellipse(dcx, dcy, 19.0, 19.0, (1.0, 1.0, 1.0, 0.07 * a));
            self.surface
                .stroke_ellipse(dcx, dcy, 19.0, 19.0, 0.9, (1.0, 1.0, 1.0, 0.14 * a));
            let ic = (0.90, 0.92, 0.96, 0.92 * a);
            self.surface
                .draw_line(dcx, dcy - 6.5, dcx, dcy + 1.8, 1.5, ic);
            self.surface
                .draw_line(dcx - 3.4, dcy - 1.2, dcx, dcy + 2.2, 1.5, ic);
            self.surface
                .draw_line(dcx + 3.4, dcy - 1.2, dcx, dcy + 2.2, 1.5, ic);
            self.surface
                .draw_line(dcx - 6.2, dcy + 3.2, dcx - 6.2, dcy + 6.0, 1.35, ic);
            self.surface
                .draw_line(dcx - 6.2, dcy + 6.0, dcx + 6.2, dcy + 6.0, 1.35, ic);
            self.surface
                .draw_line(dcx + 6.2, dcy + 6.0, dcx + 6.2, dcy + 3.2, 1.35, ic);
            self.surface.draw_text(
                "Drop files or copy text / images",
                &self.fmt_center,
                rect_f(
                    drop_r.left + 16.0,
                    dcy + 26.0,
                    drop_r.right - drop_r.left - 32.0,
                    22.0,
                ),
                (0.74, 0.76, 0.80, 0.90 * a),
            );
            return;
        }

        for (row_idx, item) in items[vis_start..vis_end].iter().enumerate() {
            let (row_r, activate_r, remove_r) = shelf_row_rects(x0, content_y, w, row_idx);
            let row_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, row_r));
            let remove_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, remove_r));

            self.draw_glass_plate(
                row_r,
                12.0,
                a,
                if row_hov { 0.30 } else { 0.20 },
            );

            let thumb_r = rect_f(row_r.left + 8.0, row_r.top + 7.0, 26.0, 26.0);
            match &item.kind {
                ShelfKind::Image { .. } => {
                    if let Some(bmp) = self.shelf_bitmaps.get(&item.id) {
                        self.surface.draw_bitmap_rounded(bmp, thumb_r, 6.0, a);
                    } else {
                        self.surface.fill_rounded_rect(
                            thumb_r,
                            7.0,
                            (0.894, 0.894, 0.906, 0.14 * a),
                        );
                        self.surface.stroke_rounded_rect(
                            rect_f(thumb_r.left + 5.0, thumb_r.top + 6.0, 16.0, 14.0),
                            2.5,
                            1.2,
                            (0.894, 0.894, 0.906, 0.85 * a),
                        );
                    }
                }
                ShelfKind::File { is_dir, .. } => {
                    if let Some(bmp) = self.shelf_bitmaps.get(&item.id) {
                        self.surface.draw_bitmap_rounded(bmp, thumb_r, 6.0, a);
                    } else {
                        self.surface.fill_rounded_rect(
                            thumb_r,
                            7.0,
                            (0.894, 0.894, 0.906, 0.10 * a),
                        );
                        let fc = (0.894, 0.894, 0.906, 0.88 * a);
                        if *is_dir {
                            self.surface.fill_rounded_rect(
                                rect_f(thumb_r.left + 5.5, thumb_r.top + 7.0, 7.0, 3.0),
                                1.2,
                                fc,
                            );
                            self.surface.stroke_rounded_rect(
                                rect_f(thumb_r.left + 5.5, thumb_r.top + 8.5, 15.0, 10.5),
                                2.0,
                                1.2,
                                fc,
                            );
                        } else {
                            self.surface.stroke_rounded_rect(
                                rect_f(thumb_r.left + 7.0, thumb_r.top + 5.5, 12.0, 15.0),
                                2.0,
                                1.2,
                                fc,
                            );
                            self.surface.draw_line(
                                thumb_r.left + 9.5,
                                thumb_r.top + 10.5,
                                thumb_r.left + 16.5,
                                thumb_r.top + 10.5,
                                1.0,
                                fc,
                            );
                            self.surface.draw_line(
                                thumb_r.left + 9.5,
                                thumb_r.top + 14.0,
                                thumb_r.left + 14.5,
                                thumb_r.top + 14.0,
                                1.0,
                                fc,
                            );
                        }
                    }
                }
                ShelfKind::Text { .. } => {
                    self.surface.fill_rounded_rect(
                        thumb_r,
                        7.0,
                        (0.894, 0.894, 0.906, 0.14 * a),
                    );
                    self.surface.draw_text(
                        "Aa",
                        &self.fmt_center,
                        thumb_r,
                        (0.894, 0.894, 0.906, 0.96 * a),
                    );
                }
            }

            let title_text: std::borrow::Cow<'_, str> = match &item.kind {
                ShelfKind::Text { preview, .. } => std::borrow::Cow::Borrowed(preview.as_str()),
                ShelfKind::File { name, .. } => std::borrow::Cow::Borrowed(name.as_str()),
                ShelfKind::Image { width, height, .. } => {
                    std::borrow::Cow::Owned(format!("Image · {width}×{height}"))
                }
            };
            let text_x = thumb_r.right + 10.0;
            let text_right_pad = if item.pinned { 24.0 } else { 8.0 };
            let text_w = (remove_r.left - text_right_pad - text_x).max(40.0);
            self.surface.draw_text(
                &title_text,
                &self.fmt_title,
                rect_f(text_x, row_r.top + 5.0, text_w, 16.0),
                (0.96, 0.97, 0.99, 0.98 * a),
            );
            self.surface.draw_text(
                &item.meta_label,
                &self.fmt_sub,
                rect_f(text_x, row_r.top + 21.0, text_w, 14.0),
                (0.62, 0.65, 0.70, 0.88 * a),
            );
            if item.pinned {
                self.draw_shelf_pin_icon(
                    remove_r.left - 12.0,
                    row_r.top + SHELF_ROW_H * 0.5,
                    (0.894, 0.894, 0.906, 0.88 * a),
                );
            }

            self.hits.push(HitBox {
                rect: activate_r,
                target: HitTarget::External(IslandAction::ShelfActivateItem(item.id)),
            });

            let rcx = remove_r.left + 12.0;
            let rcy = remove_r.top + 12.0;
            self.surface.fill_ellipse(
                rcx,
                rcy,
                10.5,
                10.5,
                (1.0, 1.0, 1.0, if remove_hov { 0.18 } else { 0.07 } * a),
            );
            let xc = (0.90, 0.92, 0.96, if remove_hov { 0.98 } else { 0.76 } * a);
            self.draw_close_x_icon(rcx, rcy, 3.2, xc);
            self.hits.push(HitBox {
                rect: remove_r,
                target: HitTarget::External(IslandAction::ShelfRemoveItem(item.id)),
            });
        }

        if items.len() > SHELF_VISIBLE_ROWS {
            let track_h = SHELF_VISIBLE_ROWS as f32 * SHELF_ROW_H
                + (SHELF_VISIBLE_ROWS - 1) as f32 * SHELF_ROW_GAP;
            let track_x = x0 + w - 10.0;
            let track_y = content_y + 34.0;
            self.surface.fill_rounded_rect(
                rect_f(track_x, track_y, 2.8, track_h),
                1.4,
                (1.0, 1.0, 1.0, 0.08 * a),
            );
            let frac_vis = SHELF_VISIBLE_ROWS as f32 / items.len() as f32;
            let thumb_h = (track_h * frac_vis).max(24.0);
            let max_scroll = (items.len() - SHELF_VISIBLE_ROWS) as f32;
            let scroll_frac = if max_scroll > 0.0 {
                vis_start as f32 / max_scroll
            } else {
                0.0
            };
            let thumb_y = track_y + (track_h - thumb_h) * scroll_frac;
            self.surface.fill_rounded_rect(
                rect_f(track_x, thumb_y, 2.8, thumb_h),
                1.4,
                (0.90, 0.92, 0.96, 0.44 * a),
            );
        }
    }

    fn draw_shelf_pin_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 2.6, cy - 3.8, cx + 2.6, cy - 3.8, 1.3, col);
        self.surface
            .draw_line(cx - 1.5, cy - 3.8, cx - 1.9, cy + 0.4, 1.15, col);
        self.surface
            .draw_line(cx + 1.5, cy - 3.8, cx + 1.9, cy + 0.4, 1.15, col);
        self.surface
            .draw_line(cx - 3.4, cy + 0.4, cx + 3.4, cy + 0.4, 1.25, col);
        self.surface
            .draw_line(cx, cy + 0.4, cx, cy + 4.4, 1.2, col);
    }

    fn draw_map_pin_icon(&self, cx: f32, cy: f32, scale: f32, col: (f32, f32, f32, f32)) {
        let s = scale;
        self.surface
            .fill_ellipse(cx, cy - 1.2 * s, 3.6 * s, 3.6 * s, col);
        self.surface.fill_triangle(
            (cx - 3.0 * s, cy + 0.4 * s),
            (cx + 3.0 * s, cy + 0.4 * s),
            (cx, cy + 5.8 * s),
            col,
        );
        self.surface.fill_ellipse(
            cx,
            cy - 1.2 * s,
            1.4 * s,
            1.4 * s,
            (0.06, 0.065, 0.075, col.3),
        );
    }

    fn draw_search_icon(&self, cx: f32, cy: f32, scale: f32, col: (f32, f32, f32, f32)) {
        let s = scale;
        self.surface
            .stroke_ellipse(cx - 1.2 * s, cy - 1.2 * s, 4.0 * s, 4.0 * s, 1.45, col);
        self.surface.draw_line(
            cx + 1.8 * s,
            cy + 1.8 * s,
            cx + 4.9 * s,
            cy + 4.9 * s,
            1.55,
            col,
        );
    }

    fn draw_crosshair_icon(&self, cx: f32, cy: f32, scale: f32, col: (f32, f32, f32, f32)) {
        let s = scale;
        self.surface
            .stroke_ellipse(cx, cy, 4.1 * s, 4.1 * s, 1.35, col);
        self.surface.fill_ellipse(cx, cy, 1.35 * s, 1.35 * s, col);
        let inner = 4.1 * s;
        let outer = 6.3 * s;
        self.surface
            .draw_line(cx, cy - outer, cx, cy - inner, 1.3, col);
        self.surface
            .draw_line(cx, cy + inner, cx, cy + outer, 1.3, col);
        self.surface
            .draw_line(cx - outer, cy, cx - inner, cy, 1.3, col);
        self.surface
            .draw_line(cx + inner, cy, cx + outer, cy, 1.3, col);
    }

    fn draw_close_x_icon(&self, cx: f32, cy: f32, half: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - half, cy - half, cx + half, cy + half, 1.45, col);
        self.surface
            .draw_line(cx + half, cy - half, cx - half, cy + half, 1.45, col);
    }

    fn draw_refresh_icon(&self, cx: f32, cy: f32, radius: f32, color: (f32, f32, f32, f32)) {
        self.surface
            .draw_arc(cx, cy, radius, -50.0, 275.0, 1.4, color);
        let tip_x = cx + radius * (-50.0f32).to_radians().cos();
        let tip_y = cy + radius * (-50.0f32).to_radians().sin();
        let scale = radius / 4.8;
        self.surface.fill_triangle(
            (tip_x - 2.3 * scale, tip_y + 1.0 * scale),
            (tip_x + 1.9 * scale, tip_y + 1.7 * scale),
            (tip_x + 0.8 * scale, tip_y - 2.3 * scale),
            color,
        );
    }

    fn draw_cloud_shape(&self, cx: f32, cy: f32, scale: f32, rgba: (f32, f32, f32, f32)) {
        let s = scale;
        self.surface
            .fill_ellipse(cx - 4.2 * s, cy + 0.8 * s, 4.4 * s, 3.8 * s, rgba);
        self.surface
            .fill_ellipse(cx + 0.6 * s, cy - 1.8 * s, 5.2 * s, 4.6 * s, rgba);
        self.surface
            .fill_ellipse(cx + 5.2 * s, cy + 1.0 * s, 3.8 * s, 3.4 * s, rgba);
        self.surface.fill_rounded_rect(
            rect_f(cx - 8.4 * s, cy + 0.2 * s, 17.2 * s, 4.6 * s),
            2.3 * s,
            rgba,
        );
    }

    fn draw_weather_icon(&self, cx: f32, cy: f32, scale: f32, kind: WeatherKind, alpha: f32) {
        if let Some(bmp) = self.weather_icons.get(&kind.icon_key()) {
            let size = 21.0 * scale;
            let half = size * 0.5;
            self.surface.draw_bitmap(
                bmp,
                rect_f(cx - half, cy - half, size, size),
                alpha.clamp(0.0, 1.0),
            );
            return;
        }
        let s = scale;
        let sun_gold = (1.0, 0.80, 0.26, alpha);
        let moon_silver = (0.88, 0.93, 1.0, alpha);
        let moon_glow = (0.68, 0.80, 1.0, 0.32 * alpha);
        let cloud_light = (0.94, 0.96, 1.0, 0.96 * alpha);
        let cloud_slate = (0.78, 0.83, 0.92, 0.94 * alpha);
        let cloud_dark = (0.64, 0.70, 0.80, 0.82 * alpha);
        let rain_blue = (0.42, 0.76, 1.0, 0.95 * alpha);

        match kind {
            WeatherKind::ClearDay => {
                self.surface.fill_ellipse(
                    cx,
                    cy,
                    10.8 * s,
                    10.8 * s,
                    (1.0, 0.78, 0.24, 0.14 * alpha),
                );
                self.surface.fill_ellipse(
                    cx,
                    cy,
                    7.6 * s,
                    7.6 * s,
                    (1.0, 0.80, 0.26, 0.22 * alpha),
                );
                self.surface.fill_ellipse(cx, cy, 5.5 * s, 5.5 * s, sun_gold);
                for i in 0..8 {
                    let a = (i as f32 * 45.0).to_radians();
                    let r0 = 7.4 * s;
                    let r1 = 9.8 * s;
                    self.surface.draw_line(
                        cx + r0 * a.cos(),
                        cy + r0 * a.sin(),
                        cx + r1 * a.cos(),
                        cy + r1 * a.sin(),
                        (1.35 * s).max(1.0),
                        (1.0, 0.84, 0.36, 0.92 * alpha),
                    );
                }
            }
            WeatherKind::ClearNight => {
                self.surface
                    .draw_arc(cx, cy, 5.8 * s, 32.0, 224.0, (4.2 * s).max(2.2), moon_glow);
                self.surface
                    .draw_arc(cx, cy, 5.8 * s, 36.0, 216.0, (2.4 * s).max(1.4), moon_silver);
                self.surface.draw_arc(
                    cx - 1.1 * s,
                    cy + 0.5 * s,
                    4.4 * s,
                    58.0,
                    172.0,
                    (1.35 * s).max(0.9),
                    (0.82, 0.89, 1.0, 0.85 * alpha),
                );
                self.surface.fill_ellipse(
                    cx + 6.4 * s,
                    cy - 5.2 * s,
                    1.15 * s,
                    1.15 * s,
                    (0.92, 0.96, 1.0, 0.90 * alpha),
                );
                self.surface.fill_ellipse(
                    cx + 8.2 * s,
                    cy + 0.8 * s,
                    0.85 * s,
                    0.85 * s,
                    (0.84, 0.90, 1.0, 0.72 * alpha),
                );
            }
            WeatherKind::PartlyCloudyDay => {
                let sx = cx + 4.4 * s;
                let sy = cy - 3.6 * s;
                self.surface.fill_ellipse(
                    sx,
                    sy,
                    7.2 * s,
                    7.2 * s,
                    (1.0, 0.78, 0.24, 0.18 * alpha),
                );
                self.surface.fill_ellipse(sx, sy, 4.6 * s, 4.6 * s, sun_gold);
                self.draw_cloud_shape(cx - 1.4 * s, cy + 2.2 * s, s * 0.95, cloud_light);
            }
            WeatherKind::PartlyCloudyNight => {
                let mx = cx + 4.2 * s;
                let my = cy - 4.0 * s;
                self.surface
                    .draw_arc(mx, my, 4.2 * s, 34.0, 220.0, (3.1 * s).max(1.8), moon_glow);
                self.surface.draw_arc(
                    mx,
                    my,
                    4.2 * s,
                    38.0,
                    212.0,
                    (1.9 * s).max(1.2),
                    moon_silver,
                );
                self.draw_cloud_shape(cx - 1.4 * s, cy + 2.2 * s, s * 0.95, cloud_slate);
            }
            WeatherKind::Cloudy => {
                self.draw_cloud_shape(cx + 2.4 * s, cy - 2.2 * s, s * 0.82, cloud_dark);
                self.draw_cloud_shape(cx - 1.2 * s, cy + 1.6 * s, s * 0.96, cloud_light);
            }
            WeatherKind::Fog => {
                self.draw_cloud_shape(cx, cy - 2.4 * s, s * 0.88, cloud_slate);
                let mist = (0.76, 0.82, 0.92, 0.70 * alpha);
                self.surface.fill_rounded_rect(
                    rect_f(cx - 7.5 * s, cy + 4.2 * s, 14.0 * s, 1.6 * s),
                    0.8 * s,
                    mist,
                );
                self.surface.fill_rounded_rect(
                    rect_f(cx - 5.2 * s, cy + 7.2 * s, 12.2 * s, 1.6 * s),
                    0.8 * s,
                    (0.76, 0.82, 0.92, 0.50 * alpha),
                );
            }
            WeatherKind::Drizzle | WeatherKind::Rain | WeatherKind::Showers => {
                self.draw_cloud_shape(cx, cy - 2.6 * s, s * 0.92, cloud_slate);
                let drop_len = if matches!(kind, WeatherKind::Drizzle) {
                    3.2 * s
                } else {
                    4.8 * s
                };
                let stroke = (1.45 * s).max(1.0);
                for dx in [-4.4 * s, 0.2 * s, 4.8 * s] {
                    self.surface.draw_line(
                        cx + dx,
                        cy + 3.8 * s,
                        cx + dx - 1.4 * s,
                        cy + 3.8 * s + drop_len,
                        stroke,
                        rain_blue,
                    );
                }
            }
            WeatherKind::Snow => {
                self.draw_cloud_shape(cx, cy - 2.6 * s, s * 0.92, cloud_light);
                let snow = (0.88, 0.95, 1.0, 0.95 * alpha);
                let r = (1.3 * s).max(1.0);
                for (dx, dy) in [(-4.8, 5.2), (-0.8, 7.2), (3.0, 5.0), (5.8, 7.6)] {
                    self.surface
                        .fill_ellipse(cx + dx * s, cy + dy * s, r, r, snow);
                }
            }
            WeatherKind::Thunderstorm => {
                self.draw_cloud_shape(cx, cy - 3.0 * s, s * 0.92, cloud_dark);
                let bolt = (1.0, 0.82, 0.22, alpha);
                self.surface.fill_triangle(
                    (cx + 0.8 * s, cy + 1.8 * s),
                    (cx - 2.6 * s, cy + 6.4 * s),
                    (cx + 0.6 * s, cy + 6.4 * s),
                    bolt,
                );
                self.surface.fill_triangle(
                    (cx - 0.4 * s, cy + 5.6 * s),
                    (cx + 2.8 * s, cy + 5.6 * s),
                    (cx - 1.2 * s, cy + 10.6 * s),
                    bolt,
                );
                let stroke = (1.3 * s).max(1.0);
                self.surface.draw_line(
                    cx - 5.2 * s,
                    cy + 4.0 * s,
                    cx - 6.4 * s,
                    cy + 7.8 * s,
                    stroke,
                    rain_blue,
                );
                self.surface.draw_line(
                    cx + 5.2 * s,
                    cy + 4.0 * s,
                    cx + 4.0 * s,
                    cy + 7.8 * s,
                    stroke,
                    rain_blue,
                );
            }
        }
    }

    /// Tab 6: Focus Timer (Chronograph dial + Liquid Glass capsules).
    fn draw_expanded_timer(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let amber = (0.98, 0.72, 0.24, a);
        let frac = if self.timer.total_secs > 0 {
            (self.timer.remaining / self.timer.total_secs as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Left column: sculptural Chronograph radial dial
        let cx = x0 + 82.0;
        let cy = content_y + 84.0;

        for i in 0..12 {
            let angle = (i as f32 * 30.0 - 90.0).to_radians();
            let tx = cx + 52.0 * angle.cos();
            let ty = cy + 52.0 * angle.sin();
            let cardinal = i % 3 == 0;
            let dot_r = if cardinal { 1.4 } else { 1.05 };
            let dot_a = if cardinal { 0.36 } else { 0.16 };
            self.surface
                .fill_ellipse(tx, ty, dot_r, dot_r, (1.0, 1.0, 1.0, dot_a * a));
        }

        self.surface
            .stroke_ellipse(cx, cy, 44.0, 44.0, 5.2, (1.0, 1.0, 1.0, 0.09 * a));
        if frac > 0.002 {
            if self.timer.running {
                self.surface.draw_arc(
                    cx,
                    cy,
                    44.0,
                    -90.0,
                    360.0 * frac,
                    9.0,
                    (0.98, 0.72, 0.24, 0.14 * a),
                );
            }
            self.surface
                .draw_arc(cx, cy, 44.0, -90.0, 360.0 * frac, 5.2, amber);
        }

        let play_r = rect_f(cx - 26.0, cy - 26.0, 52.0, 52.0);
        let p_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| (mx - cx).hypot(my - cy) <= 27.0);
        self.surface.draw_glass_button_capsule(
            cfg,
            play_r,
            26.0,
            if self.timer.running {
                GlassButtonStyle::DarkGlass
            } else {
                GlassButtonStyle::TintedGlass {
                    r: 245,
                    g: 178,
                    b: 54,
                }
            },
            if p_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        if self.timer.running {
            self.surface
                .fill_rounded_rect(rect_f(cx - 6.2, cy - 7.8, 4.0, 15.6), 1.5, amber);
            self.surface
                .fill_rounded_rect(rect_f(cx + 2.2, cy - 7.8, 4.0, 15.6), 1.5, amber);
        } else {
            let dark = (0.07, 0.08, 0.10, a);
            self.surface
                .fill_triangle((cx - 4.8, cy - 8.2), (cx - 4.8, cy + 8.2), (cx + 8.6, cy), dark);
        }
        self.hits.push(HitBox {
            rect: play_r,
            target: HitTarget::External(IslandAction::TimerToggle),
        });

        // Right column: Focus status + Reset icon button + Hero countdown + Glass preset pills
        let rx = x0 + 158.0;
        let right_edge = x0 + w - 18.0;
        let rw = right_edge - rx;

        let hy = content_y + 20.0;
        let hmid = hy + 14.0;
        let hdr_col = if self.timer.running {
            amber
        } else {
            (0.72, 0.76, 0.84, 0.90 * a)
        };
        let icx = rx + 6.5;
        self.surface
            .stroke_ellipse(icx, hmid, 5.5, 5.5, 1.35, hdr_col);
        self.surface
            .draw_line(icx, hmid, icx, hmid - 3.0, 1.25, hdr_col);
        self.surface
            .draw_line(icx, hmid, icx + 2.4, hmid + 1.2, 1.25, hdr_col);

        self.surface.draw_text(
            "Focus",
            &self.fmt_title,
            rect_f(rx + 18.0, hy, 46.0, 28.0),
            hdr_col,
        );
        if self.timer.running {
            self.surface
                .fill_ellipse(rx + 64.0, hmid, 2.8, 2.8, amber);
        }

        // Icon-only Reset circular Glass capsule (28x28)
        let reset_r = rect_f(right_edge - 28.0, hy, 28.0, 28.0);
        let r_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, reset_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            reset_r,
            14.0,
            GlassButtonStyle::DarkGlass,
            if r_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let rcx = reset_r.left + 14.0;
        let rcy = reset_r.top + 14.0;
        let r_col = if r_hov {
            (0.98, 0.99, 1.0, a)
        } else {
            (0.82, 0.86, 0.92, 0.90 * a)
        };
        self.surface
            .draw_arc(rcx, rcy, 5.6, -130.0, 275.0, 1.5, r_col);
        let tip_x = rcx + 5.6 * (-130.0f32).to_radians().cos();
        let tip_y = rcy + 5.6 * (-130.0f32).to_radians().sin();
        self.surface.fill_triangle(
            (tip_x - 2.5, tip_y + 1.8),
            (tip_x + 2.5, tip_y + 1.4),
            (tip_x - 0.6, tip_y - 2.6),
            r_col,
        );
        self.hits.push(HitBox {
            rect: reset_r,
            target: HitTarget::External(IslandAction::TimerReset),
        });

        // Hero optical tabular countdown
        self.surface.draw_text(
            &format_mmss(self.timer.remaining as f64),
            &self.fmt_timer_hero,
            rect_f(rx - 2.0, content_y + 52.0, rw + 4.0, 52.0),
            (0.98, 0.99, 1.0, a),
        );

        // Glass preset strip (5m, 15m, 25m, 45m)
        let py = content_y + 112.0;
        let presets: [u32; 4] = [5, 15, 25, 45];
        let p_gap = 6.0;
        let p_w = ((rw - p_gap * 3.0) / 4.0).floor().max(42.0);
        for (i, mins) in presets.into_iter().enumerate() {
            let pr = rect_f(rx + i as f32 * (p_w + p_gap), py, p_w, 26.0);
            let active = self.timer.total_secs == mins * 60;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, pr));
            self.surface.draw_glass_button_capsule(
                cfg,
                pr,
                13.0,
                if active {
                    GlassButtonStyle::TintedGlass {
                        r: 235,
                        g: 168,
                        b: 48,
                    }
                } else {
                    GlassButtonStyle::DarkGlass
                },
                if hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.draw_text(
                &format!("{mins}m"),
                &self.fmt_center,
                pr,
                if active {
                    (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
                } else if hov {
                    (0.96, 0.98, 1.0, a)
                } else {
                    (0.80, 0.84, 0.90, 0.88 * a)
                },
            );
            self.hits.push(HitBox {
                rect: pr,
                target: HitTarget::External(IslandAction::TimerSetPreset(mins)),
            });
        }
    }

    pub fn trigger_ai_signin(
        provider: AiProvider,
        slot: AccountSlot,
        auth_tx: std::sync::mpsc::Sender<AuthToastEvent>,
    ) {
        start_sign_in(provider, slot, auth_tx);
    }

    pub fn open_ai_dashboard(provider: AiProvider) {
        launch_target(provider.dashboard_url());
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn app_initial_badge(app_name: &str, title: &str) -> Option<char> {
    app_name
        .trim()
        .chars()
        .chain(title.trim().chars())
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
}

fn format_relative_time(received_unix: u64, now_unix: u64) -> String {
    if received_unix == 0 || now_unix <= received_unix {
        return "Just now".into();
    }
    let delta = now_unix.saturating_sub(received_unix);
    if delta < 60 {
        "Just now".into()
    } else if delta < 3600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3600)
    } else {
        format!("{}d ago", delta / 86_400)
    }
}

fn is_duplicate_notification(
    history: &VecDeque<NotifHistoryEntry>,
    notif: &SystemNotification,
) -> bool {
    if notif.id > 0 {
        history.iter().any(|e| e.notif_id == notif.id)
    } else {
        history.front().is_some_and(|front| {
            front.notif_id == notif.id
                && front.title == notif.title
                && front.body == notif.body
                && front.received_unix == notif.received_unix
        })
    }
}

fn expanded_width_for_page(page: IslandPage) -> f32 {
    match page {
        IslandPage::Hub => HUB_W,
        IslandPage::Weather
        | IslandPage::Stats
        | IslandPage::Converter
        | IslandPage::ScreenTime
        | IslandPage::Ai
        | IslandPage::Ticker
        | IslandPage::Battery
        | IslandPage::QrTransfer
        | IslandPage::Memo
        | IslandPage::Stock => DETAIL_W,
        IslandPage::Media
        | IslandPage::Notifications
        | IslandPage::Search
        | IslandPage::Shelf
        | IslandPage::Timer => EXPANDED_W,
    }
}

fn expanded_height_for_page(
    page: IslandPage,
    output_picker_open: bool,
    output_count: usize,
) -> f32 {
    let base = match page {
        IslandPage::Hub => HUB_EXPANDED_H,
        IslandPage::Media => MEDIA_EXPANDED_H,
        IslandPage::Notifications => NOTIF_EXPANDED_H,
        IslandPage::Search => SEARCH_EXPANDED_H,
        IslandPage::Shelf => SHELF_EXPANDED_H,
        IslandPage::Weather => WEATHER_EXPANDED_H,
        IslandPage::Ai => AI_EXPANDED_H,
        IslandPage::Timer => TIMER_EXPANDED_H,
        IslandPage::Stats => STATS_EXPANDED_H,
        IslandPage::Converter => CONVERTER_EXPANDED_H,
        IslandPage::ScreenTime => SCREENTIME_EXPANDED_H,
        IslandPage::Ticker => TICKER_EXPANDED_H,
        IslandPage::Battery => BATTERY_EXPANDED_H,
        IslandPage::QrTransfer => QR_EXPANDED_H,
        IslandPage::Memo => 360.0,
        IslandPage::Stock => 430.0,
    };
    let _ = (output_picker_open, output_count);
    base
}

#[allow(dead_code)]
fn expanded_target_height(page: IslandPage) -> f32 {
    expanded_height_for_page(page, false, 0)
}

fn media_output_button_rect(x0: f32, content_y: f32, w: f32) -> D2D_RECT_F {
    let ctrl_mid = content_y + 94.0 + 19.0;
    rect_f(x0 + w - 16.0 - 26.0, ctrl_mid - 13.0, 26.0, 26.0)
}

const AUDIO_OUTPUT_VISIBLE_ROWS: usize = 4;

fn clamp_output_scroll(scroll: usize, output_count: usize) -> usize {
    scroll.min(output_count.saturating_sub(AUDIO_OUTPUT_VISIBLE_ROWS))
}

fn scroll_output_offset(scroll: usize, output_count: usize, delta: isize) -> Option<usize> {
    let max_scroll = output_count.saturating_sub(AUDIO_OUTPUT_VISIBLE_ROWS);
    if max_scroll == 0 {
        return None;
    }
    let next = if delta < 0 {
        scroll.saturating_sub(delta.unsigned_abs())
    } else {
        scroll.saturating_add(delta as usize)
    }
    .min(max_scroll);
    (next != scroll).then_some(next)
}

fn media_audio_drawer_rect(x0: f32, content_y: f32, w: f32, output_count: usize) -> D2D_RECT_F {
    let pad = 16.0;
    let inner_w = w - pad * 2.0;
    let rows = output_count.clamp(1, AUDIO_OUTPUT_VISIBLE_ROWS) as f32;
    let drawer_y = content_y + 142.0;
    let plate_h = 30.0 + rows * 34.0 + 4.0;
    rect_f(x0 + pad, drawer_y, inner_w, plate_h)
}

fn media_audio_row_rect(plate_r: D2D_RECT_F, idx: usize) -> D2D_RECT_F {
    let rows_y = plate_r.top + 28.0;
    let row_w = (plate_r.right - plate_r.left - 12.0).max(0.0);
    rect_f(plate_r.left + 6.0, rows_y + idx as f32 * 34.0, row_w, 34.0)
}

fn toggle_output_picker_state(
    output_picker_open: &mut bool,
    output_scroll: &mut usize,
    hits_dirty: &mut bool,
    render_dirty: &mut bool,
) -> Option<IslandAction> {
    *output_picker_open = !*output_picker_open;
    if !*output_picker_open {
        *output_scroll = 0;
    }
    *hits_dirty = true;
    *render_dirty = true;
    if *output_picker_open {
        Some(IslandAction::RefreshAudioOutputs)
    } else {
        None
    }
}

fn close_output_picker_state(
    output_picker_open: &mut bool,
    output_scroll: &mut usize,
    hits_dirty: &mut bool,
    render_dirty: &mut bool,
) -> bool {
    *output_scroll = 0;
    if *output_picker_open {
        *output_picker_open = false;
        *hits_dirty = true;
        *render_dirty = true;
        true
    } else {
        false
    }
}

fn detail_header_back_rect(x0: f32, y0: f32) -> D2D_RECT_F {
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    rect_f(x0 + 14.0, cy, btn_sz, btn_sz)
}

fn detail_header_settings_rect(x0: f32, y0: f32, w: f32) -> D2D_RECT_F {
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    rect_f(x0 + w - 14.0 - btn_sz, cy, btn_sz, btn_sz)
}

/// Returns the right-side Settings gear rect only when `w` leaves at least
/// `6 DIP` clearance from the left-side Back button and fits strictly inside `[x0..x0+w]`.
pub(super) fn detail_header_settings_rect_opt(x0: f32, y0: f32, w: f32) -> Option<D2D_RECT_F> {
    if !w.is_finite() {
        return None;
    }
    let back_r = detail_header_back_rect(x0, y0);
    let gear_r = detail_header_settings_rect(x0, y0, w);
    (gear_r.left >= back_r.right + 6.0 && gear_r.right <= x0 + w).then_some(gear_r)
}

/// Returns local file paths strictly within the visible Dynamic Island Shelf slice
/// (capped at `ISLAND_SHELF_VISIBLE_MAX = 8`) so QR Share never shares hidden files.
pub fn visible_shelf_file_paths(items: &[ShelfItem]) -> Vec<PathBuf> {
    island_shelf_visible_items(items)
        .iter()
        .filter_map(|item| match &item.kind {
            ShelfKind::File {
                path,
                is_dir: false,
                ..
            } => Some(PathBuf::from(path)),
            _ => None,
        })
        .take(MAX_QR_SEND_FILES)
        .collect()
}

fn hub_header_qr_rect(x0: f32, y0: f32, w: f32) -> D2D_RECT_F {
    let gear_r = detail_header_settings_rect(x0, y0, w);
    let btn_sz = 28.0;
    rect_f(gear_r.left - 6.0 - btn_sz, gear_r.top, btn_sz, btn_sz)
}

fn hub_header_stock_rect(x0: f32, y0: f32, _w: f32) -> D2D_RECT_F {
    rect_f(x0 + 198.0, y0 + DETAIL_HEADER_TOP + 4.0, 56.0, 24.0)
}

fn shelf_header_qr_rect(x0: f32, content_y: f32, w: f32) -> D2D_RECT_F {
    let pad = 16.0;
    let clear_left = x0 + w - pad - 26.0;
    rect_f(clear_left - 6.0 - 26.0, content_y + 1.0, 26.0, 26.0)
}

fn hub_header_alerts_pill_rect(
    x0: f32,
    y0: f32,
    w: f32,
    vis: IslandModuleVisibility,
    timer_running: bool,
    unread: usize,
) -> Option<D2D_RECT_F> {
    if !vis.alerts || unread == 0 {
        return None;
    }
    let header_y = y0 + DETAIL_HEADER_TOP;
    let qr_btn_r = hub_header_qr_rect(x0, y0, w);
    let mut pill_right = qr_btn_r.left - 8.0;
    if vis.timer && timer_running {
        pill_right -= 56.0 + 6.0;
    }
    let pill_w = 54.0;
    Some(rect_f(pill_right - pill_w, header_y + 4.0, pill_w, 24.0))
}

fn hub_empty_state_action() -> IslandAction {
    IslandAction::OpenIslandHubSettings
}

fn hub_columns_for_count(count: usize) -> usize {
    match count {
        0 => 0,
        1..=4 => count,
        5..=6 => 3,
        _ => 4,
    }
}

fn hub_expanded_height_for_count(count: usize) -> f32 {
    let cols = hub_columns_for_count(count).max(1);
    let rows = count.div_ceil(cols).max(1) as f32;
    CONTENT_TOP_OFFSET + 4.0 + rows * 74.0 + (rows - 1.0) * 8.0 + 14.0
}

fn hub_tile_rects_for_count(
    x0: f32,
    content_y: f32,
    w: f32,
    count: usize,
) -> Vec<D2D_RECT_F> {
    if count == 0 {
        return Vec::new();
    }
    let cols = hub_columns_for_count(count).max(1);
    let pad = 14.0;
    let gap = 8.0;
    let inner_x = x0 + pad;
    let inner_w = (w - pad * 2.0).max(260.0);
    let col_w = (inner_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32;
    let row_h = 74.0;
    let top_y = content_y + 4.0;
    (0..count)
        .map(|idx| {
            let col = (idx % cols) as f32;
            let row = (idx / cols) as f32;
            rect_f(
                inner_x + col * (col_w + gap),
                top_y + row * (row_h + gap),
                col_w,
                row_h,
            )
        })
        .collect()
}

#[allow(dead_code)]
fn hub_tile_rects(x0: f32, content_y: f32, w: f32) -> [D2D_RECT_F; 12] {
    let v = hub_tile_rects_for_count(x0, content_y, w, 12);
    std::array::from_fn(|idx| v[idx])
}

fn merge_battery_health_preserving_live(
    prev: BatteryHealth,
    mut incoming: BatteryHealth,
    is_detailed: bool,
) -> BatteryHealth {
    if !is_detailed
        && incoming.has_battery
        && prev.has_battery
        && prev.ac_online == incoming.ac_online
        && prev.charging == incoming.charging
    {
        incoming.rate_mw = prev.rate_mw;
        incoming.voltage_mv = prev.voltage_mv;
        incoming.current_capacity_mwh = prev.current_capacity_mwh;
    }
    incoming
}

pub(super) fn merge_connected_batteries(
    prev: &[ConnectedBatteryDevice],
    incoming: Vec<ConnectedBatteryDevice>,
    is_detailed: bool,
) -> Vec<ConnectedBatteryDevice> {
    if is_detailed {
        incoming
    } else {
        prev.to_vec()
    }
}

fn push_recent_web_search(recent: &mut VecDeque<String>, query: &str) {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return;
    }
    recent.retain(|s| !s.eq_ignore_ascii_case(trimmed));
    recent.push_front(trimmed.to_string());
    recent.truncate(MAX_RECENT_WEB_SEARCHES);
}

fn search_recent_chip_width(term: &str, inner_w: f32, gap: f32) -> Option<f32> {
    let max_w = (inner_w - gap) * 0.5;
    if !max_w.is_finite() || max_w <= 24.0 {
        return None;
    }
    let min_w = 68.0f32.min(max_w);
    Some((term.chars().count() as f32 * 6.4 + 34.0).clamp(min_w, max_w))
}

fn web_search_on_char(query: &mut String, ch: char) -> bool {
    if ch.is_control() || query.chars().count() >= WEB_SEARCH_MAX_QUERY_CHARS {
        return false;
    }
    query.push(ch);
    true
}

fn web_search_on_key_down(
    query: &mut String,
    recent: &mut VecDeque<String>,
    focused: &mut bool,
    expanded: &mut bool,
    vk: u32,
) -> (bool, Option<IslandAction>) {
    match vk {
        VK_BACK => (query.pop().is_some(), None),
        VK_RETURN => {
            let trimmed = query.trim().to_string();
            if trimmed.is_empty() {
                return (false, None);
            }
            push_recent_web_search(recent, &trimmed);
            query.clear();
            *focused = false;
            *expanded = false;
            (true, Some(IslandAction::WebSearch(trimmed)))
        }
        VK_ESCAPE => {
            if !query.is_empty() {
                query.clear();
                (true, None)
            } else {
                *focused = false;
                *expanded = false;
                (true, Some(IslandAction::WebSearchFocusChanged(false)))
            }
        }
        _ => (false, None),
    }
}

fn is_keyboard_input_active_state(
    weather_open: bool,
    expanded: bool,
    page: IslandPage,
    web_focused: bool,
) -> bool {
    weather_open || (expanded && page == IslandPage::Search && web_focused)
}

fn temp_range_bar_fraction(low: f64, high: f64, week_min: f64, week_max: f64) -> (f32, f32) {
    let span = (week_max - week_min) as f32;
    if span <= 0.0 {
        return (0.0, 1.0);
    }
    let lo = ((low.min(high) - week_min) as f32 / span).clamp(0.0, 1.0);
    let hi = ((high.max(low) - week_min) as f32 / span).clamp(lo, 1.0);
    (lo, hi)
}

fn account_chip_base_width(slot: &AccountSlot) -> f32 {
    (slot.label.len() as f32 * 6.8 + 18.0).clamp(44.0, 96.0)
}

fn account_window_width(slots: &[AccountSlot], start: usize, end: usize, active_idx: usize) -> f32 {
    let mut total = 0.0f32;
    if start > 0 {
        total += 24.0;
    }
    for (idx, slot) in slots.iter().enumerate().take(end).skip(start) {
        total += account_chip_base_width(slot) + 5.0;
        if idx == active_idx && !slot.is_default {
            total += 26.0;
        }
    }
    if end < slots.len() {
        total += 24.0;
    }
    total
}

fn visible_account_window(slots: &[AccountSlot], active_id: &str, max_w: f32) -> (usize, usize) {
    if slots.is_empty() {
        return (0, 0);
    }
    let active_idx = slots
        .iter()
        .position(|s| s.id.eq_ignore_ascii_case(active_id))
        .unwrap_or(0);
    let mut start = active_idx;
    let mut end = active_idx + 1;

    loop {
        let mut grew = false;
        if end < slots.len() && account_window_width(slots, start, end + 1, active_idx) <= max_w {
            end += 1;
            grew = true;
        }
        if start > 0 && account_window_width(slots, start - 1, end, active_idx) <= max_w {
            start -= 1;
            grew = true;
        }
        if !grew {
            break;
        }
    }
    (start, end)
}

fn resolve_island_click(
    x: f32,
    y: f32,
    _expanded: bool,
    has_toast: bool,
    hits_dirty: bool,
    pill_rect: D2D_RECT_F,
    hits: &[HitBox],
) -> Option<HitTarget> {
    if hits_dirty {
        return None;
    }
    for h in hits.iter().rev() {
        if point_in_rect(x, y, h.rect) {
            return Some(h.target.clone());
        }
    }
    if point_in_rect(x, y, pill_rect) {
        if has_toast {
            return Some(HitTarget::External(IslandAction::DismissToast));
        }
        return Some(HitTarget::External(IslandAction::ToggleExpand));
    }
    None
}

fn crossfade_alphas(expand_alpha: f32) -> (f32, f32) {
    let compact = ((0.38 - expand_alpha) / 0.38).clamp(0.0, 1.0);
    let expanded = ((expand_alpha - 0.38) / 0.62).clamp(0.0, 1.0);
    (compact, expanded)
}

fn clip_hit_rect(rect: D2D_RECT_F, bounds: D2D_RECT_F) -> Option<D2D_RECT_F> {
    let left = rect.left.max(bounds.left);
    let top = rect.top.max(bounds.top);
    let right = rect.right.min(bounds.right);
    let bottom = rect.bottom.min(bounds.bottom);
    if right > left && bottom > top {
        Some(D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        })
    } else {
        None
    }
}

fn usage_color(used: f32) -> (f32, f32, f32, f32) {
    if used >= 0.90 {
        (0.95, 0.36, 0.36, 1.0)
    } else if used >= 0.75 {
        (0.95, 0.72, 0.26, 1.0)
    } else {
        (0.92, 0.94, 0.98, 0.92)
    }
}

fn format_idle_clock(hour: u16, minute: u16, use_24h: bool) -> String {
    let h = hour % 24;
    let m = minute % 60;
    if use_24h {
        format!("{h:02}:{m:02}")
    } else {
        let suffix = if h >= 12 { "PM" } else { "AM" };
        let h12 = match h % 12 {
            0 => 12,
            v => v,
        };
        format!("{h12}:{m:02} {suffix}")
    }
}

fn notifications_tab_layout(
    x0: f32,
    content_y: f32,
    w: f32,
    show_update_banner: bool,
) -> (Option<D2D_RECT_F>, D2D_RECT_F) {
    let pad = 16.0;
    let inner_w = w - pad * 2.0;
    let base_top = content_y + 34.0;
    let base_bottom = base_top + 250.0;
    if show_update_banner {
        const BANNER_H: f32 = 54.0;
        const BANNER_GAP: f32 = 8.0;
        let banner_r = rect_f(x0 + pad, base_top, inner_w, BANNER_H);
        let vp_top = base_top + BANNER_H + BANNER_GAP;
        let vp_r = rect_f(x0 + pad, vp_top, inner_w, (base_bottom - vp_top).max(0.0));
        (Some(banner_r), vp_r)
    } else {
        (None, rect_f(x0 + pad, base_top, inner_w, 250.0))
    }
}

#[cfg(test)]
fn idle_pill_shows_media(media_has_session: bool, widget_media: WidgetPlacement) -> bool {
    media_has_session && widget_media.on_island()
}

fn idle_pill_shows_weather(weather_has_data: bool, widget_weather: WidgetPlacement) -> bool {
    weather_has_data && widget_weather.on_island()
}

#[allow(clippy::too_many_arguments)]
fn should_animate_media_waveform(
    effectively_visible: bool,
    unhidden: bool,
    media_is_playing: bool,
    unblocked: bool,
    expanded: bool,
    page: IslandPage,
    show_idle_media: bool,
    ticker_active: bool,
    compact_timer_pill: bool,
    compact_idle_pill: bool,
) -> bool {
    if !effectively_visible || !unhidden || !media_is_playing || !unblocked {
        return false;
    }
    if expanded {
        page == IslandPage::Media
    } else {
        show_idle_media
            && !ticker_active
            && !compact_timer_pill
            && !compact_idle_pill
            && matches!(page, IslandPage::Hub | IslandPage::Media)
    }
}

fn collapsed_cycle_pages_with_modules(vis: IslandModuleVisibility) -> Vec<IslandPage> {
    let mut pages = vec![IslandPage::Hub];
    if vis.media {
        pages.push(IslandPage::Media);
    }
    if vis.weather {
        pages.push(IslandPage::Weather);
    }
    if vis.ai {
        pages.push(IslandPage::Ai);
    }
    if vis.stats {
        pages.push(IslandPage::Stats);
    }
    if vis.screentime {
        pages.push(IslandPage::ScreenTime);
    }
    if vis.battery {
        pages.push(IslandPage::Battery);
    }
    if vis.timer {
        pages.push(IslandPage::Timer);
    }
    pages
}

#[allow(dead_code)]
fn collapsed_cycle_pages(
    show_idle_media: bool,
    show_idle_weather: bool,
    show_idle_ai: bool,
    show_idle_timer: bool,
) -> Vec<IslandPage> {
    collapsed_cycle_pages_with_modules(IslandModuleVisibility {
        media: show_idle_media,
        weather: show_idle_weather,
        ai: show_idle_ai,
        timer: show_idle_timer,
        ..IslandModuleVisibility::default()
    })
}

fn step_collapsed_page_with_modules(
    current: IslandPage,
    step_dir: isize,
    vis: IslandModuleVisibility,
) -> IslandPage {
    let pages = collapsed_cycle_pages_with_modules(vis);
    let len = pages.len() as isize;
    if len == 0 {
        return IslandPage::Hub;
    }
    if let Some(pos) = pages.iter().position(|&p| p == current) {
        let next = (pos as isize + step_dir).rem_euclid(len) as usize;
        pages[next]
    } else if step_dir >= 0 {
        pages[0]
    } else {
        pages[pages.len() - 1]
    }
}

#[allow(dead_code)]
fn step_collapsed_page(
    current: IslandPage,
    step_dir: isize,
    show_idle_media: bool,
    show_idle_weather: bool,
    show_idle_ai: bool,
    show_idle_timer: bool,
) -> IslandPage {
    step_collapsed_page_with_modules(
        current,
        step_dir,
        IslandModuleVisibility {
            media: show_idle_media,
            weather: show_idle_weather,
            ai: show_idle_ai,
            timer: show_idle_timer,
            ..IslandModuleVisibility::default()
        },
    )
}

fn compact_mode_shows_idle_pill(
    has_toast: bool,
    timer_running: bool,
    show_idle_timer: bool,
    page: IslandPage,
    media_has_session: bool,
    show_idle_media: bool,
    show_idle_weather: bool,
) -> bool {
    !has_toast
        && !(timer_running && show_idle_timer)
        && ((matches!(page, IslandPage::Hub | IslandPage::Media)
            && !(media_has_session && show_idle_media))
            || (page == IslandPage::Weather && !show_idle_weather)
            || (page == IslandPage::Timer && !show_idle_timer))
}

fn compact_mode_shows_timer_pill(
    has_toast: bool,
    timer_running: bool,
    show_idle_timer: bool,
    page: IslandPage,
    media_has_session: bool,
    show_idle_media: bool,
    show_idle_weather: bool,
) -> bool {
    !has_toast
        && show_idle_timer
        && timer_running
        && (page == IslandPage::Timer
            || (matches!(page, IslandPage::Hub | IslandPage::Media)
                && !(media_has_session && show_idle_media))
            || (page == IslandPage::Weather && !show_idle_weather))
}

fn idle_pill_target_size(
    has_weather: bool,
    has_unread: bool,
    dnd_active: bool,
    awake_active: bool,
    hovered: bool,
    use_24h: bool,
) -> (f32, f32, f32) {
    idle_pill_target_size_with_update(
        has_weather,
        has_unread,
        dnd_active,
        awake_active,
        false,
        hovered,
        use_24h,
    )
}

fn idle_pill_target_size_with_update(
    has_weather: bool,
    has_unread: bool,
    dnd_active: bool,
    awake_active: bool,
    update_available: bool,
    hovered: bool,
    use_24h: bool,
) -> (f32, f32, f32) {
    idle_pill_target_size_full(
        has_weather,
        has_unread,
        dnd_active,
        awake_active,
        update_available,
        false,
        hovered,
        use_24h,
    )
}

#[allow(clippy::too_many_arguments)]
fn idle_pill_target_size_full(
    has_weather: bool,
    has_unread: bool,
    dnd_active: bool,
    awake_active: bool,
    update_available: bool,
    mic_active: bool,
    hovered: bool,
    use_24h: bool,
) -> (f32, f32, f32) {
    let mut w = match (has_weather, use_24h) {
        (true, false) => 168.0,
        (true, true) => 156.0,
        (false, false) => 96.0,
        (false, true) => 82.0,
    };
    if dnd_active {
        w += 16.0;
    } else if has_unread {
        w += 10.0;
    }
    if update_available {
        w += if has_unread && !dnd_active { 9.0 } else { 10.0 };
    }
    if awake_active {
        w += 16.0;
    }
    if mic_active {
        w += 20.0;
    }
    let h = if hovered {
        w += 10.0;
        IDLE_PILL_H + 2.0
    } else {
        IDLE_PILL_H
    };
    (w, h, IDLE_PILL_TOP_Y)
}

#[cfg(test)]
fn idle_pill_reveal_and_padding(
    w: f32,
    has_weather: bool,
    has_unread: bool,
    dnd_active: bool,
    awake_active: bool,
    use_24h: bool,
) -> (f32, f32) {
    idle_pill_reveal_and_padding_with_update(
        w,
        has_weather,
        has_unread,
        dnd_active,
        awake_active,
        false,
        use_24h,
    )
}

#[cfg(test)]
fn idle_pill_reveal_and_padding_with_update(
    w: f32,
    has_weather: bool,
    has_unread: bool,
    dnd_active: bool,
    awake_active: bool,
    update_available: bool,
    use_24h: bool,
) -> (f32, f32) {
    idle_pill_reveal_and_padding_full(
        w,
        has_weather,
        has_unread,
        dnd_active,
        awake_active,
        update_available,
        false,
        use_24h,
    )
}

#[allow(clippy::too_many_arguments)]
fn idle_pill_reveal_and_padding_full(
    w: f32,
    has_weather: bool,
    has_unread: bool,
    dnd_active: bool,
    awake_active: bool,
    update_available: bool,
    mic_active: bool,
    use_24h: bool,
) -> (f32, f32) {
    let (clock_only_w, _, _) = idle_pill_target_size_full(
        false,
        has_unread,
        dnd_active,
        awake_active,
        update_available,
        mic_active,
        false,
        use_24h,
    );
    let (full_w, _, _) = idle_pill_target_size_full(
        true,
        has_unread,
        dnd_active,
        awake_active,
        update_available,
        mic_active,
        false,
        use_24h,
    );
    let weather_reveal = if has_weather {
        ((w - clock_only_w) / (full_w - clock_only_w).max(1.0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let base_w = if has_weather { full_w } else { clock_only_w };
    let hover_pad = (w - base_w).clamp(0.0, 10.0) * 0.5;
    (weather_reveal, hover_pad)
}

fn idle_pill_divider_height(h: f32) -> f32 {
    (h - 14.0).clamp(0.0, IDLE_PILL_H - 14.0)
}

fn toast_target_size(toast: &IslandToast) -> (f32, f32) {
    if toast.is_notification() {
        (TOAST_NOTIF_W, TOAST_NOTIF_H)
    } else {
        (TOAST_W, TOAST_H)
    }
}

fn notif_line1_widths(total_w: f32, app_name: Option<&str>) -> (f32, f32) {
    let total_w = total_w.max(0.0);
    let Some(app) = app_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return (total_w, 0.0);
    };
    const TAG_GAP: f32 = 8.0;
    let max_app_w = (total_w * 0.38).min((total_w - TAG_GAP).max(0.0));
    if max_app_w <= 12.0 {
        return (total_w, 0.0);
    }
    let app_w = (app.chars().count() as f32 * 6.4 + 6.0)
        .clamp(28.0, 108.0)
        .min(max_app_w);
    let title_w = (total_w - app_w - TAG_GAP).max(0.0);
    (title_w, app_w)
}

fn sync_notification_hover_pause(
    toast: &mut IslandToast,
    hovered: bool,
    now: Instant,
    hover_anchor: &mut Option<Instant>,
) {
    if !toast.is_notification() {
        *hover_anchor = None;
        return;
    }
    if hovered {
        if let Some(prev) = *hover_anchor {
            toast.expires_at += now.saturating_duration_since(prev);
        }
        *hover_anchor = Some(now);
    } else if let Some(prev) = hover_anchor.take() {
        toast.expires_at += now.saturating_duration_since(prev);
    }
}

fn apply_drag_enter(
    expanded: &mut bool,
    page_index: &mut usize,
    auto_expanded_for_drag: &mut bool,
) -> bool {
    if !*expanded {
        *auto_expanded_for_drag = true;
    }
    let changed = !*expanded || *page_index != IslandPage::SHELF_INDEX;
    *expanded = true;
    *page_index = IslandPage::SHELF_INDEX;
    changed
}

fn apply_drag_leave(expanded: &mut bool, auto_expanded_for_drag: &mut bool) -> bool {
    if !*auto_expanded_for_drag {
        return false;
    }
    *auto_expanded_for_drag = false;
    let changed = *expanded;
    *expanded = false;
    changed
}

fn island_shelf_visible_items(
    items: &[crate::sys::shelf::ShelfItem],
) -> &[crate::sys::shelf::ShelfItem] {
    &items[..items.len().min(ISLAND_SHELF_VISIBLE_MAX)]
}

fn shelf_visible_range(total: usize, scroll: usize, visible_rows: usize) -> (usize, usize, usize) {
    let max_scroll = total.saturating_sub(visible_rows);
    let clamped = scroll.min(max_scroll);
    let end = (clamped + visible_rows).min(total);
    (clamped, clamped, end)
}

fn shelf_row_rects(
    x0: f32,
    content_y: f32,
    w: f32,
    row_idx: usize,
) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
    let pad = 16.0;
    let row_x = x0 + pad;
    let row_w = (w - pad * 2.0).max(80.0);
    let row_y = content_y + 34.0 + (row_idx as f32) * (SHELF_ROW_H + SHELF_ROW_GAP);
    let row_r = rect_f(row_x, row_y, row_w, SHELF_ROW_H);
    let remove_r = rect_f(row_r.right - 32.0, row_r.top + 8.0, 24.0, 24.0);
    let activate_r = rect_f(
        row_r.left,
        row_r.top,
        (remove_r.left - 4.0 - row_r.left).max(0.0),
        SHELF_ROW_H,
    );
    (row_r, activate_r, remove_r)
}

fn format_mmss(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn measure_text_width_with_trailing(
    gfx: &GfxContext,
    text: &str,
    fmt: &IDWriteTextFormat,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = gfx.dwrite.CreateTextLayout(&wide, fmt, 10_000.0, 30.0) else {
            return (text.chars().count() as f32) * 6.8;
        };
        let mut metrics = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_ok() {
            metrics.widthIncludingTrailingWhitespace.max(metrics.width)
        } else {
            (text.chars().count() as f32) * 6.8
        }
    }
}

fn weather_search_can_select(loading: bool, results: &[WeatherLocation]) -> bool {
    !loading && !results.is_empty()
}

#[allow(clippy::too_many_arguments)]
fn weather_search_sync(
    open: &mut bool,
    local_query: &str,
    results: &mut Vec<WeatherLocation>,
    loading: &mut bool,
    error: &mut Option<String>,
    selected: &mut usize,
    version: &mut u64,
    state: &WeatherSearchState,
) -> bool {
    if !*open {
        return false;
    }
    if state.version == *version {
        return false;
    }
    if state.query != local_query.trim() {
        return false;
    }
    *version = state.version;
    *results = if state.loading {
        Vec::new()
    } else {
        state.results.iter().take(5).cloned().collect()
    };
    *loading = state.loading;
    *error = state.error.clone();
    if results.is_empty() {
        *selected = 0;
    } else {
        *selected = (*selected).min(results.len() - 1);
    }
    true
}

fn weather_search_close(
    open: &mut bool,
    query: &mut String,
    results: &mut Vec<WeatherLocation>,
    loading: &mut bool,
    error: &mut Option<String>,
    selected: &mut usize,
    version: &mut u64,
) -> bool {
    let was_dirty = *open
        || !query.is_empty()
        || !results.is_empty()
        || *loading
        || error.is_some();
    if !was_dirty {
        return false;
    }
    *open = false;
    query.clear();
    results.clear();
    *loading = false;
    *error = None;
    *selected = 0;
    *version = u64::MAX;
    true
}

fn weather_search_on_char(
    open: bool,
    query: &mut String,
    results: &mut Vec<WeatherLocation>,
    loading: &mut bool,
    error: &mut Option<String>,
    selected: &mut usize,
    ch: char,
) -> Option<IslandAction> {
    if !open || ch.is_control() {
        return None;
    }
    if query.chars().count() >= WEATHER_SEARCH_MAX_QUERY_CHARS {
        return None;
    }
    query.push(ch);
    results.clear();
    *selected = 0;
    *error = None;
    *loading = query.trim().chars().count() >= 2;
    Some(IslandAction::SearchWeatherLocations(query.clone()))
}

#[allow(clippy::too_many_arguments)]
fn weather_search_on_key_down(
    open: &mut bool,
    query: &mut String,
    results: &mut Vec<WeatherLocation>,
    loading: &mut bool,
    error: &mut Option<String>,
    selected: &mut usize,
    version: &mut u64,
    vk: u32,
) -> Option<IslandAction> {
    if !*open {
        return None;
    }
    match vk {
        VK_ESCAPE => {
            weather_search_close(open, query, results, loading, error, selected, version);
            Some(IslandAction::WeatherSearchFocusChanged(false))
        }
        VK_BACK => {
            if query.pop().is_some() {
                results.clear();
                *selected = 0;
                *error = None;
                *loading = query.trim().chars().count() >= 2;
                Some(IslandAction::SearchWeatherLocations(query.clone()))
            } else {
                None
            }
        }
        VK_UP => {
            if !results.is_empty() {
                *selected = selected.saturating_sub(1);
            }
            None
        }
        VK_DOWN => {
            if !results.is_empty() {
                *selected = (*selected + 1).min(results.len() - 1);
            }
            None
        }
        VK_RETURN => {
            if !weather_search_can_select(*loading, results) {
                return None;
            }
            let loc = results.get(*selected).cloned()?;
            weather_search_close(open, query, results, loading, error, selected, version);
            Some(IslandAction::SelectWeatherLocation(loc))
        }
        _ => None,
    }
}

fn is_clickable_update_history_card(
    entry: &NotifHistoryEntry,
    update_status: &UpdateStatus,
) -> bool {
    entry.is_update_notif
        && matches!(
            update_status,
            UpdateStatus::Available(info) if entry.title.contains(&info.tag)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_notif(id: i64, app: &str, title: &str, body: &str, unix: u64) -> SystemNotification {
        SystemNotification {
            id,
            event_id: 0,
            app_name: app.into(),
            title: title.into(),
            body: body.into(),
            avatar_bgra: None,
            received_unix: unix,
        }
    }

    fn record_history_test(
        history: &mut VecDeque<NotifHistoryEntry>,
        next_seq: &mut u64,
        notif: &SystemNotification,
        viewing_notifications: bool,
    ) {
        if is_duplicate_notification(history, notif) {
            return;
        }
        let seq_id = *next_seq;
        *next_seq += 1;
        history.push_front(NotifHistoryEntry {
            seq_id,
            notif_id: notif.id,
            app_name: notif.app_name.clone(),
            title: notif.title.clone(),
            body: notif.body.clone(),
            received_unix: notif.received_unix,
            unread: !viewing_notifications,
            is_update_notif: is_update_notification(notif),
            avatar: None,
        });
        history.truncate(MAX_NOTIF_HISTORY);
    }

    #[test]
    fn page_order_and_indices_match_14_page_hub_and_detail_spec() {
        assert_eq!(IslandPage::ALL.len(), 16);
        assert_eq!(page_index_of(IslandPage::Hub), 0);
        assert_eq!(IslandPage::HUB_INDEX, 0);
        assert_eq!(page_index_of(IslandPage::Media), 1);
        assert_eq!(page_index_of(IslandPage::Notifications), 2);
        assert_eq!(page_index_of(IslandPage::Search), 3);
        assert_eq!(page_index_of(IslandPage::Shelf), 4);
        assert_eq!(IslandPage::SHELF_INDEX, 4);
        assert_eq!(page_index_of(IslandPage::Weather), 5);
        assert_eq!(page_index_of(IslandPage::Ai), 6);
        assert_eq!(page_index_of(IslandPage::Timer), 7);
        assert_eq!(page_index_of(IslandPage::Stats), 8);
        assert_eq!(page_index_of(IslandPage::Converter), 9);
        assert_eq!(page_index_of(IslandPage::ScreenTime), 10);
        assert_eq!(page_index_of(IslandPage::Ticker), 11);
        assert_eq!(page_index_of(IslandPage::Battery), 12);
        assert_eq!(page_index_of(IslandPage::QrTransfer), 13);
    }

    #[test]
    fn qr_transfer_entry_points_hit_test_in_hub_and_shelf_headers() {
        // Home Hub header QR button sits left of Settings gear and routes to QrTransfer
        let hub_x0 = (ISLAND_HOST_W as f32 - HUB_W) * 0.5;
        let y0 = TOP_MARGIN;
        let hub_pill = rect_f(hub_x0, y0, HUB_W, HUB_EXPANDED_H);
        let gear_r = detail_header_settings_rect(hub_x0, y0, HUB_W);
        let qr_r = hub_header_qr_rect(hub_x0, y0, HUB_W);
        assert!(qr_r.right < gear_r.left);
        assert!(qr_r.left >= hub_x0 + 180.0);
        let hub_hits = vec![
            HitBox {
                rect: qr_r,
                target: HitTarget::External(IslandAction::SelectPage(page_index_of(
                    IslandPage::QrTransfer,
                ))),
            },
            HitBox {
                rect: gear_r,
                target: HitTarget::External(IslandAction::OpenAppSettings),
            },
        ];
        assert!(matches!(
            resolve_island_click(
                (qr_r.left + qr_r.right) * 0.5,
                (qr_r.top + qr_r.bottom) * 0.5,
                true,
                false,
                false,
                hub_pill,
                &hub_hits
            ),
            Some(HitTarget::External(IslandAction::SelectPage(idx)))
                if idx == page_index_of(IslandPage::QrTransfer)
        ));

        // Shelf header QR button sits left of Clear All and emits HitTarget::ShelfShareQr
        let shelf_x0 = (ISLAND_HOST_W as f32 - EXPANDED_W) * 0.5;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let shelf_pill = rect_f(shelf_x0, y0, EXPANDED_W, SHELF_EXPANDED_H);
        let clear_r = rect_f(shelf_x0 + EXPANDED_W - 16.0 - 26.0, content_y + 1.0, 26.0, 26.0);
        let shelf_qr_r = shelf_header_qr_rect(shelf_x0, content_y, EXPANDED_W);
        assert!(shelf_qr_r.right < clear_r.left);
        assert!(shelf_qr_r.left > shelf_x0 + 120.0);
        let shelf_hits = vec![
            HitBox {
                rect: shelf_qr_r,
                target: HitTarget::ShelfShareQr,
            },
            HitBox {
                rect: clear_r,
                target: HitTarget::External(IslandAction::ShelfClearAll),
            },
        ];
        assert!(matches!(
            resolve_island_click(
                (shelf_qr_r.left + shelf_qr_r.right) * 0.5,
                (shelf_qr_r.top + shelf_qr_r.bottom) * 0.5,
                true,
                false,
                false,
                shelf_pill,
                &shelf_hits
            ),
            Some(HitTarget::ShelfShareQr)
        ));

        // QrTransfer page expands to 660 x 388 DIP cleanly inside host bounds
        assert_eq!(expanded_width_for_page(IslandPage::QrTransfer), DETAIL_W);
        assert_eq!(expanded_target_height(IslandPage::QrTransfer), QR_EXPANDED_H);
        assert!(TOP_MARGIN + QR_EXPANDED_H <= ISLAND_HOST_H as f32);
    }

    #[test]
    fn detail_header_omits_settings_at_78_dip_so_back_and_settings_never_overlap() {
        for w in [0.0f32, 40.0, 78.0, 86.0, 89.0] {
            let x0 = (ISLAND_HOST_W as f32 - w) * 0.5;
            assert!(
                detail_header_settings_rect_opt(x0, TOP_MARGIN, w).is_none(),
                "width {w} must omit Settings gear to prevent Back/Settings overlap"
            );
        }
        for w in [90.0f32, 148.0, 308.0, DETAIL_W] {
            let x0 = (ISLAND_HOST_W as f32 - w) * 0.5;
            let back_r = detail_header_back_rect(x0, TOP_MARGIN);
            let gear_r = detail_header_settings_rect_opt(x0, TOP_MARGIN, w)
                .expect("settings gear fits with >= 6 DIP clearance");
            assert!(
                gear_r.left >= back_r.right + 6.0,
                "width {w}: clearance {} < 6.0",
                gear_r.left - back_r.right
            );
            assert!(gear_r.right <= x0 + w);
        }
    }

    #[test]
    fn shelf_qr_share_only_includes_files_within_first_8_visible_shelf_slots() {
        let mut items = Vec::new();
        for i in 0..10u64 {
            let path = format!(r"C:\tmp\file_{i}.bin");
            items.push(ShelfItem {
                id: i + 1,
                kind: ShelfKind::File {
                    path: path.clone(),
                    name: format!("file_{i}.bin"),
                    size_bytes: 1024 + i,
                    is_dir: false,
                    icon: None,
                },
                hash: i + 1,
                meta_label: "1 KB".into(),
                pinned: false,
            });
        }
        let shared = visible_shelf_file_paths(&items);
        assert_eq!(shared.len(), ISLAND_SHELF_VISIBLE_MAX);
        for (i, path) in shared.iter().enumerate() {
            assert_eq!(*path, PathBuf::from(format!(r"C:\tmp\file_{i}.bin")));
        }
        assert!(!shared.contains(&PathBuf::from(r"C:\tmp\file_8.bin")));
        assert!(!shared.contains(&PathBuf::from(r"C:\tmp\file_9.bin")));
    }

    #[test]
    fn media_waveform_animates_on_collapsed_hub_pill_and_gates_when_hidden_or_overridden() {
        // Collapsed on default Home Hub with playing media -> animates compact Now Playing bars
        assert!(should_animate_media_waveform(
            true,
            true,
            true,
            true,
            false,
            IslandPage::Hub,
            true,
            false,
            false,
            false
        ));
        // Expanded Media page -> animates
        assert!(should_animate_media_waveform(
            true,
            true,
            true,
            true,
            true,
            IslandPage::Media,
            false,
            false,
            false,
            false
        ));
        // Expanded Hub grid does not draw waveform -> false
        assert!(!should_animate_media_waveform(
            true,
            true,
            true,
            true,
            true,
            IslandPage::Hub,
            true,
            false,
            false,
            false
        ));
        // Active Ticker pill, hidden/suppressed window, or show_idle_media=false -> false
        assert!(!should_animate_media_waveform(
            true,
            true,
            true,
            true,
            false,
            IslandPage::Hub,
            true,
            true,
            false,
            false
        ));
        assert!(!should_animate_media_waveform(
            false,
            true,
            true,
            true,
            false,
            IslandPage::Hub,
            true,
            false,
            false,
            false
        ));
        assert!(!should_animate_media_waveform(
            true,
            true,
            true,
            true,
            false,
            IslandPage::Hub,
            false,
            false,
            false,
            false
        ));
    }

    #[test]
    fn hub_tiles_and_detail_back_navigation_fit_and_hit_test_cleanly() {
        // Every page width & height fits inside ISLAND_HOST_W x ISLAND_HOST_H
        for page in IslandPage::ALL {
            let w = expanded_width_for_page(page);
            let h = expanded_target_height(page);
            assert!(
                w <= ISLAND_HOST_W as f32,
                "page {page:?} width ({w}) must fit inside ISLAND_HOST_W ({ISLAND_HOST_W})"
            );
            assert!(
                TOP_MARGIN + h <= ISLAND_HOST_H as f32,
                "page {page:?} height ({h}) + TOP_MARGIN must fit inside ISLAND_HOST_H ({ISLAND_HOST_H})"
            );
        }

        // Hub 4x3 grid (12 tiles) fits inside HUB_W x HUB_EXPANDED_H without overlap
        let x0 = (ISLAND_HOST_W as f32 - HUB_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let tiles = hub_tile_rects(x0, content_y, HUB_W);
        let pill = rect_f(x0, y0, HUB_W, HUB_EXPANDED_H);
        let targets = [
            IslandPage::Media,
            IslandPage::Weather,
            IslandPage::Stats,
            IslandPage::ScreenTime,
            IslandPage::Ai,
            IslandPage::Converter,
            IslandPage::Shelf,
            IslandPage::Timer,
            IslandPage::Notifications,
            IslandPage::Search,
            IslandPage::Ticker,
            IslandPage::Battery,
        ];
        let mut hits = Vec::new();
        for (i, r) in tiles.iter().enumerate() {
            assert!(r.left >= x0 + 12.0 && r.right <= x0 + HUB_W - 12.0);
            assert!(r.top >= content_y && r.bottom <= pill.bottom - 8.0);
            for (j, other) in tiles.iter().enumerate() {
                if i != j {
                    let overlaps = r.left < other.right
                        && r.right > other.left
                        && r.top < other.bottom
                        && r.bottom > other.top;
                    assert!(!overlaps, "hub tile {i} overlaps tile {j}");
                }
            }
            hits.push(HitBox {
                rect: *r,
                target: HitTarget::External(IslandAction::SelectPage(page_index_of(targets[i]))),
            });
        }
        for (i, r) in tiles.iter().enumerate() {
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            assert!(matches!(
                resolve_island_click(cx, cy, true, false, false, pill, &hits),
                Some(HitTarget::External(IslandAction::SelectPage(idx)))
                    if idx == page_index_of(targets[i])
            ));
        }

        // Detail header < back and gear buttons sit inside header and route cleanly
        let dx0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let back_r = detail_header_back_rect(dx0, y0);
        let gear_r = detail_header_settings_rect(dx0, y0, DETAIL_W);
        assert!(back_r.right < gear_r.left);
        assert!(back_r.top >= y0 + DETAIL_HEADER_TOP && back_r.bottom <= y0 + CONTENT_TOP_OFFSET);
        assert!(gear_r.top >= y0 + DETAIL_HEADER_TOP && gear_r.bottom <= y0 + CONTENT_TOP_OFFSET);

        let detail_pill = rect_f(dx0, y0, DETAIL_W, STATS_EXPANDED_H);
        let hdr_hits = vec![
            HitBox {
                rect: back_r,
                target: HitTarget::External(IslandAction::SelectPage(IslandPage::HUB_INDEX)),
            },
            HitBox {
                rect: gear_r,
                target: HitTarget::External(IslandAction::OpenAppSettings),
            },
        ];
        assert!(matches!(
            resolve_island_click(
                (back_r.left + back_r.right) * 0.5,
                (back_r.top + back_r.bottom) * 0.5,
                true,
                false,
                false,
                detail_pill,
                &hdr_hits,
            ),
            Some(HitTarget::External(IslandAction::SelectPage(0)))
        ));
        assert!(matches!(
            resolve_island_click(
                (gear_r.left + gear_r.right) * 0.5,
                (gear_r.top + gear_r.bottom) * 0.5,
                true,
                false,
                false,
                detail_pill,
                &hdr_hits,
            ),
            Some(HitTarget::External(IslandAction::OpenAppSettings))
        ));
    }

    #[test]
    fn notification_history_deduplicates_caps_at_25_and_clears_unread_when_opened() {
        let mut history = VecDeque::new();
        let mut seq = 1u64;

        // Deduplicates positive IDs
        let n1 = make_notif(101, "Discord", "Alice", "Hello", 1000);
        record_history_test(&mut history, &mut seq, &n1, false);
        record_history_test(&mut history, &mut seq, &n1, false);
        assert_eq!(history.len(), 1);
        assert_eq!(history.iter().filter(|e| e.unread).count(), 1);

        // Push 30 unique notifications -> capped at 25, newest first
        for i in 102..132 {
            let n = make_notif(i, "App", &format!("Title {i}"), "Body", 1000 + i as u64);
            record_history_test(&mut history, &mut seq, &n, false);
        }
        assert_eq!(history.len(), MAX_NOTIF_HISTORY);
        assert_eq!(history.front().unwrap().notif_id, 131);
        assert_eq!(history.iter().filter(|e| e.unread).count(), MAX_NOTIF_HISTORY);

        // Opening Notifications tab marks all read
        for e in &mut history {
            e.unread = false;
        }
        assert_eq!(history.iter().filter(|e| e.unread).count(), 0);

        // Recording while actively viewing Notifications marks unread = false immediately
        let n_live = make_notif(200, "Slack", "Bob", "Now", 2000);
        record_history_test(&mut history, &mut seq, &n_live, true);
        assert_eq!(history.front().unwrap().notif_id, 200);
        assert_eq!(history.iter().filter(|e| e.unread).count(), 0);

        // Relative time formatter
        assert_eq!(format_relative_time(1000, 1025), "Just now");
        assert_eq!(format_relative_time(1000, 1180), "3m ago");
        assert_eq!(format_relative_time(1000, 8200), "2h ago");
        assert_eq!(format_relative_time(1000, 100_000), "1d ago");
    }

    #[test]
    fn web_search_typing_backspace_enter_escape_and_keyboard_input_active() {
        let mut query = String::new();
        let mut recent = VecDeque::new();
        let mut focused = true;
        let mut expanded = true;

        assert!(is_keyboard_input_active_state(
            false,
            expanded,
            IslandPage::Search,
            focused
        ));
        assert!(!is_keyboard_input_active_state(
            false,
            expanded,
            IslandPage::Media,
            focused
        ));
        assert!(is_keyboard_input_active_state(
            true,
            expanded,
            IslandPage::Weather,
            false
        ));

        // Typing & control-char filtering
        assert!(!web_search_on_char(&mut query, '\n'));
        for ch in "rust lang".chars() {
            assert!(web_search_on_char(&mut query, ch));
        }
        assert_eq!(query, "rust lang");

        // Backspace deletes last char
        let (changed, act) =
            web_search_on_key_down(&mut query, &mut recent, &mut focused, &mut expanded, VK_BACK);
        assert!(changed);
        assert!(act.is_none());
        assert_eq!(query, "rust lan");

        // Enter emits WebSearch, records recent, clears query, and collapses
        let (changed, act) = web_search_on_key_down(
            &mut query,
            &mut recent,
            &mut focused,
            &mut expanded,
            VK_RETURN,
        );
        assert!(changed);
        assert!(matches!(act, Some(IslandAction::WebSearch(ref q)) if q == "rust lan"));
        assert!(query.is_empty());
        assert!(!focused);
        assert!(!expanded);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0], "rust lan");

        // Cap at 120 chars & max 4 recents (dedup case-insensitive)
        focused = true;
        expanded = true;
        for _ in 0..140 {
            web_search_on_char(&mut query, 'x');
        }
        assert_eq!(query.chars().count(), WEB_SEARCH_MAX_QUERY_CHARS);

        // Escape clears non-empty query first, second Escape collapses & emits WebSearchFocusChanged(false)
        let (changed1, act1) = web_search_on_key_down(
            &mut query,
            &mut recent,
            &mut focused,
            &mut expanded,
            VK_ESCAPE,
        );
        assert!(changed1);
        assert!(act1.is_none());
        assert!(query.is_empty());
        assert!(expanded);

        let (changed2, act2) = web_search_on_key_down(
            &mut query,
            &mut recent,
            &mut focused,
            &mut expanded,
            VK_ESCAPE,
        );
        assert!(changed2);
        assert!(matches!(
            act2,
            Some(IslandAction::WebSearchFocusChanged(false))
        ));
        assert!(!focused);
        assert!(!expanded);

        for term in ["a", "b", "c", "d", "e", "B"] {
            push_recent_web_search(&mut recent, term);
        }
        assert_eq!(recent.len(), MAX_RECENT_WEB_SEARCHES);
        assert_eq!(recent[0], "B");
    }

    #[test]
    fn all_expanded_pages_fit_host_window() {
        for page in IslandPage::ALL {
            let h = expanded_target_height(page);
            assert!(
                TOP_MARGIN + h <= ISLAND_HOST_H as f32,
                "page {page:?} height ({h}) + TOP_MARGIN must fit inside ISLAND_HOST_H ({ISLAND_HOST_H})"
            );
        }
    }

    #[test]
    fn format_mmss_formats_cleanly() {
        assert_eq!(format_mmss(0.0), "0:00");
        assert_eq!(format_mmss(59.9), "0:59");
        assert_eq!(format_mmss(1500.0), "25:00");
    }

    #[test]
    fn focus_timer_tracks_wall_clock_across_pause_resume_reset_and_long_gaps() {
        let t0 = Instant::now();
        let mut timer = FocusTimerState::new(1);
        assert_eq!(timer.total_secs, 60);
        assert!(!timer.running);

        timer.toggle_at(t0);
        assert!(timer.running);

        let (completed, changed) = timer.advance(t0 + Duration::from_secs(10));
        assert!(!completed);
        assert!(changed);
        assert!((timer.remaining - 50.0).abs() < 0.05);

        timer.toggle_at(t0 + Duration::from_secs(15));
        assert!(!timer.running);
        assert!((timer.remaining - 45.0).abs() < 0.05);

        let (completed, changed) = timer.advance(t0 + Duration::from_secs(45));
        assert!(!completed);
        assert!(!changed);
        assert!((timer.remaining - 45.0).abs() < 0.05);

        timer.toggle_at(t0 + Duration::from_secs(45));
        assert!(timer.running);
        let (completed, changed) = timer.advance(t0 + Duration::from_secs(95));
        assert!(completed);
        assert!(changed);
        assert!(!timer.running);
        assert_eq!(timer.remaining, 0.0);

        let (completed2, _) = timer.advance(t0 + Duration::from_secs(100));
        assert!(!completed2);

        timer.reset();
        assert!(!timer.running);
        assert_eq!(timer.remaining, 60.0);
    }

    #[test]
    fn focus_timer_toggle_after_deadline_emits_completion_instead_of_swallowing() {
        let t0 = Instant::now();
        let mut timer = FocusTimerState::new(1);
        assert!(!timer.toggle_at(t0));
        assert!(timer.running);

        let completed = timer.toggle_at(t0 + Duration::from_secs(62));
        assert!(completed);
        assert!(!timer.running);
        assert_eq!(timer.remaining, 0.0);

        assert!(!timer.toggle_at(t0 + Duration::from_secs(63)));
        assert!(timer.running);
        assert_eq!(timer.remaining, 60.0);
    }

    #[test]
    fn crossfade_alphas_are_mutually_exclusive_and_bounded() {
        let (c0, e0) = crossfade_alphas(0.0);
        assert!((c0 - 1.0).abs() < 1e-6);
        assert_eq!(e0, 0.0);

        let (c1, e1) = crossfade_alphas(1.0);
        assert_eq!(c1, 0.0);
        assert!((e1 - 1.0).abs() < 1e-6);

        for step in 0..=100 {
            let t = step as f32 / 100.0;
            let (c, e) = crossfade_alphas(t);
            assert!((0.0..=1.0).contains(&c));
            assert!((0.0..=1.0).contains(&e));
            assert!(!(c > 0.0 && e > 0.0));
        }
    }

    #[test]
    fn clip_hit_rect_rejects_outside_and_clamps_partial() {
        let pill = rect_f(76.0, 10.0, 308.0, 46.0);
        let below = rect_f(100.0, 180.0, 120.0, 24.0);
        assert!(clip_hit_rect(below, pill).is_none());

        let partial = rect_f(60.0, 40.0, 100.0, 40.0);
        let clamped = clip_hit_rect(partial, pill).expect("partial rect should clamp");
        assert_eq!(clamped.left, 76.0);
        assert_eq!(clamped.top, 40.0);
        assert_eq!(clamped.right, 160.0);
        assert_eq!(clamped.bottom, 56.0);
    }

    #[test]
    fn visible_account_window_always_includes_active_across_12_accounts() {
        let slots: Vec<AccountSlot> = (0..12)
            .map(|i| AccountSlot {
                id: format!("acc_{i}"),
                label: format!("user{i}@example.com"),
                cred_dir: None,
                is_default: i == 0,
            })
            .collect();

        let max_w = 346.0;
        for active_idx in 0..12 {
            let active_id = format!("acc_{active_idx}");
            let (start, end) = visible_account_window(&slots, &active_id, max_w);
            assert!(start <= active_idx && active_idx < end);
            assert!(account_window_width(&slots, start, end, active_idx) <= max_w);
        }
    }

    #[test]
    fn hits_dirty_consumes_queued_clicks_until_cleared() {
        let pill = rect_f(12.0, 10.0, EXPANDED_W, TIMER_EXPANDED_H);
        let hits = vec![HitBox {
            rect: rect_f(100.0, 100.0, 50.0, 50.0),
            target: HitTarget::External(IslandAction::TimerToggle),
        }];

        assert!(resolve_island_click(120.0, 120.0, true, false, true, pill, &hits).is_none());
        assert!(resolve_island_click(30.0, 20.0, true, false, true, pill, &hits).is_none());

        assert!(matches!(
            resolve_island_click(120.0, 120.0, true, false, false, pill, &hits),
            Some(HitTarget::External(IslandAction::TimerToggle))
        ));
        assert!(matches!(
            resolve_island_click(30.0, 20.0, true, false, false, pill, &hits),
            Some(HitTarget::External(IslandAction::ToggleExpand))
        ));
    }

    #[test]
    fn temp_range_bar_fraction_handles_normal_equal_and_clamped_ranges() {
        let (lo, hi) = temp_range_bar_fraction(25.0, 31.0, 20.0, 35.0);
        assert!((lo - 5.0 / 15.0).abs() < 1e-5);
        assert!((hi - 11.0 / 15.0).abs() < 1e-5);
        assert_eq!(temp_range_bar_fraction(28.0, 28.0, 28.0, 28.0), (0.0, 1.0));
        assert_eq!(temp_range_bar_fraction(10.0, 50.0, 20.0, 30.0), (0.0, 1.0));
        let (lo2, hi2) = temp_range_bar_fraction(30.0, 24.0, 20.0, 40.0);
        assert!((lo2 - 0.2).abs() < 1e-5);
        assert!((hi2 - 0.5).abs() < 1e-5);
    }

    #[test]
    fn notification_toast_target_size_and_layout_never_overlap() {
        let now = Instant::now();
        let notif_toast = IslandToast {
            title: "Chinay".into(),
            subtitle: "Hey, are you ready for the review?".into(),
            progress: None,
            muted_speaker: false,
            hud_kind: HudKind::Notification,
            app_name: Some("Discord".into()),
            is_update_notif: false,
            accent: (0.90, 0.91, 0.94),
            expires_at: now + Duration::from_millis(4500),
        };
        assert_eq!(toast_target_size(&notif_toast), (372.0, 58.0));

        let text_w = TOAST_NOTIF_W - 75.0;
        assert_eq!(notif_line1_widths(text_w, None), (text_w, 0.0));
        for app in ["X", "Discord", "Windows Security", "A Very Long Application Name"] {
            let (title_w, app_w) = notif_line1_widths(text_w, Some(app));
            assert!(title_w > 0.0 && app_w > 0.0);
            assert!(title_w + 8.0 + app_w <= text_w + 1e-3);
        }
    }

    #[test]
    fn shelf_drag_expand_collapse_and_layout_fit_below_upper_tabs() {
        let mut expanded = false;
        let mut page_index = 0;
        let mut auto_drag = false;

        assert!(apply_drag_enter(&mut expanded, &mut page_index, &mut auto_drag));
        assert!(expanded);
        assert_eq!(page_index, page_index_of(IslandPage::Shelf));
        assert!(auto_drag);
        assert!(apply_drag_leave(&mut expanded, &mut auto_drag));
        assert!(!expanded);

        let x0 = (ISLAND_HOST_W as f32 - EXPANDED_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let pill = rect_f(x0, y0, EXPANDED_W, SHELF_EXPANDED_H);

        for row_idx in 0..SHELF_VISIBLE_ROWS {
            let (row_r, activate_r, remove_r) = shelf_row_rects(x0, content_y, EXPANDED_W, row_idx);
            assert!(row_r.top >= content_y + 34.0);
            assert!(row_r.bottom <= pill.bottom - 12.0);
            assert!(activate_r.right < remove_r.left);
        }
    }

    #[test]
    fn shelf_visible_list_caps_at_eight_items_when_store_exceeds_cap() {
        let mut store = ShelfStore::new();
        for i in 0..15 {
            assert!(store.push_text(&format!("clipboard entry {i}")));
        }
        assert_eq!(store.items().len(), 15);
        assert!(store.items().len() > ISLAND_SHELF_VISIBLE_MAX);

        let visible = island_shelf_visible_items(store.items());
        assert_eq!(visible.len(), ISLAND_SHELF_VISIBLE_MAX);
        assert_eq!(visible.len(), 8);

        let (clamped_scroll, vis_start, vis_end) =
            shelf_visible_range(visible.len(), usize::MAX, SHELF_VISIBLE_ROWS);
        assert_eq!(clamped_scroll, 3);
        assert_eq!(vis_start, 3);
        assert_eq!(vis_end, 8);
    }

    #[test]
    fn weather_search_typing_backspace_navigation_enter_and_escape() {
        let mut open = true;
        let mut query = String::new();
        let mut results = Vec::new();
        let mut loading = false;
        let mut error = None;
        let mut selected = 0;
        let mut version = u64::MAX;

        assert!(matches!(
            weather_search_on_char(
                open,
                &mut query,
                &mut results,
                &mut loading,
                &mut error,
                &mut selected,
                'T'
            ),
            Some(IslandAction::SearchWeatherLocations(q)) if q == "T"
        ));
        assert!(!loading);
        assert!(matches!(
            weather_search_on_char(
                open,
                &mut query,
                &mut results,
                &mut loading,
                &mut error,
                &mut selected,
                'o'
            ),
            Some(IslandAction::SearchWeatherLocations(q)) if q == "To"
        ));
        assert!(loading);

        let tokyo = WeatherLocation {
            city: "Tokyo".into(),
            region: "Tokyo".into(),
            country: "Japan".into(),
            lat: 35.6762,
            lon: 139.6503,
        };
        assert!(weather_search_sync(
            &mut open,
            &query,
            &mut results,
            &mut loading,
            &mut error,
            &mut selected,
            &mut version,
            &WeatherSearchState {
                query: "To".into(),
                results: vec![tokyo.clone()],
                loading: false,
                error: None,
                version: 1,
            },
        ));
        assert!(matches!(
            weather_search_on_key_down(
                &mut open,
                &mut query,
                &mut results,
                &mut loading,
                &mut error,
                &mut selected,
                &mut version,
                VK_RETURN
            ),
            Some(IslandAction::SelectWeatherLocation(loc)) if loc == tokyo
        ));
        assert!(!open);
    }

    #[test]
    fn post_notification_does_not_resurrect_cleared_or_dismissed_history() {
        let mut notif_history = VecDeque::new();
        let mut next_notif_seq = 1u64;
        let mut notif_scroll_spring = Spring::smooth(24.0);
        let mut notif_max_scroll = 120.0f32;
        let mut toast = None;
        let mut notif_hover_anchor = None;

        let mut notif = make_notif(42, "Discord", "Alice", "Queued banner", 1700);
        {
            let mut feed = NotifFeedState {
                notif_history: &mut notif_history,
                next_notif_seq: &mut next_notif_seq,
                notif_scroll_spring: &mut notif_scroll_spring,
                notif_max_scroll: &mut notif_max_scroll,
                toast: &mut toast,
                notif_hover_anchor: &mut notif_hover_anchor,
            };
            assert_eq!(feed.record_notification(&mut notif, false, None), Some(1));
            assert_eq!(notif.event_id, 1);
            assert_eq!(feed.notif_history.len(), 1);

            feed.clear_notifications();
            assert!(feed.notif_history.is_empty());
            assert_eq!(*feed.notif_max_scroll, 0.0);

            feed.post_notification(&notif, false, Instant::now());
            assert!(
                feed.notif_history.is_empty(),
                "post_notification must not re-insert cleared notifications into notif_history"
            );
            assert!(feed
                .toast
                .as_ref()
                .is_some_and(|t| t.is_notification() && t.title == "Alice"));
        }

        // Also verify single-entry dismissal followed by re-posted banner does not resurrect it
        let mut notif2 = make_notif(43, "Slack", "Bob", "Interrupted banner", 1701);
        let mut feed = NotifFeedState {
            notif_history: &mut notif_history,
            next_notif_seq: &mut next_notif_seq,
            notif_scroll_spring: &mut notif_scroll_spring,
            notif_max_scroll: &mut notif_max_scroll,
            toast: &mut toast,
            notif_hover_anchor: &mut notif_hover_anchor,
        };
        assert_eq!(feed.record_notification(&mut notif2, false, None), Some(2));
        assert_eq!(notif2.event_id, 2);
        let seq_id = feed.notif_history.front().unwrap().seq_id;
        feed.notif_history.retain(|e| e.seq_id != seq_id);
        assert!(feed.notif_history.is_empty());

        feed.post_notification(&notif2, false, Instant::now());
        assert!(feed.notif_history.is_empty());

        // Synthetic alerts: same-second duplicate is rejected (None, event_id stays 0),
        // while a distinct occurrence gets its own monotonic seq_id stamped on event_id.
        let mut synth1 = make_notif(-1002, "ChalzDock", "Sleep unavailable", "Failed", 1800);
        let mut synth_dup = make_notif(-1002, "ChalzDock", "Sleep unavailable", "Failed", 1800);
        let mut synth2 = make_notif(-1002, "ChalzDock", "Sleep unavailable", "Failed", 1801);
        assert_eq!(feed.record_notification(&mut synth1, false, None), Some(3));
        assert_eq!(synth1.event_id, 3);
        assert_eq!(feed.record_notification(&mut synth_dup, false, None), None);
        assert_eq!(synth_dup.event_id, 0);
        assert_eq!(feed.record_notification(&mut synth2, false, None), Some(4));
        assert_eq!(synth2.event_id, 4);
        assert!(feed
            .toast
            .as_ref()
            .is_some_and(|t| t.is_notification() && t.title == "Bob"));
    }

    #[test]
    fn alcove_live_system_huds_build_close_search_and_expire_cleanly() {
        let base = Instant::now();

        // Brightness HUD (72% + clamping above 100%)
        let bright = build_brightness_toast(72, base);
        assert_eq!(bright.hud_kind, HudKind::Brightness);
        assert_eq!(bright.title, "Brightness");
        assert_eq!(bright.subtitle, "72%");
        assert!((bright.progress.unwrap() - 0.72).abs() < 1e-5);
        assert_eq!(bright.accent, (0.99, 0.88, 0.48));
        assert_eq!(bright.expires_at, base + Duration::from_millis(1800));
        assert_eq!(toast_target_size(&bright), (TOAST_W, TOAST_H));

        let bright_clamped = build_brightness_toast(140, base);
        assert_eq!(bright_clamped.subtitle, "100%");
        assert_eq!(bright_clamped.progress, Some(1.0));

        // Lock Key HUDs: CapsLock on/off, NumLock on/off
        let caps_on = build_lock_key_toast(LockKeyKind::CapsLock, true, base);
        assert_eq!(
            caps_on.hud_kind,
            HudKind::LockKey {
                kind: LockKeyKind::CapsLock,
                on: true
            }
        );
        assert_eq!(caps_on.title, "Caps Lock");
        assert_eq!(caps_on.subtitle, "Enabled");
        assert_eq!(caps_on.accent, (0.24, 0.86, 0.56));
        assert_eq!(caps_on.expires_at, base + Duration::from_millis(1500));

        let caps_off = build_lock_key_toast(LockKeyKind::CapsLock, false, base);
        assert_eq!(
            caps_off.hud_kind,
            HudKind::LockKey {
                kind: LockKeyKind::CapsLock,
                on: false
            }
        );
        assert_eq!(caps_off.title, "Caps Lock");
        assert_eq!(caps_off.subtitle, "Disabled");
        assert_eq!(caps_off.accent, (0.68, 0.72, 0.80));

        let num_on = build_lock_key_toast(LockKeyKind::NumLock, true, base);
        assert_eq!(
            num_on.hud_kind,
            HudKind::LockKey {
                kind: LockKeyKind::NumLock,
                on: true
            }
        );
        assert_eq!(num_on.title, "Num Lock");
        assert_eq!(num_on.subtitle, "Enabled");
        assert_eq!(num_on.accent, (0.24, 0.86, 0.56));

        let num_off = build_lock_key_toast(LockKeyKind::NumLock, false, base);
        assert_eq!(
            num_off.hud_kind,
            HudKind::LockKey {
                kind: LockKeyKind::NumLock,
                on: false
            }
        );
        assert_eq!(num_off.title, "Num Lock");
        assert_eq!(num_off.subtitle, "Disabled");
        assert_eq!(num_off.accent, (0.68, 0.72, 0.80));

        // Bluetooth HUD: connected/disconnected & empty/whitespace fallback
        let bt_on = build_bluetooth_toast("AirPods Pro", true, base);
        assert_eq!(bt_on.hud_kind, HudKind::Bluetooth { connected: true });
        assert_eq!(bt_on.title, "AirPods Pro");
        assert_eq!(bt_on.subtitle, "Connected");
        assert_eq!(bt_on.accent, (0.15, 0.52, 1.0));
        assert_eq!(bt_on.expires_at, base + Duration::from_millis(2400));

        let bt_off = build_bluetooth_toast("MX Master 3S", false, base);
        assert_eq!(bt_off.hud_kind, HudKind::Bluetooth { connected: false });
        assert_eq!(bt_off.title, "MX Master 3S");
        assert_eq!(bt_off.subtitle, "Disconnected");
        assert_eq!(bt_off.accent, (0.68, 0.72, 0.80));

        let bt_empty = build_bluetooth_toast("   ", true, base);
        assert_eq!(bt_empty.title, "Bluetooth");
        assert_eq!(bt_empty.subtitle, "Connected");

        // Power HUD backward-compatible variants
        let p_in = build_power_toast(PowerEvent::PluggedIn(85), base);
        assert_eq!(p_in.hud_kind, HudKind::Power { charging: false });
        assert_eq!(p_in.title, "Plugged In");
        assert_eq!(p_in.subtitle, "Power adapter connected");
        assert!(p_in.is_power() && !p_in.is_charging());
        assert_eq!(p_in.accent, (0.24, 0.84, 0.52));

        let p_full = build_power_toast(PowerEvent::PluggedIn(100), base);
        assert_eq!(p_full.hud_kind, HudKind::Power { charging: false });
        assert_eq!(p_full.title, "Fully Charged");
        assert_eq!(p_full.subtitle, "Connected to power");
        assert!(p_full.is_power() && !p_full.is_charging());
        assert_eq!(p_full.accent, (0.24, 0.84, 0.52));

        let p_out = build_power_toast(PowerEvent::Unplugged(60), base);
        assert_eq!(p_out.hud_kind, HudKind::Power { charging: false });
        assert!(p_out.is_power() && !p_out.is_charging());

        let p_low = build_power_toast(PowerEvent::LowBattery(12), base);
        assert_eq!(p_low.hud_kind, HudKind::Power { charging: false });
        assert_eq!(p_low.accent, (0.95, 0.34, 0.34));

        // State clearing (expanded, search states, hover anchor, render_dirty) & expiry settling
        let mut expanded = true;
        let mut weather_open = true;
        let mut weather_query = "Tokyo".to_string();
        let mut weather_results = vec![WeatherLocation {
            city: "Tokyo".into(),
            region: "Tokyo".into(),
            country: "Japan".into(),
            lat: 35.68,
            lon: 139.77,
        }];
        let mut weather_loading = true;
        let mut weather_error = Some("err".to_string());
        let mut weather_selected = 1usize;
        let mut weather_version = 4u64;
        let mut web_focused = true;
        let mut toast_slot = None;
        let mut toast_avatar = None;
        let mut hover_anchor = Some(base);
        let mut render_dirty = false;

        assert!(weather_search_close(
            &mut weather_open,
            &mut weather_query,
            &mut weather_results,
            &mut weather_loading,
            &mut weather_error,
            &mut weather_selected,
            &mut weather_version,
        ));
        apply_hud_toast_state(
            &mut expanded,
            &mut web_focused,
            &mut toast_slot,
            &mut toast_avatar,
            &mut hover_anchor,
            &mut render_dirty,
            bright.clone(),
        );
        assert!(!expanded);
        assert!(!weather_open);
        assert!(weather_query.is_empty());
        assert!(weather_results.is_empty());
        assert!(!web_focused);
        assert!(hover_anchor.is_none());
        assert!(render_dirty);
        assert!(toast_slot.is_some());

        // Hovering a system HUD does NOT delay its expiration; once expires_at passes it expires cleanly
        assert!(!tick_toast_expiry(
            &mut toast_slot,
            true,
            base + Duration::from_millis(1799),
            &mut hover_anchor,
        ));
        assert!(tick_toast_expiry(
            &mut toast_slot,
            true,
            base + Duration::from_millis(1800),
            &mut hover_anchor,
        ));
        toast_slot = None;
        assert!(toast_slot.is_none());

        // Springs settle to idle (is_animating -> false) once toast clears
        let (idle_w, idle_h, _) = idle_pill_target_size(false, false, false, false, false, false);
        let mut w_spring = Spring::island_morph(TOAST_W);
        let mut h_spring = Spring::island_morph(TOAST_H);
        w_spring.target = idle_w;
        h_spring.target = idle_h;
        for _ in 0..240 {
            w_spring.step(1.0 / 60.0);
            h_spring.step(1.0 / 60.0);
        }
        assert!(!w_spring.step(1.0 / 60.0));
        assert!(!h_spring.step(1.0 / 60.0));
    }

    #[test]
    fn idle_clock_formats_12h_and_24h_across_midnight_and_noon() {
        assert_eq!(format_idle_clock(0, 0, false), "12:00 AM");
        assert_eq!(format_idle_clock(0, 5, true), "00:05");
        assert_eq!(format_idle_clock(9, 4, false), "9:04 AM");
        assert_eq!(format_idle_clock(9, 4, true), "09:04");
        assert_eq!(format_idle_clock(12, 0, false), "12:00 PM");
        assert_eq!(format_idle_clock(12, 30, true), "12:30");
        assert_eq!(format_idle_clock(22, 4, false), "10:04 PM");
        assert_eq!(format_idle_clock(22, 4, true), "22:04");
    }

    #[test]
    fn idle_pill_target_size_adapts_to_weather_unread_hover_and_24h() {
        // Clock-only (no weather) stays sleek & compact with positive floating top_y
        let (w, h, y) = idle_pill_target_size(false, false, false, false, false, false);
        assert_eq!((w, h, y), (96.0, 30.0, TOP_MARGIN));
        assert!(y > 0.0);
        assert_eq!(h * 0.5, 15.0);

        let (w24, h24, y24) = idle_pill_target_size(false, false, false, false, false, true);
        assert_eq!((w24, h24, y24), (82.0, 30.0, TOP_MARGIN));

        let (wu, hu, yu) = idle_pill_target_size(false, true, false, false, false, false);
        assert_eq!((wu, hu, yu), (106.0, 30.0, TOP_MARGIN));

        // With weather, expands smoothly and adds hover breathing room
        let (ww, hw, yw) = idle_pill_target_size(true, false, false, false, false, false);
        assert_eq!((ww, hw, yw), (168.0, 30.0, TOP_MARGIN));

        let (ww24, hw24, _) = idle_pill_target_size(true, false, false, false, false, true);
        assert_eq!((ww24, hw24), (156.0, 30.0));

        let (wwh, hwh, ywh) = idle_pill_target_size(true, true, false, false, true, false);
        assert_eq!((wwh, hwh, ywh), (188.0, 32.0, TOP_MARGIN));
        assert!(ywh > 0.0);
        assert_eq!(hwh * 0.5, 16.0);
    }

    #[test]
    fn idle_pill_target_size_reserves_dnd_moon_and_suppresses_unread_dot() {
        // DND active adds +16.0px for the violet crescent moon in both clock-only and weather modes
        let (w_base, h_base, _) = idle_pill_target_size(false, false, false, false, false, false);
        let (w_dnd, h_dnd, _) = idle_pill_target_size(false, false, true, false, false, false);
        assert_eq!(w_dnd, w_base + 16.0);
        assert_eq!(h_dnd, h_base);

        // Even with unread notifications present, DND suppresses the +10px coral dot so width stays calm
        let (w_dnd_unread, _, _) = idle_pill_target_size(false, true, true, false, false, false);
        assert_eq!(w_dnd_unread, w_dnd);

        let (ww_base, _, _) = idle_pill_target_size(true, false, false, false, false, false);
        let (ww_dnd, _, _) = idle_pill_target_size(true, false, true, false, false, false);
        let (ww_dnd_unread, _, _) = idle_pill_target_size(true, true, true, false, false, false);
        assert_eq!(ww_dnd, ww_base + 16.0);
        assert_eq!(ww_dnd_unread, ww_dnd);

        let (rev_mid, pad_mid) =
            idle_pill_reveal_and_padding(148.0, true, true, true, false, false);
        assert!((rev_mid - 0.5).abs() < 1e-4);
        assert_eq!(pad_mid, 0.0);
    }

    #[test]
    fn color_snip_and_dnd_huds_build_collapse_and_expire_cleanly() {
        let base = Instant::now();

        // ColorPick HUD: bright color preserves normalized RGB accent; dark color lifts accent for glow
        let color = build_color_toast(0x26, 0x84, 0xFF, "#2684FF", true, true, base);
        assert_eq!(
            color.hud_kind,
            HudKind::ColorPick {
                r: 0x26,
                g: 0x84,
                b: 0xFF
            }
        );
        assert_eq!(color.title, "#2684FF");
        assert_eq!(color.subtitle, "Copied & saved to Shelf");
        assert!((color.accent.0 - (0x26 as f32 / 255.0)).abs() < 1e-5);
        assert!((color.accent.1 - (0x84 as f32 / 255.0)).abs() < 1e-5);
        assert!((color.accent.2 - 1.0).abs() < 1e-5);
        assert_eq!(color.expires_at, base + Duration::from_millis(2200));

        let color_shelf_full = build_color_toast(0x26, 0x84, 0xFF, "#2684FF", true, false, base);
        assert_eq!(color_shelf_full.title, "#2684FF");
        assert_eq!(
            color_shelf_full.subtitle,
            "Copied · Shelf full (unpin to save)"
        );

        let color_busy = build_color_toast(0x26, 0x84, 0xFF, "#2684FF", false, true, base);
        assert_eq!(color_busy.title, "#2684FF");
        assert_eq!(color_busy.subtitle, "Saved to Shelf (Clipboard busy)");

        let color_failed = build_color_toast(0x26, 0x84, 0xFF, "#2684FF", false, false, base);
        assert_eq!(color_failed.title, "Copy Failed");
        assert_eq!(color_failed.subtitle, "Clipboard busy · Shelf full");

        let dark_color = build_color_toast(0, 0, 0, "#000000", true, true, base);
        assert_eq!(
            dark_color.hud_kind,
            HudKind::ColorPick { r: 0, g: 0, b: 0 }
        );
        assert!(dark_color.accent.0 > 0.4 && dark_color.accent.1 > 0.4 && dark_color.accent.2 > 0.4);

        let navy_color = build_color_toast(10, 22, 42, "#0A162A", true, true, base);
        assert!(navy_color.accent.2 > navy_color.accent.0);
        assert!(navy_color.accent.2 > 0.25);

        // Snip HUD
        let snip = build_snip_toast(1920, 1080, true, true, base);
        assert_eq!(snip.hud_kind, HudKind::Snip);
        assert_eq!(snip.title, "Snip Copied");
        assert_eq!(snip.subtitle, "1920 × 1080 · Saved to Shelf");
        assert_eq!(snip.accent, (0.42, 0.76, 1.0));
        assert_eq!(snip.expires_at, base + Duration::from_millis(2200));

        let snip_shelf_full = build_snip_toast(1920, 1080, true, false, base);
        assert_eq!(snip_shelf_full.title, "Snip Copied");
        assert_eq!(
            snip_shelf_full.subtitle,
            "Copied · Shelf full (unpin to save)"
        );

        let snip_busy = build_snip_toast(1920, 1080, false, true, base);
        assert_eq!(snip_busy.title, "Snip Saved");
        assert_eq!(snip_busy.subtitle, "Saved to Shelf (Clipboard busy)");

        let snip_failed = build_snip_toast(1920, 1080, false, false, base);
        assert_eq!(snip_failed.title, "Snip Not Saved");
        assert_eq!(snip_failed.subtitle, "Clipboard busy · Shelf full");

        // DND HUD (ON & OFF)
        let dnd_on = build_dnd_toast(true, base);
        assert_eq!(dnd_on.hud_kind, HudKind::Dnd { on: true });
        assert_eq!(dnd_on.title, "Do Not Disturb");
        assert_eq!(dnd_on.subtitle, "Silencing alerts");
        assert_eq!(dnd_on.accent, (0.64, 0.48, 1.0));
        assert_eq!(dnd_on.expires_at, base + Duration::from_millis(1800));

        let dnd_off = build_dnd_toast(false, base);
        assert_eq!(dnd_off.hud_kind, HudKind::Dnd { on: false });
        assert_eq!(dnd_off.title, "Do Not Disturb");
        assert_eq!(dnd_off.subtitle, "Notifications restored");
        assert_eq!(dnd_off.accent, (0.72, 0.76, 0.84));
        assert_eq!(dnd_off.expires_at, base + Duration::from_millis(1800));

        // State clearing (expanded, web search, hover anchor, render_dirty) & expiry settling
        let mut expanded = true;
        let mut web_focused = true;
        let mut toast_slot = None;
        let mut toast_avatar = None;
        let mut hover_anchor = Some(base);
        let mut render_dirty = false;
        apply_hud_toast_state(
            &mut expanded,
            &mut web_focused,
            &mut toast_slot,
            &mut toast_avatar,
            &mut hover_anchor,
            &mut render_dirty,
            dnd_on.clone(),
        );
        assert!(!expanded);
        assert!(!web_focused);
        assert!(hover_anchor.is_none());
        assert!(render_dirty);
        assert!(toast_slot.is_some());

        assert!(!tick_toast_expiry(
            &mut toast_slot,
            true,
            base + Duration::from_millis(1799),
            &mut hover_anchor,
        ));
        assert!(tick_toast_expiry(
            &mut toast_slot,
            true,
            base + Duration::from_millis(1800),
            &mut hover_anchor,
        ));
    }

    #[test]
    fn idle_pill_weather_reveal_padding_and_divider_clamp_behave_smoothly() {
        // Below 0.15 reveal threshold mid-morph from clock-only to weather, skip weather draw
        let (rev_start, pad_start) =
            idle_pill_reveal_and_padding(96.0, true, false, false, false, false);
        assert_eq!(rev_start, 0.0);
        assert_eq!(pad_start, 0.0);

        let (rev_early, _) =
            idle_pill_reveal_and_padding(106.0, true, false, false, false, false);
        assert!(rev_early < 0.15);

        // Mid-morph reveals smoothly without extra hover padding
        let (rev_mid, pad_mid) =
            idle_pill_reveal_and_padding(132.0, true, false, false, false, false);
        assert!((rev_mid - 0.5).abs() < 1e-4);
        assert_eq!(pad_mid, 0.0);

        // Hover padding grows continuously with actual pill width rather than snapping
        let (rev_hover_half, pad_hover_half) =
            idle_pill_reveal_and_padding(172.0, true, false, false, false, false);
        assert_eq!(rev_hover_half, 1.0);
        assert_eq!(pad_hover_half, 2.0);

        let (rev_hover_full, pad_hover_full) =
            idle_pill_reveal_and_padding(178.0, true, false, false, false, false);
        assert_eq!(rev_hover_full, 1.0);
        assert_eq!(pad_hover_full, 5.0);

        // Clock-only hover padding also scales continuously
        let (rev_clock_hover, pad_clock_hover) =
            idle_pill_reveal_and_padding(101.0, false, false, false, false, false);
        assert_eq!(rev_clock_hover, 0.0);
        assert_eq!(pad_clock_hover, 2.5);

        // Vertical divider stays strictly clamped at 16.0 even while collapsing from tall states
        assert_eq!(idle_pill_divider_height(30.0), 16.0);
        assert_eq!(idle_pill_divider_height(46.0), 16.0);
        assert_eq!(idle_pill_divider_height(220.0), 16.0);
        assert_eq!(idle_pill_divider_height(10.0), 0.0);
    }

    #[test]
    fn audio_output_picker_toggle_height_bounds_and_row_selection() {
        let mut output_picker_open = false;
        let mut output_scroll = 0usize;
        let mut hits_dirty = false;
        let mut render_dirty = false;

        let x0 = (ISLAND_HOST_W as f32 - EXPANDED_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let out_btn = media_output_button_rect(x0, content_y, EXPANDED_W);
        assert_eq!(out_btn.right - out_btn.left, 26.0);
        assert_eq!(out_btn.bottom - out_btn.top, 26.0);
        assert!(out_btn.left >= x0 + EXPANDED_W * 0.5 + 65.0 + 12.0 + 26.0 + 7.0);

        let pill_closed = rect_f(
            x0,
            y0,
            EXPANDED_W,
            expanded_height_for_page(IslandPage::Media, output_picker_open, 3),
        );
        let closed_hits = vec![HitBox {
            rect: out_btn,
            target: HitTarget::ToggleAudioOutputPicker,
        }];
        let cx = (out_btn.left + out_btn.right) * 0.5;
        let cy = (out_btn.top + out_btn.bottom) * 0.5;
        assert!(matches!(
            resolve_island_click(cx, cy, true, false, false, pill_closed, &closed_hits),
            Some(HitTarget::ToggleAudioOutputPicker)
        ));

        // Clicking output switcher opens drawer and emits RefreshAudioOutputs
        let act = toggle_output_picker_state(
            &mut output_picker_open,
            &mut output_scroll,
            &mut hits_dirty,
            &mut render_dirty,
        );
        assert!(output_picker_open);
        assert!(hits_dirty);
        assert!(render_dirty);
        assert!(matches!(act, Some(IslandAction::RefreshAudioOutputs)));

        // Expanded height stays fixed (with local track list) and fits inside ISLAND_HOST_H - TOP_MARGIN
        for count in 0..=6 {
            let h = expanded_height_for_page(IslandPage::Media, true, count);
            assert_eq!(h, MEDIA_EXPANDED_H);
            assert!(
                TOP_MARGIN + h <= ISLAND_HOST_H as f32,
                "Media drawer height ({h}) + TOP_MARGIN must fit inside ISLAND_HOST_H"
            );
        }

        // Clicking an output row emits SelectAudioOutput(id) and closes drawer
        hits_dirty = false;
        render_dirty = false;
        let open_h = expanded_height_for_page(IslandPage::Media, true, 2);
        let pill_open = rect_f(x0, y0, EXPANDED_W, open_h);
        let plate_r = media_audio_drawer_rect(x0, content_y, EXPANDED_W, 2);
        let row1_r = media_audio_row_rect(plate_r, 1);
        assert!(plate_r.bottom < y0 + open_h);
        let open_hits = vec![
            HitBox {
                rect: out_btn,
                target: HitTarget::ToggleAudioOutputPicker,
            },
            HitBox {
                rect: media_audio_row_rect(plate_r, 0),
                target: HitTarget::External(IslandAction::SelectAudioOutput("dev-0".into())),
            },
            HitBox {
                rect: row1_r,
                target: HitTarget::External(IslandAction::SelectAudioOutput("dev-1".into())),
            },
        ];
        let rcx = (row1_r.left + row1_r.right) * 0.5;
        let rcy = (row1_r.top + row1_r.bottom) * 0.5;
        let hit = resolve_island_click(rcx, rcy, true, false, false, pill_open, &open_hits);
        assert!(matches!(
            hit,
            Some(HitTarget::External(IslandAction::SelectAudioOutput(ref id))) if id == "dev-1"
        ));
        assert!(close_output_picker_state(
            &mut output_picker_open,
            &mut output_scroll,
            &mut hits_dirty,
            &mut render_dirty,
        ));
        assert!(!output_picker_open);
        assert!(hits_dirty);
        assert!(render_dirty);

        // Clicking switcher again while open closes without emitting RefreshAudioOutputs
        assert!(toggle_output_picker_state(
            &mut output_picker_open,
            &mut output_scroll,
            &mut hits_dirty,
            &mut render_dirty,
        )
        .is_some());
        assert!(toggle_output_picker_state(
            &mut output_picker_open,
            &mut output_scroll,
            &mut hits_dirty,
            &mut render_dirty,
        )
        .is_none());
        assert!(!output_picker_open);
    }

    #[test]
    fn audio_output_picker_scrolls_beyond_four_devices_and_selects_fifth_and_sixth() {
        let devices: Vec<AudioDeviceInfo> = (0..6)
            .map(|i| AudioDeviceInfo {
                id: format!("dev-{i}"),
                name: format!("Output {i}"),
                is_default: i == 0,
                is_input: false,
            })
            .collect();

        let mut output_picker_open = true;
        let mut output_scroll = 0usize;
        let mut hits_dirty = false;
        let mut render_dirty = false;

        // Scrolling up at top is a no-op; scrolling down advances one row at a time up to max (6 - 4 = 2).
        assert_eq!(scroll_output_offset(output_scroll, devices.len(), -1), None);
        output_scroll = scroll_output_offset(output_scroll, devices.len(), 1).unwrap();
        assert_eq!(output_scroll, 1);
        output_scroll = scroll_output_offset(output_scroll, devices.len(), 1).unwrap();
        assert_eq!(output_scroll, 2);
        assert_eq!(scroll_output_offset(output_scroll, devices.len(), 1), None);

        // Visible slice at scroll = 2 exposes devices 2, 3, 4 (5th), and 5 (6th).
        let x0 = (ISLAND_HOST_W as f32 - EXPANDED_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let open_h = expanded_height_for_page(IslandPage::Media, true, devices.len());
        let pill_open = rect_f(x0, y0, EXPANDED_W, open_h);
        let plate_r = media_audio_drawer_rect(x0, content_y, EXPANDED_W, devices.len());
        let hits: Vec<HitBox> = devices
            .iter()
            .skip(output_scroll)
            .take(AUDIO_OUTPUT_VISIBLE_ROWS)
            .enumerate()
            .map(|(row_idx, dev)| HitBox {
                rect: media_audio_row_rect(plate_r, row_idx),
                target: HitTarget::External(IslandAction::SelectAudioOutput(dev.id.clone())),
            })
            .collect();

        for (row_idx, expected_id) in [(2, "dev-4"), (3, "dev-5")] {
            let row_r = media_audio_row_rect(plate_r, row_idx);
            let hit = resolve_island_click(
                (row_r.left + row_r.right) * 0.5,
                (row_r.top + row_r.bottom) * 0.5,
                true,
                false,
                false,
                pill_open,
                &hits,
            );
            assert!(matches!(
                hit,
                Some(HitTarget::External(IslandAction::SelectAudioOutput(ref id))) if id == expected_id
            ));
        }

        // Shrinking device count clamps scroll; closing resets scroll to 0.
        assert_eq!(clamp_output_scroll(output_scroll, 5), 1);
        assert_eq!(clamp_output_scroll(output_scroll, 3), 0);
        assert!(close_output_picker_state(
            &mut output_picker_open,
            &mut output_scroll,
            &mut hits_dirty,
            &mut render_dirty,
        ));
        assert_eq!(output_scroll, 0);
    }

    #[test]
    fn ocr_and_awake_huds_build_collapse_picker_and_expire_cleanly() {
        let base = Instant::now();

        // OCR HUD: with text (copied & saved)
        let ocr_ok = build_ocr_toast(14, "Hello world from OCR", true, true, base);
        assert_eq!(ocr_ok.hud_kind, HudKind::Ocr);
        assert_eq!(ocr_ok.title, "Extracted 14 words");
        assert_eq!(ocr_ok.subtitle, "Hello world from OCR");
        assert_eq!(ocr_ok.accent, (0.46, 0.80, 1.0));
        assert_eq!(ocr_ok.expires_at, base + Duration::from_millis(2400));

        // OCR HUD: with text (copied & saved, empty preview fallback)
        let ocr_empty_preview = build_ocr_toast(3, "   ", true, true, base);
        assert_eq!(ocr_empty_preview.title, "Extracted 3 words");
        assert_eq!(ocr_empty_preview.subtitle, "Copied & saved to Shelf");

        // OCR HUD: copied but shelf full
        let ocr_shelf_full = build_ocr_toast(9, "Preview ignored", true, false, base);
        assert_eq!(ocr_shelf_full.title, "Extracted 9 words");
        assert_eq!(
            ocr_shelf_full.subtitle,
            "Copied · Shelf full (unpin to save)"
        );

        // OCR HUD: clipboard busy, saved to shelf
        let ocr_busy = build_ocr_toast(7, "Ignored", false, true, base);
        assert_eq!(ocr_busy.hud_kind, HudKind::Ocr);
        assert_eq!(ocr_busy.title, "Text Saved to Shelf");
        assert_eq!(ocr_busy.subtitle, "Saved to Shelf (Clipboard busy)");
        assert_eq!(ocr_busy.accent, (0.46, 0.80, 1.0));
        assert_eq!(ocr_busy.expires_at, base + Duration::from_millis(2400));

        // OCR HUD: clipboard busy and shelf full
        let ocr_failed = build_ocr_toast(7, "Ignored", false, false, base);
        assert_eq!(ocr_failed.title, "Text Copy Failed");
        assert_eq!(ocr_failed.subtitle, "Clipboard busy · Shelf full");

        // OCR HUD: 0 words
        let ocr_zero = build_ocr_toast(0, "", true, true, base);
        assert_eq!(ocr_zero.hud_kind, HudKind::Ocr);
        assert_eq!(ocr_zero.title, "No Text Detected");
        assert_eq!(ocr_zero.subtitle, "Try a clearer selection");
        assert_eq!(ocr_zero.accent, (0.72, 0.76, 0.84));
        assert_eq!(ocr_zero.expires_at, base + Duration::from_millis(1800));

        // Awake HUD: ON & OFF
        let awake_on = build_awake_toast("Indefinite", true, base);
        assert_eq!(awake_on.hud_kind, HudKind::Awake { active: true });
        assert_eq!(awake_on.title, "Keep Awake");
        assert_eq!(awake_on.subtitle, "Active · Indefinite");
        assert_eq!(awake_on.accent, (0.96, 0.68, 0.18));
        assert_eq!(awake_on.expires_at, base + Duration::from_millis(1800));

        let awake_off = build_awake_toast("Indefinite", false, base);
        assert_eq!(awake_off.hud_kind, HudKind::Awake { active: false });
        assert_eq!(awake_off.title, "Keep Awake");
        assert_eq!(awake_off.subtitle, "Normal sleep restored");
        assert_eq!(awake_off.accent, (0.72, 0.76, 0.84));
        assert_eq!(awake_off.expires_at, base + Duration::from_millis(1800));

        // Posting HUD collapses expanded island, web search, and output picker, then expires cleanly
        let mut expanded = true;
        let mut web_focused = true;
        let mut output_picker_open = true;
        let mut output_scroll = 0usize;
        let mut hits_dirty = false;
        let mut toast_slot = None;
        let mut toast_avatar = None;
        let mut hover_anchor = Some(base);
        let mut render_dirty = false;

        assert!(close_output_picker_state(
            &mut output_picker_open,
            &mut output_scroll,
            &mut hits_dirty,
            &mut render_dirty,
        ));
        apply_hud_toast_state(
            &mut expanded,
            &mut web_focused,
            &mut toast_slot,
            &mut toast_avatar,
            &mut hover_anchor,
            &mut render_dirty,
            ocr_ok.clone(),
        );
        assert!(!expanded);
        assert!(!web_focused);
        assert!(!output_picker_open);
        assert!(hits_dirty);
        assert!(hover_anchor.is_none());
        assert!(render_dirty);
        assert!(toast_slot.is_some());

        assert!(!tick_toast_expiry(
            &mut toast_slot,
            false,
            base + Duration::from_millis(2399),
            &mut hover_anchor,
        ));
        assert!(tick_toast_expiry(
            &mut toast_slot,
            false,
            base + Duration::from_millis(2400),
            &mut hover_anchor,
        ));

        toast_slot = Some(awake_on);
        assert!(!tick_toast_expiry(
            &mut toast_slot,
            false,
            base + Duration::from_millis(1799),
            &mut hover_anchor,
        ));
        assert!(tick_toast_expiry(
            &mut toast_slot,
            false,
            base + Duration::from_millis(1800),
            &mut hover_anchor,
        ));
    }

    #[test]
    fn idle_pill_target_size_reserves_clean_width_for_awake_dnd_and_combined() {
        let (w_base, h_base, _) = idle_pill_target_size(false, false, false, false, false, false);
        let (w_awake, h_awake, _) =
            idle_pill_target_size(false, false, false, true, false, false);
        let (w_dnd, _, _) = idle_pill_target_size(false, false, true, false, false, false);
        let (w_both, h_both, _) = idle_pill_target_size(false, false, true, true, false, false);
        assert_eq!(w_awake, w_base + 16.0);
        assert_eq!(h_awake, h_base);
        assert_eq!(w_dnd, w_base + 16.0);
        assert_eq!(w_both, w_base + 32.0);
        assert_eq!(h_both, h_base);

        // Weather mode also reserves +16 for awake, +16 for DND, +32 for both
        let (ww_base, _, _) = idle_pill_target_size(true, false, false, false, false, false);
        let (ww_awake, _, _) = idle_pill_target_size(true, false, false, true, false, false);
        let (ww_dnd, _, _) = idle_pill_target_size(true, false, true, false, false, false);
        let (ww_both, _, _) = idle_pill_target_size(true, false, true, true, false, false);
        assert_eq!(ww_awake, ww_base + 16.0);
        assert_eq!(ww_dnd, ww_base + 16.0);
        assert_eq!(ww_both, ww_base + 32.0);

        // Unread + Awake (no DND) reserves both (+10 + 16 = +26); DND + Awake suppresses unread (+32)
        let (w_unread_awake, _, _) =
            idle_pill_target_size(false, true, false, true, false, false);
        let (w_dnd_unread_awake, _, _) =
            idle_pill_target_size(false, true, true, true, false, false);
        assert_eq!(w_unread_awake, w_base + 26.0);
        assert_eq!(w_dnd_unread_awake, w_both);

        // Reveal & hover padding stay synchronized with awake + dnd combined
        let (rev_mid, pad_mid) =
            idle_pill_reveal_and_padding(164.0, true, true, true, true, false);
        assert!((rev_mid - 0.5).abs() < 1e-4);
        assert_eq!(pad_mid, 0.0);
    }

    #[test]
    fn update_notification_classifier_matches_only_chalzdock_update_alerts() {
        let update_notif = SystemNotification {
            id: -1001,
            event_id: 0,
            app_name: "ChalzDock".into(),
            title: "Update v1.4.1 ready".into(),
            body: "Click to install".into(),
            received_unix: 100,
            avatar_bgra: None,
        };
        assert!(is_update_notification(&update_notif));

        let case_insensitive = SystemNotification {
            app_name: "chalzdock".into(),
            ..update_notif.clone()
        };
        assert!(is_update_notification(&case_insensitive));

        let wrong_id = SystemNotification {
            id: 42,
            ..update_notif.clone()
        };
        assert!(!is_update_notification(&wrong_id));

        let wrong_app = SystemNotification {
            app_name: "Discord".into(),
            ..update_notif.clone()
        };
        assert!(!is_update_notification(&wrong_app));

        let wrong_title = SystemNotification {
            title: "Settings saved".into(),
            ..update_notif
        };
        assert!(!is_update_notification(&wrong_title));
    }

    #[test]
    fn clicking_update_toast_emits_trigger_app_update_and_dismisses_toast() {
        let now = Instant::now();
        let mut history = VecDeque::new();
        let mut next_seq = 1u64;
        let mut scroll_spring = Spring::smooth(0.0);
        let mut max_scroll = 0.0f32;
        let mut toast = None;
        let mut hover_anchor = None;

        let mut update_notif = SystemNotification {
            id: -1001,
            event_id: 0,
            app_name: "ChalzDock".into(),
            title: "Update v1.4.1 ready".into(),
            body: "Click to install".into(),
            received_unix: 100,
            avatar_bgra: None,
        };
        let mut regular_notif = SystemNotification {
            id: 77,
            event_id: 0,
            app_name: "Discord".into(),
            title: "Alex".into(),
            body: "Ping".into(),
            received_unix: 101,
            avatar_bgra: None,
        };

        let mut feed = NotifFeedState {
            notif_history: &mut history,
            next_notif_seq: &mut next_seq,
            notif_scroll_spring: &mut scroll_spring,
            notif_max_scroll: &mut max_scroll,
            toast: &mut toast,
            notif_hover_anchor: &mut hover_anchor,
        };
        assert!(feed.record_notification(&mut update_notif, false, None).is_some());
        assert!(feed.record_notification(&mut regular_notif, false, None).is_some());
        feed.post_notification(&update_notif, false, now);

        assert!(feed.notif_history[1].is_update_notif);
        assert!(!feed.notif_history[0].is_update_notif);
        assert!(feed.toast.as_ref().is_some_and(|t| t.is_update_notif));

        let pill = rect_f(200.0, 8.0, TOAST_NOTIF_W, TOAST_NOTIF_H);
        let hits = vec![HitBox {
            rect: pill,
            target: HitTarget::External(IslandAction::TriggerAppUpdate),
        }];
        let hit = resolve_island_click(260.0, 24.0, false, true, false, pill, &hits);
        assert!(matches!(
            hit,
            Some(HitTarget::External(IslandAction::TriggerAppUpdate))
        ));

        // Clicking a non-update toast without an update hitbox falls back to DismissToast
        let fallback_hit = resolve_island_click(260.0, 24.0, false, true, false, pill, &[]);
        assert!(matches!(
            fallback_hit,
            Some(HitTarget::External(IslandAction::DismissToast))
        ));
    }

    #[test]
    fn notifications_tab_update_banner_bounds_never_overlap_history_viewport() {
        let x0 = 100.0;
        let content_y = 58.0;
        let w = EXPANDED_W;

        let (no_banner, vp_no_banner) = notifications_tab_layout(x0, content_y, w, false);
        assert!(no_banner.is_none());
        assert_eq!(vp_no_banner.top, content_y + 34.0);

        let (banner_opt, vp_with_banner) = notifications_tab_layout(x0, content_y, w, true);
        let banner = banner_opt.expect("update banner rect should be present");
        assert!(banner.bottom < vp_with_banner.top);
        assert!((vp_with_banner.top - banner.bottom - 8.0).abs() < 0.01);
        assert_eq!(vp_with_banner.bottom, vp_no_banner.bottom);
        assert!(vp_with_banner.bottom > vp_with_banner.top);
    }

    #[test]
    fn stale_update_history_card_is_only_clickable_for_matching_available_release() {
        let entry = NotifHistoryEntry {
            seq_id: 1,
            notif_id: -1001,
            app_name: "ChalzDock".into(),
            title: "Update v1.4.1 available".into(),
            body: "Click to download & install".into(),
            received_unix: 100,
            unread: true,
            is_update_notif: true,
            avatar: None,
        };
        let matching = UpdateStatus::Available(crate::sys::updater::UpdateInfo {
            version: "1.4.1".into(),
            tag: "v1.4.1".into(),
            url: "https://github.com/example/repo/releases/tag/v1.4.1".into(),
            download_url: None,
            expected_sha256: None,
        });
        let mismatched = UpdateStatus::Available(crate::sys::updater::UpdateInfo {
            version: "1.4.2".into(),
            tag: "v1.4.2".into(),
            url: "https://github.com/example/repo/releases/tag/v1.4.2".into(),
            download_url: None,
            expected_sha256: None,
        });

        assert!(is_clickable_update_history_card(&entry, &matching));
        assert!(!is_clickable_update_history_card(&entry, &mismatched));
        assert!(!is_clickable_update_history_card(&entry, &UpdateStatus::UpToDate));
        assert!(!is_clickable_update_history_card(&entry, &UpdateStatus::Idle));
    }

    #[test]
    fn idle_pill_respects_widget_placement_for_media_and_weather() {
        let mut cfg = AppConfig::default();
        let (no_weather_w, _, _) = idle_pill_target_size(false, false, false, false, false, false);
        let (with_weather_w, _, _) = idle_pill_target_size(true, false, false, false, false, false);
        assert!(with_weather_w > no_weather_w);

        for placement in [WidgetPlacement::Island, WidgetPlacement::Both] {
            cfg.widget_weather = placement;
            cfg.widget_media = placement;
            let show_weather = idle_pill_shows_weather(true, cfg.widget_weather);
            let (w, _, _) = idle_pill_target_size(show_weather, false, false, false, false, false);
            assert!(show_weather);
            assert_eq!(w, with_weather_w);
            assert!(idle_pill_shows_media(true, cfg.widget_media));
        }

        for placement in [WidgetPlacement::Dock, WidgetPlacement::Off] {
            cfg.widget_weather = placement;
            cfg.widget_media = placement;
            let show_weather = idle_pill_shows_weather(true, cfg.widget_weather);
            let (w, _, _) = idle_pill_target_size(show_weather, false, false, false, false, false);
            assert!(!show_weather);
            assert_eq!(w, no_weather_w);
            assert!(!idle_pill_shows_media(true, cfg.widget_media));
        }
    }

    #[test]
    fn idle_pill_respects_widget_placement_for_timer_and_awake() {
        let mut cfg = AppConfig::default();
        let (no_awake_w, _, _) = idle_pill_target_size(false, false, false, false, false, false);
        let (with_awake_w, _, _) = idle_pill_target_size(false, false, false, true, false, false);
        assert!(with_awake_w > no_awake_w);

        for placement in [WidgetPlacement::Island, WidgetPlacement::Both] {
            cfg.widget_timer = placement;
            cfg.widget_awake = placement;
            let show_timer = cfg.widget_timer.on_island();
            let show_awake = cfg.widget_awake.on_island();
            assert!(show_timer);
            assert!(show_awake);

            let (w, _, _) = idle_pill_target_size(false, false, false, show_awake, false, false);
            assert_eq!(w, with_awake_w);

            assert!(compact_mode_shows_timer_pill(
                false,
                true,
                show_timer,
                IslandPage::Timer,
                false,
                true,
                true,
            ));
            assert!(!compact_mode_shows_idle_pill(
                false,
                true,
                show_timer,
                IslandPage::Timer,
                false,
                true,
                true,
            ));
        }

        for placement in [WidgetPlacement::Dock, WidgetPlacement::Off] {
            cfg.widget_timer = placement;
            cfg.widget_awake = placement;
            let show_timer = cfg.widget_timer.on_island();
            let show_awake = cfg.widget_awake.on_island();
            assert!(!show_timer);
            assert!(!show_awake);

            let (w, _, _) = idle_pill_target_size(false, false, false, show_awake, false, false);
            assert_eq!(w, no_awake_w);

            // Timer running with widget_timer = Dock/Off suppresses timer pill and falls back to idle pill.
            assert!(!compact_mode_shows_timer_pill(
                false,
                true,
                show_timer,
                IslandPage::Timer,
                false,
                true,
                true,
            ));
            assert!(compact_mode_shows_idle_pill(
                false,
                true,
                show_timer,
                IslandPage::Timer,
                false,
                true,
                true,
            ));
            assert!(compact_mode_shows_idle_pill(
                false,
                true,
                show_timer,
                IslandPage::Media,
                false,
                true,
                true,
            ));
            // Collapsing from Timer page when paused also returns to idle pill if widget_timer = Dock/Off.
            assert!(compact_mode_shows_idle_pill(
                false,
                false,
                show_timer,
                IslandPage::Timer,
                false,
                true,
                true,
            ));
        }
    }

    #[test]
    fn idle_pill_target_size_reserves_and_reclaims_mic_badge_width() {
        let (base_w, base_h, base_y) =
            idle_pill_target_size_full(false, false, false, false, false, false, false, false);
        let (mic_w, mic_h, mic_y) =
            idle_pill_target_size_full(false, false, false, false, false, true, false, false);
        assert_eq!(mic_w, base_w + 20.0);
        assert_eq!(mic_h, base_h);
        assert_eq!(mic_y, base_y);

        let (weather_base_w, _, _) =
            idle_pill_target_size_full(true, true, true, true, true, false, true, true);
        let (weather_mic_w, _, _) =
            idle_pill_target_size_full(true, true, true, true, true, true, true, true);
        assert_eq!(weather_mic_w, weather_base_w + 20.0);

        let (reclaimed_w, _, _) =
            idle_pill_target_size_full(false, false, false, false, false, false, false, false);
        assert_eq!(reclaimed_w, base_w);
    }

    #[test]
    fn idle_pill_mic_badge_hit_triggers_toggle_mic_mute_and_rest_expands() {
        let pill = rect_f(172.0, 8.0, 116.0, 30.0);
        let mic_hit = rect_f(183.0, 10.0, 18.0, 26.0);
        let hits = vec![HitBox {
            rect: mic_hit,
            target: HitTarget::ToggleMicMute,
        }];

        assert!(matches!(
            resolve_island_click(192.0, 23.0, false, false, false, pill, &hits),
            Some(HitTarget::ToggleMicMute)
        ));
        assert!(matches!(
            resolve_island_click(250.0, 23.0, false, false, false, pill, &hits),
            Some(HitTarget::External(IslandAction::ToggleExpand))
        ));
    }

    #[test]
    fn mic_hud_toast_builds_active_and_muted_privacy_banners() {
        let now = Instant::now();
        let active = build_mic_toast(Some("Discord"), false, now);
        assert_eq!(active.title, "Mic Active");
        assert_eq!(active.subtitle, "Discord is using your mic");
        assert_eq!(active.hud_kind, HudKind::Mic { muted: false });

        let muted = build_mic_toast(Some("Discord"), true, now);
        assert_eq!(muted.title, "Mic Muted");
        assert_eq!(muted.subtitle, "Discord · Input silenced");
        assert_eq!(muted.hud_kind, HudKind::Mic { muted: true });

        let generic = build_mic_toast(None, false, now);
        assert_eq!(generic.subtitle, "Microphone in use");
    }

    #[test]
    fn auto_hide_grace_keeps_island_open_until_deadline_then_hides() {
        let t0 = Instant::now();
        let mut was_hover = false;
        let mut grace = None;

        // Cursor at top edge keeps grace_until None during continuous hover
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            true,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(was_hover);
        assert!(grace.is_none());

        // Leaving edge starts the 450ms grace countdown
        let t_exit = t0 + Duration::from_millis(100);
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_exit,
            &mut was_hover,
            &mut grace,
        ));
        assert!(!was_hover);
        assert!(grace.is_some());

        // Still visible at +200ms and +449ms after exit
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_exit + Duration::from_millis(200),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_some());
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_exit + Duration::from_millis(449),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_some());

        // At +450ms after exit, grace expires and clears
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_exit + Duration::from_millis(450),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());
    }

    #[test]
    fn auto_hide_grace_refreshes_on_hover_and_restarts_on_leave() {
        let t0 = Instant::now();
        let mut was_hover = false;
        let mut grace = None;

        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            true,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());

        // Leave -> arms grace; re-enter Island at +300ms -> clears grace during continuous hover
        let t_leave1 = t0 + Duration::from_millis(10);
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_leave1,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_some());

        let t_hover = t_leave1 + Duration::from_millis(300);
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            true,
            450,
            t_hover,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());

        // Stay hovered past original deadline -> still open with grace_until == None
        let t_still_hover = t_leave1 + Duration::from_millis(600);
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            true,
            450,
            t_still_hover,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());

        // Leave -> fresh 450ms countdown (+400ms still open, +450ms hides)
        let t_leave2 = t_still_hover + Duration::from_millis(10);
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_leave2,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_some());
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_leave2 + Duration::from_millis(400),
            &mut was_hover,
            &mut grace,
        ));
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t_leave2 + Duration::from_millis(450),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());
    }

    #[test]
    fn auto_hide_zero_delay_hides_immediately_with_no_grace() {
        let t0 = Instant::now();
        let mut was_hover = false;
        let mut grace = None;

        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            true,
            0,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            0,
            t0 + Duration::from_millis(1),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());
    }

    #[test]
    fn auto_hide_toast_and_expanded_clear_grace_and_hide_immediately_after() {
        let t0 = Instant::now();
        let mut was_hover = false;
        let mut grace = Some(t0 + Duration::from_millis(450));

        // Toast active clears any stale grace and keeps grace_until None
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            true,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());

        // Expanded clears any stale grace and keeps grace_until None
        grace = Some(t0 + Duration::from_millis(450));
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            true,
            false,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());

        // Once toast/expanded ends without hover, hides immediately
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            true,
            false,
            false,
            false,
            false,
            450,
            t0 + Duration::from_millis(10),
            &mut was_hover,
            &mut grace,
        ));
    }

    #[test]
    fn auto_hide_dock_shown_clears_stale_grace() {
        let t0 = Instant::now();
        let mut was_hover = true;
        let mut grace = Some(t0 + Duration::from_millis(450));

        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::FollowDock,
            false,
            false,
            false,
            false,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(!was_hover);
        assert!(grace.is_none());
    }

    #[test]
    fn visibility_mode_always_visible_never_hides_or_arms_grace() {
        let t0 = Instant::now();
        let mut was_hover = true;
        let mut grace = Some(t0 + Duration::from_millis(450));

        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AlwaysVisible,
            true,
            false,
            false,
            false,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(!was_hover);
        assert!(grace.is_none());

        // Even after hover and exit while dock is hidden, stays visible and never arms grace
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AlwaysVisible,
            true,
            false,
            false,
            false,
            true,
            450,
            t0 + Duration::from_millis(10),
            &mut was_hover,
            &mut grace,
        ));
        assert!(!was_hover);
        assert!(grace.is_none());
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AlwaysVisible,
            true,
            false,
            false,
            false,
            false,
            450,
            t0 + Duration::from_millis(20),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());
    }

    #[test]
    fn visibility_mode_auto_hide_hides_independently_of_dock_with_hover_grace() {
        let t0 = Instant::now();
        let mut was_hover = false;
        let mut grace = None;

        // Hides even when dock_hidden == false (and even when live activity exists)
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::AutoHide,
            false,
            true,
            false,
            false,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));

        // Top-edge hover reveals, then hover exit honors Hide Delay grace
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AutoHide,
            false,
            false,
            false,
            false,
            true,
            450,
            t0 + Duration::from_millis(20),
            &mut was_hover,
            &mut grace,
        ));
        assert!(was_hover);
        let t_exit = t0 + Duration::from_millis(40);
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AutoHide,
            false,
            false,
            false,
            false,
            false,
            450,
            t_exit,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_some());
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AutoHide,
            false,
            false,
            false,
            false,
            false,
            450,
            t_exit + Duration::from_millis(449),
            &mut was_hover,
            &mut grace,
        ));
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::AutoHide,
            false,
            false,
            false,
            false,
            false,
            450,
            t_exit + Duration::from_millis(450),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());

        // Stays visible when expanded or toast active
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AutoHide,
            false,
            false,
            true,
            false,
            false,
            450,
            t_exit + Duration::from_millis(500),
            &mut was_hover,
            &mut grace,
        ));
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::AutoHide,
            false,
            false,
            false,
            true,
            false,
            450,
            t_exit + Duration::from_millis(510),
            &mut was_hover,
            &mut grace,
        ));
    }

    #[test]
    fn visibility_mode_activity_only_tracks_live_activity_and_hover_grace() {
        assert!(!island_has_live_activity(false, false, false, false));
        assert!(island_has_live_activity(true, false, false, false));
        assert!(island_has_live_activity(false, true, false, false));
        assert!(island_has_live_activity(false, false, true, false));
        assert!(island_has_live_activity(false, false, false, true));

        let t0 = Instant::now();
        let mut was_hover = false;
        let mut grace = None;

        // Idle hides even when Dock is visible
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::ActivityOnly,
            false,
            island_has_live_activity(false, false, false, false),
            false,
            false,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));

        // Any live activity (media, timer, mic, drag) keeps Island visible even when Dock is hidden
        for (media, timer, mic, drag) in [
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            was_hover = true;
            grace = Some(t0 + Duration::from_millis(450));
            assert!(!resolve_island_auto_hide(
                IslandVisibilityMode::ActivityOnly,
                true,
                island_has_live_activity(media, timer, mic, drag),
                false,
                false,
                false,
                450,
                t0,
                &mut was_hover,
                &mut grace,
            ));
            assert!(!was_hover);
            assert!(grace.is_none());
        }

        // Expanded and toast also keep Island visible while idle
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::ActivityOnly,
            false,
            false,
            true,
            false,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::ActivityOnly,
            false,
            false,
            false,
            true,
            false,
            450,
            t0,
            &mut was_hover,
            &mut grace,
        ));

        // Idle hover reveals and respects Hide Delay grace on exit
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::ActivityOnly,
            false,
            false,
            false,
            false,
            true,
            450,
            t0 + Duration::from_millis(10),
            &mut was_hover,
            &mut grace,
        ));
        let t_exit = t0 + Duration::from_millis(30);
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::ActivityOnly,
            false,
            false,
            false,
            false,
            false,
            450,
            t_exit,
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_some());
        assert!(!resolve_island_auto_hide(
            IslandVisibilityMode::ActivityOnly,
            false,
            false,
            false,
            false,
            false,
            450,
            t_exit + Duration::from_millis(449),
            &mut was_hover,
            &mut grace,
        ));
        assert!(resolve_island_auto_hide(
            IslandVisibilityMode::ActivityOnly,
            false,
            false,
            false,
            false,
            false,
            450,
            t_exit + Duration::from_millis(450),
            &mut was_hover,
            &mut grace,
        ));
        assert!(grace.is_none());
    }

    #[test]
    fn reconcile_live_cursor_clears_stale_mouse_pos_unless_inside_or_dragging() {
        let pill = rect_f(100.0, 8.0, 120.0, 30.0);

        // Inside pill -> keeps mouse_pos
        let mut pos = Some((150.0, 20.0));
        assert!(!reconcile_cursor_pos(&mut pos, false, pill, Some((155.0, 22.0))));
        assert_eq!(pos, Some((150.0, 20.0)));

        // Outside pill and not dragging -> clears stale mouse_pos
        assert!(reconcile_cursor_pos(&mut pos, false, pill, Some((50.0, 80.0))));
        assert!(pos.is_none());

        // Outside pill while dragging -> preserves mouse_pos
        let mut drag_pos = Some((150.0, 20.0));
        assert!(!reconcile_cursor_pos(&mut drag_pos, true, pill, Some((50.0, 80.0))));
        assert_eq!(drag_pos, Some((150.0, 20.0)));
    }

    #[test]
    fn reveal_corridor_bridges_top_gap_only_when_revealed() {
        let settled_pill = rect_f(100.0, 10.0, 120.0, 30.0);
        let rising_pill = rect_f(100.0, -24.0, 120.0, 30.0);
        // Hidden: never triggers in the top gap or destination pill (preserves browser-tab safety)
        assert!(!is_cursor_in_reveal_corridor(
            true,
            rising_pill,
            settled_pill,
            Some((160.0, 6.0)),
        ));
        assert!(!is_cursor_in_reveal_corridor(
            true,
            rising_pill,
            settled_pill,
            Some((160.0, 20.0)),
        ));
        // Revealed & animating down: keeps reveal active through Y=0 -> 8 -> 20 DIP into destination pill
        assert!(is_cursor_in_reveal_corridor(
            false,
            rising_pill,
            settled_pill,
            Some((160.0, 8.0)),
        ));
        assert!(is_cursor_in_reveal_corridor(
            false,
            rising_pill,
            settled_pill,
            Some((160.0, 20.0)),
        ));
        // Outside horizontal span or below destination pill: immediately releases reveal
        assert!(!is_cursor_in_reveal_corridor(
            false,
            rising_pill,
            settled_pill,
            Some((80.0, 20.0)),
        ));
        assert!(!is_cursor_in_reveal_corridor(
            false,
            rising_pill,
            settled_pill,
            Some((160.0, 45.0)),
        ));
    }

    #[test]
    fn basic_battery_poll_preserves_live_fields_until_power_state_changes() {
        let live = BatteryHealth {
            has_battery: true,
            percent: 82,
            ac_online: true,
            charging: true,
            design_capacity_mwh: 56_300,
            full_charge_mwh: 48_500,
            health_pct: Some(86),
            cycle_count: Some(120),
            life_secs: None,
            rate_mw: Some(18_800),
            voltage_mv: Some(12_150),
            current_capacity_mwh: Some(39_770),
            ..Default::default()
        };

        // Basic poll (is_detailed = false) with matching ac_online + charging preserves live V/Wh/W
        let basic_same = BatteryHealth {
            has_battery: true,
            percent: 83,
            ac_online: true,
            charging: true,
            design_capacity_mwh: 56_300,
            full_charge_mwh: 48_500,
            health_pct: Some(86),
            cycle_count: Some(120),
            ..Default::default()
        };
        let merged = merge_battery_health_preserving_live(live, basic_same, false);
        assert_eq!(merged.percent, 83);
        assert_eq!(merged.rate_mw, Some(18_800));
        assert_eq!(merged.voltage_mv, Some(12_150));
        assert_eq!(merged.current_capacity_mwh, Some(39_770));

        // Failed detailed poll (is_detailed = true with None live fields) MUST clear stale readings
        let failed_detailed = BatteryHealth {
            has_battery: true,
            percent: 83,
            ac_online: true,
            charging: true,
            rate_mw: None,
            voltage_mv: None,
            current_capacity_mwh: None,
            ..Default::default()
        };
        let cleared_failed = merge_battery_health_preserving_live(live, failed_detailed, true);
        assert_eq!(cleared_failed.rate_mw, None);
        assert_eq!(cleared_failed.voltage_mv, None);
        assert_eq!(cleared_failed.current_capacity_mwh, None);

        // Flipping ac_online clears live fields cleanly (and subsequent basic poll keeps them cleared)
        let basic_unplugged = BatteryHealth {
            has_battery: true,
            percent: 83,
            ac_online: false,
            charging: false,
            ..Default::default()
        };
        let cleared_ac = merge_battery_health_preserving_live(live, basic_unplugged, false);
        assert_eq!(cleared_ac.rate_mw, None);
        assert_eq!(cleared_ac.voltage_mv, None);
        assert_eq!(cleared_ac.current_capacity_mwh, None);
        let later_basic = merge_battery_health_preserving_live(cleared_ac, basic_unplugged, false);
        assert_eq!(later_basic.rate_mw, None);
        assert_eq!(later_basic.voltage_mv, None);
        assert_eq!(later_basic.current_capacity_mwh, None);

        // Flipping charging while ac_online stays true also clears live fields
        let basic_not_charging = BatteryHealth {
            has_battery: true,
            percent: 100,
            ac_online: true,
            charging: false,
            ..Default::default()
        };
        let cleared_chg = merge_battery_health_preserving_live(live, basic_not_charging, false);
        assert_eq!(cleared_chg.rate_mw, None);
        assert_eq!(cleared_chg.voltage_mv, None);
        assert_eq!(cleared_chg.current_capacity_mwh, None);

        // No battery clears live fields
        let desktop = BatteryHealth::default();
        let cleared_desktop = merge_battery_health_preserving_live(live, desktop, false);
        assert!(!cleared_desktop.has_battery);
        assert_eq!(cleared_desktop.rate_mw, None);
        assert_eq!(cleared_desktop.voltage_mv, None);
        assert_eq!(cleared_desktop.current_capacity_mwh, None);

        // Detailed poll updates live fields directly
        let detailed_next = BatteryHealth {
            has_battery: true,
            percent: 84,
            ac_online: true,
            charging: true,
            rate_mw: Some(15_200),
            voltage_mv: Some(12_210),
            current_capacity_mwh: Some(40_740),
            ..Default::default()
        };
        let updated = merge_battery_health_preserving_live(live, detailed_next, true);
        assert_eq!(updated.rate_mw, Some(15_200));
        assert_eq!(updated.voltage_mv, Some(12_210));
        assert_eq!(updated.current_capacity_mwh, Some(40_740));
    }

    #[test]
    fn search_recent_chip_width_clamps_safely_below_175_dip() {
        let pad = 16.0;
        let gap = 7.0;
        for width in [0.0f32, 50.0, 120.0, 174.0, 175.0, EXPANDED_W] {
            let inner_w = width - pad * 2.0;
            let res = search_recent_chip_width("rust direct2d docs", inner_w, gap);
            if (inner_w - gap) * 0.5 <= 24.0 {
                assert!(res.is_none());
            } else {
                let cw = res.expect("chip width");
                assert!(cw.is_finite() && cw > 0.0 && cw <= (inner_w - gap) * 0.5);
            }
        }
    }

    #[test]
    fn collapsed_scroll_cycle_visits_enabled_widgets_and_hub_uses_idle_pill_when_paused() {
        // Full cycle with all glanceable widgets enabled
        assert_eq!(
            collapsed_cycle_pages(true, true, true, true),
            vec![
                IslandPage::Hub,
                IslandPage::Media,
                IslandPage::Weather,
                IslandPage::Ai,
                IslandPage::Stats,
                IslandPage::ScreenTime,
                IslandPage::Battery,
                IslandPage::Timer,
            ]
        );
        // Stepping forward and wrapping backward skips disabled Weather/AI/Timer cleanly
        let next = step_collapsed_page(IslandPage::Hub, 1, true, false, false, false);
        assert_eq!(next, IslandPage::Media);
        let next2 = step_collapsed_page(next, 1, true, false, false, false);
        assert_eq!(next2, IslandPage::Stats);
        let prev = step_collapsed_page(IslandPage::Hub, -1, true, false, false, false);
        assert_eq!(prev, IslandPage::Battery);

        // Hub shows Idle Pill when media is paused (show_compact_media = false),
        // and compact Music pill only when media is actively playing (show_compact_media = true).
        assert!(compact_mode_shows_idle_pill(
            false,
            false,
            true,
            IslandPage::Hub,
            false,
            true,
            true,
        ));
        assert!(!compact_mode_shows_idle_pill(
            false,
            false,
            true,
            IslandPage::Hub,
            true,
            true,
            true,
        ));
    }

    #[test]
    fn hub_auto_reflow_and_module_visibility_hide_unused_tiles_and_compact_height() {
        let mut cfg = AppConfig::default();
        let all_vis = IslandModuleVisibility::from_cfg(&cfg);
        assert_eq!(all_vis.visible_hub_count(), 12);
        assert_eq!(hub_expanded_height_for_count(12), HUB_EXPANDED_H);

        // Hide AI (via WidgetPlacement::Off), Convert, Ticker, Alerts -> 8 tiles = 4x2 grid (224 DIP)
        cfg.widget_ai = crate::config::WidgetPlacement::Off;
        cfg.island_mod_converter = false;
        cfg.island_mod_ticker = false;
        cfg.island_mod_alerts = false;
        let vis = IslandModuleVisibility::from_cfg(&cfg);
        assert_eq!(vis.visible_hub_count(), 8);
        assert!(!vis.is_page_visible(IslandPage::Ai));
        assert!(!vis.is_page_visible(IslandPage::Converter));
        assert!(!vis.is_page_visible(IslandPage::Ticker));
        assert!(!vis.is_page_visible(IslandPage::Notifications));
        assert_eq!(hub_expanded_height_for_count(8), 224.0);
        let rects8 = hub_tile_rects_for_count(40.0, 60.0, HUB_W, 8);
        assert_eq!(rects8.len(), 8);
        assert!(rects8[7].bottom < rects8[0].top + 200.0);

        // 6 tiles -> balanced 3x2 grid (224 DIP); 3 tiles -> 3x1 row (142 DIP); 0 tiles -> 142 DIP
        assert_eq!(hub_columns_for_count(6), 3);
        assert_eq!(hub_expanded_height_for_count(6), 224.0);
        assert_eq!(hub_columns_for_count(3), 3);
        assert_eq!(hub_expanded_height_for_count(3), 142.0);
        assert_eq!(hub_expanded_height_for_count(0), 142.0);
        assert!(hub_tile_rects_for_count(40.0, 60.0, HUB_W, 0).is_empty());

        // Collapsed wheel cycle skips disabled Stats, ScreenTime, and Battery modules too
        cfg.island_mod_stats = false;
        cfg.island_mod_screentime = false;
        cfg.island_mod_battery = false;
        let vis2 = IslandModuleVisibility::from_cfg(&cfg);
        let cycle = collapsed_cycle_pages_with_modules(vis2);
        assert!(!cycle.contains(&IslandPage::Ai));
        assert!(!cycle.contains(&IslandPage::Stats));
        assert!(!cycle.contains(&IslandPage::ScreenTime));
        assert!(!cycle.contains(&IslandPage::Battery));
        assert_eq!(cycle[0], IslandPage::Hub);
    }

    #[test]
    fn hidden_alerts_cannot_render_or_trigger_from_hub_and_empty_hub_routes_to_island_modules() {
        let mut cfg = AppConfig::default();
        let vis_on = IslandModuleVisibility::from_cfg(&cfg);
        let x0 = (ISLAND_HOST_W as f32 - HUB_W) * 0.5;
        let y0 = TOP_MARGIN;
        let qr_r = hub_header_qr_rect(x0, y0, HUB_W);

        // Alerts enabled with unread notifications: badge renders cleanly left of QR button
        let badge_on = hub_header_alerts_pill_rect(x0, y0, HUB_W, vis_on, true, 3)
            .expect("alerts header badge should render when alerts enabled");
        assert!(badge_on.right < qr_r.left);

        // Alerts hidden: Hub header omits Alerts badge & hitbox completely even with unread alerts
        cfg.island_mod_alerts = false;
        let vis_off = IslandModuleVisibility::from_cfg(&cfg);
        assert_eq!(
            hub_header_alerts_pill_rect(x0, y0, HUB_W, vis_off, false, 5),
            None
        );
        assert!(!vis_off.is_page_visible(IslandPage::Notifications));

        // Empty Hub recovery card routes directly to Settings -> Widgets -> Island Hub Modules
        assert!(matches!(
            hub_empty_state_action(),
            IslandAction::OpenIslandHubSettings
        ));
    }

    #[test]
    fn dock_only_widgets_open_detail_and_survive_render_without_exposing_hub_wheel_or_stale_select() {
        let mut cfg = AppConfig {
            widget_media: WidgetPlacement::Dock,
            widget_weather: WidgetPlacement::Dock,
            widget_ai: WidgetPlacement::Dock,
            widget_timer: WidgetPlacement::Dock,
            widget_shelf: WidgetPlacement::Dock,
            ..AppConfig::default()
        };
        let vis = IslandModuleVisibility::from_cfg(&cfg);
        let dock_only_pages = [
            IslandPage::Media,
            IslandPage::Weather,
            IslandPage::Ai,
            IslandPage::Timer,
            IslandPage::Shelf,
        ];

        // 1. Dock-only widgets are hidden from Hub, collapsed scroll cycle, and stale SelectPage
        assert_eq!(vis.visible_hub_count(), 7);
        let collapsed_cycle = collapsed_cycle_pages_with_modules(vis);
        for page in dock_only_pages {
            assert!(!vis.is_page_visible(page), "{page:?} must stay hidden from Hub/scroll");
            assert!(vis.is_dock_accessible(page), "{page:?} must allow explicit Dock open");
            assert!(!collapsed_cycle.contains(&page));
            assert_eq!(
                resolve_hub_page_selection(vis, page_index_of(page)),
                IslandPage::HUB_INDEX,
                "stale SelectPage for Dock-only {page:?} must fall back to Hub"
            );
        }

        // 2. Explicit Dock open lands on exact detail and survives render/visibility reconciliation
        for page in dock_only_pages {
            let (mut page_index, mut dock_detail_page) =
                resolve_dock_detail_open(vis, page).expect("Dock-only widget should open detail");
            assert_eq!(IslandPage::ALL[page_index], page);
            assert_eq!(dock_detail_page, Some(page));

            // Subsequent renders / visibility syncs keep the Dock-only detail open
            assert!(!reconcile_page_for_visibility(
                vis,
                &mut page_index,
                true,
                &mut dock_detail_page
            ));
            assert_eq!(IslandPage::ALL[page_index], page);
            assert_eq!(dock_detail_page, Some(page));

            // Back button (<) returns cleanly to Hub and clears Dock-only grant
            dock_detail_page = None;
            page_index = resolve_hub_page_selection(vis, IslandPage::HUB_INDEX);
            assert_eq!(page_index, IslandPage::HUB_INDEX);
            assert_eq!(dock_detail_page, None);
            assert_eq!(
                resolve_hub_page_selection(vis, page_index_of(page)),
                IslandPage::HUB_INDEX
            );

            // Re-open from Dock, then collapse -> reconciles cleanly back to Hub
            let (mut page_index2, mut dock_detail2) =
                resolve_dock_detail_open(vis, page).expect("reopen should succeed");
            assert!(reconcile_page_for_visibility(
                vis,
                &mut page_index2,
                false,
                &mut dock_detail2
            ));
            assert_eq!(page_index2, IslandPage::HUB_INDEX);
            assert_eq!(dock_detail2, None);
        }

        // 3. Visibility change (Dock -> Off) while open kicks back to Hub and blocks stale Dock open
        let (mut weather_idx, mut weather_tag) =
            resolve_dock_detail_open(vis, IslandPage::Weather).unwrap();
        cfg.widget_weather = WidgetPlacement::Off;
        let vis_off = IslandModuleVisibility::from_cfg(&cfg);
        assert!(reconcile_page_for_visibility(
            vis_off,
            &mut weather_idx,
            true,
            &mut weather_tag
        ));
        assert_eq!(weather_idx, IslandPage::HUB_INDEX);
        assert_eq!(weather_tag, None);
        assert!(resolve_dock_detail_open(vis_off, IslandPage::Weather).is_none());

        // Visibility change (Dock -> Island): stale Dock open blocked, Hub selection allowed
        cfg.widget_weather = WidgetPlacement::Island;
        let vis_island = IslandModuleVisibility::from_cfg(&cfg);
        assert!(resolve_dock_detail_open(vis_island, IslandPage::Weather).is_none());
        assert_eq!(
            resolve_hub_page_selection(vis_island, page_index_of(IslandPage::Weather)),
            page_index_of(IslandPage::Weather)
        );
    }

    #[test]
    fn hidden_alerts_toast_creation_and_stale_execution_never_expand_or_mark_read() {
        // 1. Event creation guards: hidden Alerts body maps to DismissToast (never OpenNotificationsFromToast)
        assert!(matches!(
            notification_toast_body_action(false, true),
            IslandAction::OpenNotificationsFromToast
        ));
        assert!(matches!(
            notification_toast_body_action(false, false),
            IslandAction::DismissToast
        ));
        assert!(matches!(
            notification_toast_body_action(true, false),
            IslandAction::TriggerAppUpdate
        ));

        let now = Instant::now();
        let make_toast = || {
            Some(IslandToast {
                title: "Ping".into(),
                subtitle: "Hello".into(),
                progress: None,
                muted_speaker: false,
                hud_kind: HudKind::Notification,
                app_name: Some("Discord".into()),
                accent: (0.4, 0.6, 1.0),
                is_update_notif: false,
                expires_at: now + Duration::from_secs(5),
            })
        };
        let make_history = || {
            let mut h = VecDeque::new();
            h.push_back(NotifHistoryEntry {
                seq_id: 1,
                notif_id: 101,
                app_name: "Discord".into(),
                title: "Ping".into(),
                body: "Hello".into(),
                avatar: None,
                received_unix: 1000,
                unread: true,
                is_update_notif: false,
            });
            h
        };

        let mut cfg = AppConfig {
            island_mod_alerts: false,
            ..AppConfig::default()
        };
        let vis_hidden = IslandModuleVisibility::from_cfg(&cfg);

        // 2. Stale OpenNotificationsFromToast (enqueued while Alerts visible, handled after Alerts hidden)
        let mut expanded = false;
        let mut page_index = IslandPage::HUB_INDEX;
        let mut dock_tag = None;
        let mut toast = make_toast();
        let mut history = make_history();
        let res = apply_island_toast_click_state(
            IslandAction::OpenNotificationsFromToast,
            vis_hidden,
            &mut expanded,
            &mut page_index,
            &mut dock_tag,
            &mut toast,
            &mut history,
        );
        assert!(res.is_none(), "stale OpenNotificationsFromToast must be ignored when Alerts hidden");
        assert!(!expanded, "hidden Alerts toast click must never expand Hub");
        assert_eq!(page_index, IslandPage::HUB_INDEX);
        assert!(toast.is_some(), "stale ignored action must not silently consume unrelated toast");
        assert!(history[0].unread, "hidden Alerts toast click must never mark notifications read");

        // 3. Intentional DismissToast still dismisses toast without expanding Hub or marking read
        let dismiss_res = apply_island_toast_click_state(
            IslandAction::DismissToast,
            vis_hidden,
            &mut expanded,
            &mut page_index,
            &mut dock_tag,
            &mut toast,
            &mut history,
        );
        assert!(matches!(dismiss_res, Some(IslandAction::DismissToast)));
        assert!(!expanded);
        assert!(toast.is_none());
        assert!(history[0].unread, "dismissing toast must not mark notifications read");

        // 4. When Alerts IS visible, OpenNotificationsFromToast still expands to Alerts and marks read
        cfg.island_mod_alerts = true;
        let vis_shown = IslandModuleVisibility::from_cfg(&cfg);
        let mut toast_vis = make_toast();
        let open_res = apply_island_toast_click_state(
            IslandAction::OpenNotificationsFromToast,
            vis_shown,
            &mut expanded,
            &mut page_index,
            &mut dock_tag,
            &mut toast_vis,
            &mut history,
        );
        assert!(matches!(
            open_res,
            Some(IslandAction::OpenNotificationsFromToast)
        ));
        assert!(expanded);
        assert_eq!(page_index, page_index_of(IslandPage::Notifications));
        assert!(toast_vis.is_none());
        assert!(!history[0].unread);
    }
}
