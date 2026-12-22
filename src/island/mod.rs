use crate::ai::oauth::{start_sign_in, AuthToastEvent};
use crate::ai::quota::AiQuotaManager;
use crate::ai::store::{AccountSlot, AiAccountStore, AiProvider, MAX_SLOTS_PER_PROVIDER};
use crate::config::{AppConfig, WidgetPlacement};
use crate::gfx::dcomp::{
    point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext, GlassButtonStyle,
    LiquidDropletParams, SurfaceRole, TextAlign,
};
use crate::gfx::spring::Spring;
use crate::shell::windows::launch_target;
use crate::sys::audio::{AudioDeviceInfo, AudioState, MicUsageState};
use crate::sys::media::MediaSnapshot;
use crate::sys::memo::{Memo, MemoStore, RepeatMode};
use crate::sys::notifications::SystemNotification;
use crate::sys::power::PowerEvent;
use crate::sys::shelf::{ShelfKind, ShelfStore, MAX_SHELF_ITEMS};
use crate::sys::stock::{merge_live_bar, merge_live_intraday, trading_minute_slot, IntradayData, IntradayPoint, KlineBar, KlinePeriod, OrderBook, StockDetailData};
use crate::sys::updater::UpdateStatus;
pub use crate::sys::weather::{WeatherLocation, WeatherSearchState};
use crate::sys::weather::{WeatherKind, WeatherSnapshot};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::core::w;

pub const ISLAND_HOST_W: u32 = 460;
pub const ISLAND_HOST_H: u32 = 456;

const IDLE_PILL_H: f32 = 30.0;
const IDLE_PILL_TOP_Y: f32 = TOP_MARGIN;
const COMPACT_W: f32 = 308.0;
const COMPACT_H: f32 = 46.0;
const EXPANDED_W: f32 = 436.0;

const UPPER_TABS_TOP_OFFSET: f32 = 10.0;
const UPPER_TABS_H: f32 = 32.0;
const UPPER_HEADER_SIDE_PAD: f32 = 12.0;
const UPPER_HEADER_GAP: f32 = 8.0;
const UPPER_SETTINGS_BTN_SIZE: f32 = 32.0;
const CONTENT_TOP_OFFSET: f32 = 50.0;

const MEDIA_EXPANDED_H: f32 = 428.0;
const NOTIF_EXPANDED_H: f32 = 348.0;
const SEARCH_EXPANDED_H: f32 = 214.0;
const SHELF_EXPANDED_H: f32 = 324.0;
const WEATHER_EXPANDED_H: f32 = 376.0;
const AI_EXPANDED_H: f32 = 440.0;
const STOCK_EXPANDED_H: f32 = 430.0;
const AI_DROPDOWN_VISIBLE: usize = 6;
const KLINE_ZOOM_MIN: usize = 15;
const KLINE_ZOOM_MAX: usize = 240;
const STOCK_ROW_H: f32 = 34.0;
const STOCK_VISIBLE_ROWS: usize = 9;
const TIMER_EXPANDED_H: f32 = 232.0;

const MAX_NOTIF_HISTORY: usize = 25;
const NOTIF_ROW_H: f32 = 62.0;
const NOTIF_ROW_GAP: f32 = 6.0;

const WEB_SEARCH_MAX_QUERY_CHARS: usize = 120;
const MAX_RECENT_WEB_SEARCHES: usize = 4;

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
const VK_LEFT: u32 = 0x25;
const VK_RIGHT: u32 = 0x27;
const VK_UP: u32 = 0x26;
const VK_DOWN: u32 = 0x28;

const TOAST_W: f32 = 348.0;
const TOAST_H: f32 = 52.0;
const TOAST_NOTIF_W: f32 = 372.0;
const TOAST_NOTIF_H: f32 = 58.0;
const TOP_MARGIN: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IslandPage {
    Media,
    Memo,
    Search,
    Shelf,
    Weather,
    Ai,
    Stock,
    Timer,
}

impl IslandPage {
    pub const ALL: [IslandPage; 8] = [
        IslandPage::Media,
        IslandPage::Memo,
        IslandPage::Search,
        IslandPage::Shelf,
        IslandPage::Weather,
        IslandPage::Ai,
        IslandPage::Stock,
        IslandPage::Timer,
    ];

    pub const SHELF_INDEX: usize = 3;
}

pub fn page_index_of(page: IslandPage) -> usize {
    IslandPage::ALL
        .iter()
        .position(|&p| p == page)
        .unwrap_or(0)
}

/// 备忘录/搜索页签的可见性：智能按内容显隐。
/// - Off：彻底隐藏
/// - Island / Both：始终显示
/// - Dock：仅当有内容时显示（备忘录有条目、搜索有历史查询）
fn memo_search_page_visible(
    page: IslandPage,
    placement: WidgetPlacement,
    memo_count: usize,
    search_has_content: bool,
) -> bool {
    match placement {
        WidgetPlacement::Off => false,
        WidgetPlacement::Island | WidgetPlacement::Both => true,
        WidgetPlacement::Dock => match page {
            IslandPage::Memo => memo_count > 0,
            IslandPage::Search => search_has_content,
            _ => true,
        },
    }
}

/// 股票页签的可见性：Off 隐藏；Island/Both 始终显示；Dock 仅当有自选股时显示。
fn stock_page_visible(placement: WidgetPlacement, stock_count: usize) -> bool {
    match placement {
        WidgetPlacement::Off => false,
        WidgetPlacement::Island | WidgetPlacement::Both => true,
        WidgetPlacement::Dock => stock_count > 0,
    }
}

/// 依据配置与内容状态计算当前应显示的页签序列（保持 ALL 的相对顺序）。
fn visible_island_pages(
    cfg: &AppConfig,
    memo_count: usize,
    search_has_content: bool,
    stock_count: usize,
) -> Vec<IslandPage> {
    IslandPage::ALL
        .iter()
        .copied()
        .filter(|&p| match p {
            IslandPage::Memo => memo_search_page_visible(p, cfg.widget_memo, memo_count, search_has_content),
            IslandPage::Search => memo_search_page_visible(p, cfg.widget_search, memo_count, search_has_content),
            IslandPage::Stock => stock_page_visible(cfg.widget_stock, stock_count),
            _ => true,
        })
        .collect()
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
        title: if audio.muted { tr!("Sound Muted") } else { tr!("Volume") }.into(),
        subtitle: if audio.muted {
            tr!("Output silenced")
        } else {
            tr!("System audio")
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
        title: tr!("Brightness").into(),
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
        LockKeyKind::CapsLock => tr!("Caps Lock"),
        LockKeyKind::NumLock => tr!("Num Lock"),
    };
    IslandToast {
        title: title.into(),
        subtitle: if on { tr!("Enabled") } else { tr!("Disabled") }.into(),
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
        tr!("Bluetooth").to_string()
    } else {
        trimmed.to_string()
    };
    IslandToast {
        title,
        subtitle: if connected {
            tr!("Connected")
        } else {
            tr!("Disconnected")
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
            tr!("Fully Charged").to_string(),
            tr!("Connected to power").to_string(),
            p,
            true,
            (0.24, 0.84, 0.52),
        ),
        PowerEvent::PluggedIn(p) => (
            tr!("Charging").to_string(),
            tr!("Power adapter connected").to_string(),
            p,
            true,
            (0.24, 0.84, 0.52),
        ),
        PowerEvent::Unplugged(p) => (
            tr!("On Battery").to_string(),
            tr!("Running on battery").to_string(),
            p,
            false,
            (0.92, 0.94, 0.98),
        ),
        PowerEvent::LowBattery(p) => (
            tr!("Low Battery").to_string(),
            tr!("Connect power soon").to_string(),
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
    now: Instant,
) -> IslandToast {
    IslandToast {
        title: hex.to_string(),
        subtitle: if copied {
            tr!("Copied & saved to Shelf")
        } else {
            tr!("Saved to Shelf (Clipboard busy)")
        }
        .into(),
        progress: None,
        muted_speaker: false,
        hud_kind: HudKind::ColorPick { r, g, b },
        app_name: None,
        is_update_notif: false,
        accent: lift_color_accent(r, g, b),
        expires_at: now + Duration::from_millis(2200),
    }
}

fn build_snip_toast(width: u32, height: u32, copied: bool, now: Instant) -> IslandToast {
    IslandToast {
        title: if copied { tr!("Snip Copied") } else { tr!("Snip Saved") }.into(),
        subtitle: if copied {
            tr!("{width} × {height} · Saved to Shelf")
                .replace("{width}", &width.to_string())
                .replace("{height}", &height.to_string())
        } else {
            tr!("Saved to Shelf (Clipboard busy)").into()
        },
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
        title: tr!("Do Not Disturb").into(),
        subtitle: if on {
            tr!("Silencing alerts")
        } else {
            tr!("Notifications restored")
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

fn build_ocr_toast(word_count: usize, preview: &str, copied: bool, now: Instant) -> IslandToast {
    if word_count == 0 {
        return IslandToast {
            title: tr!("No Text Detected").into(),
            subtitle: tr!("Try a clearer selection").into(),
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
    IslandToast {
        title: if copied {
            tr!("Extracted {word_count} words").replace("{word_count}", &word_count.to_string())
        } else {
            tr!("Text Saved to Shelf").into()
        },
        subtitle: if copied {
            if trimmed_preview.is_empty() {
                tr!("Copied & saved to Shelf").into()
            } else {
                trimmed_preview.to_string()
            }
        } else {
            tr!("Clipboard busy · Saved to Shelf").into()
        },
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
        title: tr!("Keep Awake").into(),
        subtitle: if active {
            if trimmed.is_empty() {
                tr!("Active").into()
            } else {
                tr!("Active · {trimmed}").replace("{trimmed}", trimmed)
            }
        } else {
            tr!("Normal sleep restored").into()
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
        title: if muted { tr!("Mic Muted") } else { tr!("Mic Active") }.into(),
        subtitle: match (muted, trimmed.is_empty()) {
            (false, false) => tr!("{trimmed} is using your mic").replace("{trimmed}", trimmed),
            (false, true) => tr!("Microphone in use").into(),
            (true, false) => tr!("{trimmed} · Input silenced").replace("{trimmed}", trimmed),
            (true, true) => tr!("Microphone silenced").into(),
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

#[allow(clippy::too_many_arguments)]
fn resolve_island_auto_hide(
    dock_hidden: bool,
    expanded: bool,
    has_toast: bool,
    hovering_or_edge: bool,
    delay_ms: u32,
    now: Instant,
    was_hovering_or_edge: &mut bool,
    grace_until: &mut Option<Instant>,
) -> bool {
    if !dock_hidden {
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

#[derive(Debug, Clone, PartialEq)]
pub enum IslandAction {
    ToggleExpand,
    SelectPage(usize),
    OpenAppSettings,
    MediaToggle,
    MediaPrev,
    MediaNext,
    MediaToggleRepeat,
    MediaSeek(f64),
    MediaSelectTrack(usize),
    ToggleMute,
    ToggleMicMute,
    SetVolume(f32),
    RefreshAudioOutputs,
    SelectAudioOutput(String),
    TimerToggle,
    TimerReset,
    TimerSetPreset(u32),
    RefreshWeather,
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
    // AI 服务配置弹窗（空起点 + 右键添加）
    OpenAiConfigDialog,
    SaveAiService(AiProvider, String),
    RemoveAiService(AiProvider),
    // 自选股
    StockAddDialog,
    StockAdd(String),
    StockRemove(String),
    StockDetailDialog(String),
    StockKlinePeriod(String, KlinePeriod),
    StockAlertDialog(String),
    /// 设置四类预警：价格上限/下限、涨幅上限/跌幅下限，global_pct=涨跌幅同步到全部自选股
    StockSetAlert(String, Option<f32>, Option<f32>, Option<f32>, Option<f32>, bool),
    /// 右键菜单快速清除某类预警：true=涨跌幅，false=价格
    StockClearAlert(String, bool),
    StockRefresh,
    ShelfActivateItem(u64),
    ShelfRemoveItem(u64),
    ShelfClearAll,
    OpenCalendar,
    OpenMemoDetail(u64),
    TriggerAppUpdate,
    DismissToast,
}

#[derive(Debug, Clone, PartialEq)]
enum HitTarget {
    External(IslandAction),
    // 配置弹窗内部控件
    ModalProvider(usize),
    ModalKeyField,
    ModalHighField,
    ModalLowField,
    ModalPctUpField,
    ModalPctDownField,
    ModalGlobalToggle,
    ModalKlinePeriod(usize),
    ModalKlineRetry,
    ModalKlinePrevStock,
    ModalKlineNextStock,
    ModalBlocker,
    ModalConfirm,
    ModalCancel,
    ModalDropdownToggle,
    DismissNotifHistory(u64),
    ClearNotifHistory,
    SelectMemo(u64),
    DeleteMemo(u64),
    DeleteSelectedMemos,
    SelectAiProvider(usize),
    ClearWebSearchQuery,
    SubmitWebSearch,
    RunRecentWebSearch(String),
    ToggleAudioOutputPicker,
    ToggleMicMute,
    ScrubSeek,
    ScrubVolume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrubDrag {
    Seek,
    Volume,
}

struct HitBox {
    rect: D2D_RECT_F,
    target: HitTarget,
}

/// 灵动岛内嵌配置弹窗：AI 服务商添加 / 自选股添加 / 预警设置共用。
#[derive(Debug, Clone)]
struct ModalState {
    kind: ModalKind,
    /// 主输入框内容（API Key / 股票代码）
    primary: String,
    /// 价格上限
    high: String,
    /// 价格下限
    low: String,
    /// 涨幅上限（%）
    pct_up: String,
    /// 跌幅下限（%）
    pct_down: String,
    /// 预警弹窗：涨跌幅是否同步应用到全部自选股
    global_pct: bool,
    /// K 线弹窗当前周期
    kline_period: KlinePeriod,
    /// AI 服务商下拉当前选中项
    provider_idx: usize,
    /// AI 服务商下拉滚动偏移
    provider_scroll: usize,
    /// 下拉是否展开
    dropdown_open: bool,
    /// 当前聚焦的输入框
    focus: ModalField,
    caret_epoch: Instant,
    caret_on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalKind {
    AiService,
    StockAdd,
    StockAlert,
    StockDetail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalField {
    Primary,
    High,
    Low,
    PctUp,
    PctDown,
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
        notif: &SystemNotification,
        viewing_notifications: bool,
        avatar: Option<ID2D1Bitmap1>,
    ) -> bool {
        if is_duplicate_notification(self.notif_history, notif) {
            return false;
        }
        let received_unix = if notif.received_unix > 0 {
            notif.received_unix
        } else {
            current_unix_secs()
        };
        let seq_id = *self.next_notif_seq;
        *self.next_notif_seq = self.next_notif_seq.saturating_add(1);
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
        true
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

pub struct DynamicIslandView {
    pub surface: CompositionSurface,
    pub host_w: f32,
    pub pill_rect: D2D_RECT_F,
    pub page_index: usize,
    /// 当前配置下可见的页签（渲染时同步），始终至少含 1 项
    visible_pages: Vec<IslandPage>,
    pub expanded: bool,
    pub is_hidden: bool,
    hover_hide_delay_ms: u32,
    was_hovering_or_edge: bool,
    hide_grace_until: Option<Instant>,
    expand_hide_delay_ms: u32,
    expand_was_hovering: bool,
    expand_grace_until: Option<Instant>,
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
    audio_outputs: Vec<AudioDeviceInfo>,
    output_picker_open: bool,
    output_scroll: usize,
    timer: FocusTimerState,
    alarm_enabled: bool,
    alarm_flash: bool,
    alarm_sound: String,
    alarm_flash_until: Option<Instant>,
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
    memo_store: MemoStore,
    memo_check_epoch: Instant,
    memo_reload_epoch: Instant,
    memo_scroll_spring: Spring,
    memo_max_scroll: f32,
    /// Memo ids currently ticked in the island memo list (multi-select).
    memo_selected: Vec<u64>,
    web_search_focused: bool,
    web_search_query: String,
    recent_web_searches: VecDeque<String>,
    web_search_caret_epoch: Instant,
    web_search_caret_on: bool,
    ai_provider_index: usize,
    /// AI 服务纵向列表滚动偏移（每行一个服务）
    ai_provider_scroll: usize,
    /// 通用配置弹窗（AI 服务 / 自选股 / 预警）状态
    modal: Option<ModalState>,
    /// 自选股缓存（由 main.rs 每帧同步）
    stock_watchlist: Vec<crate::sys::stock::WatchStock>,
    stock_quotes: HashMap<String, crate::sys::stock::StockQuote>,
    stock_updated: String,
    stock_source: &'static str,
    /// 股票页顶部时钟上次重绘的 Unix 秒，用于每秒刷新 HH:MM:SS
    stock_clock_sec: u64,
    stock_scroll: usize,
    /// K 线缓存：(code, period) -> bars
    stock_kline: HashMap<(String, KlinePeriod), Vec<KlineBar>>,
    /// 当日实时分时缓存：code -> intraday
    stock_intraday: HashMap<String, IntradayData>,
    stock_kline_loading: Option<(String, KlinePeriod)>,
    stock_detail_error: Option<String>,
    stock_order_book: OrderBook,
    /// K 线弹窗当前显示根数（滚轮缩放）
    kline_zoom: usize,
    /// 分时图可见分钟跨度（默认 240 = 全交易日，滚轮缩放 30..240）
    intraday_zoom: usize,
    /// 股票行区域，用于右键命中定位（渲染时填充）
    stock_row_rects: Vec<(String, D2D_RECT_F)>,
    wave_phase: f32,
    mouse_pos: Option<(f32, f32)>,
    song_title_hover: Option<(D2D_RECT_F, String)>,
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
    /// 点击刷新后至少显示这么久的“更新中”反馈，避免秒回时用户误以为没反应。
    weather_refresh_until: Option<Instant>,
    weather_search_query: String,
    weather_search_results: Vec<WeatherLocation>,
    weather_search_loading: bool,
    weather_search_error: Option<String>,
    weather_search_selected: usize,
    scrub_drag: Option<ScrubDrag>,
    last_click: Option<(Instant, f32, f32, usize)>,
    music_scroll: usize,
    music_list_rect: Option<D2D_RECT_F>,
    music_track_count: usize,
    weather_search_version: u64,
    weather_search_caret_epoch: Instant,
    weather_search_caret_on: bool,
    art_key: String,
    art_bmp: Option<ID2D1Bitmap1>,
    fmt_title: IDWriteTextFormat,
    fmt_title_lg: IDWriteTextFormat,
    fmt_timer_hero: IDWriteTextFormat,
    fmt_temp_hero: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_sub_bold: IDWriteTextFormat,
    fmt_tiny: IDWriteTextFormat,
    fmt_tiny_right: IDWriteTextFormat,
    fmt_tiny_center: IDWriteTextFormat,
    fmt_stock_clock: IDWriteTextFormat,
    fmt_center: IDWriteTextFormat,
    fmt_right: IDWriteTextFormat,
    fmt_idle_clock: IDWriteTextFormat,
    fmt_idle_center: IDWriteTextFormat,
    fmt_notif_title: IDWriteTextFormat,
    fmt_notif_app: IDWriteTextFormat,
    fmt_notif_body: IDWriteTextFormat,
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
            fmt_temp_hero: gfx.create_text_format(
                37.0,
                FontWeight::SemiBold,
                TextAlign::Right,
                false,
            )?,
            fmt_sub: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_sub_bold: gfx.create_text_format(11.0, FontWeight::Bold, TextAlign::Left, false)?,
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
            fmt_stock_clock: gfx.create_text_format(
                12.0,
                FontWeight::SemiBold,
                TextAlign::Right,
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
            host_w: ISLAND_HOST_W as f32,
            pill_rect: rect_f(
                (ISLAND_HOST_W as f32 - idle_w) * 0.5,
                idle_y,
                idle_w,
                idle_h,
            ),
            page_index: 0,
            visible_pages: IslandPage::ALL.to_vec(),
            expanded: false,
            is_hidden: false,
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
            audio_outputs: Vec::new(),
            output_picker_open: false,
            output_scroll: 0,
            timer: FocusTimerState::new(25),
            alarm_enabled: true,
            alarm_flash: true,
            alarm_sound: "chime".to_string(),
            alarm_flash_until: None,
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
            memo_store: MemoStore::load_default(),
            memo_check_epoch: now,
            memo_reload_epoch: now,
            memo_scroll_spring: Spring::smooth(0.0),
            memo_max_scroll: 0.0,
            memo_selected: Vec::new(),
            web_search_focused: false,
            web_search_query: String::new(),
            recent_web_searches: VecDeque::with_capacity(MAX_RECENT_WEB_SEARCHES),
            web_search_caret_epoch: now,
            web_search_caret_on: true,
            ai_provider_index: 0,
            ai_provider_scroll: 0,
            modal: None,
            stock_watchlist: crate::sys::stock::WatchlistStore::load(),
            stock_quotes: HashMap::new(),
            stock_updated: String::new(),
            stock_source: "eastmoney",
            stock_clock_sec: 0,
            stock_scroll: 0,
            stock_kline: HashMap::new(),
            stock_intraday: HashMap::new(),
            stock_kline_loading: None,
            stock_detail_error: None,
            stock_order_book: OrderBook::default(),
            kline_zoom: 40,
            intraday_zoom: 240,
            stock_row_rects: Vec::new(),
            wave_phase: 0.0,
            mouse_pos: None,
            song_title_hover: None,
            hover_hide_delay_ms: 450,
            was_hovering_or_edge: false,
            hide_grace_until: None,
            expand_hide_delay_ms: 2500,
            expand_was_hovering: false,
            expand_grace_until: None,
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
            weather_refresh_until: None,
            weather_search_query: String::new(),
            weather_search_results: Vec::new(),
            weather_search_loading: false,
            weather_search_error: None,
            weather_search_selected: 0,
            scrub_drag: None,
            last_click: None,
            music_scroll: 0,
            music_list_rect: None,
            music_track_count: 0,
            weather_search_version: u64::MAX,
            weather_search_caret_epoch: now,
            weather_search_caret_on: true,
            art_key: String::new(),
            art_bmp: None,
        })
    }

    pub fn set_update_available(&mut self, available: bool) {
        if self.update_available != available {
            self.update_available = available;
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

    pub fn set_expand_hide_delay_ms(&mut self, ms: u32) {
        self.expand_hide_delay_ms = ms.clamp(0, 8000);
    }

    pub fn set_alarm(&mut self, enabled: bool, flash: bool, sound: &str) {
        self.alarm_enabled = enabled;
        self.alarm_flash = flash;
        self.alarm_sound = sound.to_string();
    }

    /// Whether the completion flash animation is still active this frame.
    pub fn alarm_flashing(&self) -> bool {
        self.alarm_flash
            && self
                .alarm_flash_until
                .is_some_and(|deadline| Instant::now() < deadline)
    }

    /// Collapse the expanded panel and clear transient search/focus state.
    pub fn collapse_expanded(&mut self) {
        self.expanded = false;
        self.auto_expanded_for_drag = false;
        self.expand_grace_until = None;
        self.expand_was_hovering = false;
        self.memo_selected.clear();
        self.close_weather_search();
        self.close_web_search();
        self.web_search_focused = false;
    }

    pub fn reconcile_live_cursor(&mut self, cursor_dip: Option<(f32, f32)>) -> bool {
        let drag_active = self.is_drag_active();
        reconcile_cursor_pos(&mut self.mouse_pos, drag_active, self.pill_rect, cursor_dip)
    }

    pub fn current_page(&self) -> IslandPage {
        IslandPage::ALL[self.page_index % IslandPage::ALL.len()]
    }

    /// 当前页在可见页签序列中的位置（用于镜头动画定位）。
    fn visible_pos_of(&self, page: IslandPage) -> usize {
        self.visible_pages
            .iter()
            .position(|&p| p == page)
            .unwrap_or(0)
    }

    /// 右键是否落在播放列表区域内(列表为空时 rect 仍有效,便于空列表也能导入)。
    pub fn music_list_hit(&self, x: f32, y: f32) -> bool {
        self.music_list_rect
            .is_some_and(|r| point_in_rect(x, y, r))
    }

    /// 右键命中股票行，返回对应股票代码（后绘制的优先命中）。
    pub fn stock_row_code_at(&self, x: f32, y: f32) -> Option<String> {
        self.stock_row_rects
            .iter()
            .rev()
            .find(|(_, r)| point_in_rect(x, y, *r))
            .map(|(code, _)| code.clone())
    }

    /// AI 页只展示已配置的服务商；为空时列表为空。
    fn configured_ai_providers(&self) -> Vec<AiProvider> {
        AiAccountStore::configured_providers()
    }

    fn active_ai_provider(&self) -> AiProvider {
        let configured = self.configured_ai_providers();
        if configured.is_empty() {
            AiProvider::ALL[self.ai_provider_index % AiProvider::ALL.len()]
        } else {
            configured[self.ai_provider_index % configured.len()]
        }
    }

    // ---- 配置弹窗 ----
    pub fn is_modal_open(&self) -> bool {
        self.modal.is_some()
    }

    pub fn open_ai_config(&mut self) {
        let configured = self.configured_ai_providers();
        let idx = configured
            .first()
            .and_then(|p| AiProvider::ALL.iter().position(|x| x == p))
            .unwrap_or(0);
        self.modal = Some(ModalState {
            kind: ModalKind::AiService,
            primary: String::new(),
            high: String::new(),
            low: String::new(),
            pct_up: String::new(),
            pct_down: String::new(),
            global_pct: false,
            kline_period: KlinePeriod::Day,
            provider_idx: idx,
            provider_scroll: 0,
            dropdown_open: false,
            focus: ModalField::Primary,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn open_stock_add(&mut self) {
        self.modal = Some(ModalState {
            kind: ModalKind::StockAdd,
            primary: String::new(),
            high: String::new(),
            low: String::new(),
            pct_up: String::new(),
            pct_down: String::new(),
            global_pct: false,
            kline_period: KlinePeriod::Day,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            focus: ModalField::Primary,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_stock_alert(
        &mut self,
        code: &str,
        high: Option<f32>,
        low: Option<f32>,
        pct_up: Option<f32>,
        pct_down: Option<f32>,
    ) {
        self.modal = Some(ModalState {
            kind: ModalKind::StockAlert,
            primary: code.to_string(),
            high: high.map(|v| format!("{v:.2}")).unwrap_or_default(),
            low: low.map(|v| format!("{v:.2}")).unwrap_or_default(),
            pct_up: pct_up.map(|v| format!("{v:.2}")).unwrap_or_default(),
            pct_down: pct_down.map(|v| format!("{v:.2}")).unwrap_or_default(),
            global_pct: false,
            kline_period: KlinePeriod::Day,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            focus: ModalField::High,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn open_stock_detail(&mut self, code: &str) {
        self.modal = Some(ModalState {
            kind: ModalKind::StockDetail,
            primary: code.to_string(),
            high: String::new(),
            low: String::new(),
            pct_up: String::new(),
            pct_down: String::new(),
            global_pct: false,
            kline_period: KlinePeriod::Intraday,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            focus: ModalField::Primary,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn set_kline_loading(&mut self, code: String, period: KlinePeriod) {
        self.stock_kline_loading = Some((code, period));
        self.render_dirty = true;
    }

    pub fn sync_stock_detail(&mut self, data: StockDetailData) {
        let key = (data.code.clone(), data.period);
        self.stock_kline_loading = None;
        self.stock_detail_error = data.error;
        self.stock_order_book = data.order_book;
        if data.period == KlinePeriod::Intraday {
            let mut intraday = data.intraday;
            merge_live_intraday(&mut intraday, &data.code, &self.stock_quotes);
            self.stock_intraday.insert(data.code.clone(), intraday);
        } else {
            let mut bars = data.bars;
            merge_live_bar(&mut bars, &data.code, data.period, &self.stock_quotes);
            self.stock_kline.insert(key, bars);
        }
        self.render_dirty = true;
    }

    /// K 线弹窗内切换上/下一只自选股，不关闭弹窗。
    fn stock_detail_switch(&mut self, step: isize) -> Option<IslandAction> {
        let cur = self.modal.as_ref()?.primary.clone();
        let n = self.stock_watchlist.len();
        if n <= 1 {
            return None;
        }
        let pos = self.stock_watchlist.iter().position(|s| s.code == cur)? as isize;
        let next = (pos + step).rem_euclid(n as isize) as usize;
        let code = self.stock_watchlist[next].code.clone();
        self.open_stock_detail(&code);
        self.set_kline_loading(code.clone(), KlinePeriod::Intraday);
        Some(IslandAction::StockDetailDialog(code))
    }

    pub fn close_modal(&mut self) {
        if self.modal.take().is_some() {
            self.hits_dirty = true;
            self.render_dirty = true;
        }
    }

    fn modal_focus(&mut self, field: ModalField) {
        if let Some(m) = self.modal.as_mut() {
            m.focus = field;
            m.caret_epoch = Instant::now();
            m.caret_on = true;
        }
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    /// 弹窗输入字符。返回 Some(action) 表示确认/取消。
    fn modal_on_char(&mut self, ch: char) -> Option<IslandAction> {
        let Some(m) = self.modal.as_mut() else {
            return None;
        };
        if m.kind == ModalKind::StockDetail {
            if matches!(ch, '\r' | '\n' | '\x1b') {
                self.modal = None;
                self.render_dirty = true;
            }
            return None;
        }
        match ch {
            '\r' | '\n' => return self.modal_confirm(),
            '\x1b' => {
                self.modal = None;
                self.render_dirty = true;
                return None;
            }
            '\t' => {
                let next = match m.focus {
                    ModalField::Primary => {
                        if m.kind == ModalKind::StockAlert { ModalField::High } else { ModalField::Primary }
                    }
                    ModalField::High => ModalField::Low,
                    ModalField::Low => ModalField::PctUp,
                    ModalField::PctUp => ModalField::PctDown,
                    ModalField::PctDown => ModalField::High,
                };
                m.focus = next;
                m.caret_epoch = Instant::now();
                self.render_dirty = true;
                return None;
            }
            '\x08' => {
                let target = match m.focus {
                    ModalField::Primary => &mut m.primary,
                    ModalField::High => &mut m.high,
                    ModalField::Low => &mut m.low,
                    ModalField::PctUp => &mut m.pct_up,
                    ModalField::PctDown => &mut m.pct_down,
                };
                target.pop();
                m.caret_epoch = Instant::now();
                self.render_dirty = true;
                return None;
            }
            c if !c.is_control() => {
                if m.kind == ModalKind::StockAlert && m.focus != ModalField::Primary {
                    let target = match m.focus {
                        ModalField::High => &mut m.high,
                        ModalField::Low => &mut m.low,
                        ModalField::PctUp => &mut m.pct_up,
                        ModalField::PctDown => &mut m.pct_down,
                        ModalField::Primary => unreachable!(),
                    };
                    if c.is_ascii_digit() || c == '.' || c == '-' {
                        if target.len() < 12 {
                            target.push(c);
                        }
                    }
                } else if m.primary.len() < if m.kind == ModalKind::StockAdd { 600 } else { 200 } {
                    m.primary.push(c);
                }
                m.caret_epoch = Instant::now();
                self.render_dirty = true;
            }
            _ => {}
        }
        None
    }

    fn modal_confirm(&mut self) -> Option<IslandAction> {
        let m = self.modal.as_ref()?;
        match m.kind {
            ModalKind::AiService => {
                let prov = AiProvider::ALL[m.provider_idx % AiProvider::ALL.len()];
                let key = m.primary.trim().to_string();
                if key.is_empty() {
                    return None;
                }
                self.modal = None;
                self.render_dirty = true;
                Some(IslandAction::SaveAiService(prov, key))
            }
            ModalKind::StockAdd => {
                let code = m.primary.trim().to_string();
                if code.is_empty() {
                    return None;
                }
                self.modal = None;
                self.render_dirty = true;
                Some(IslandAction::StockAdd(code))
            }
            ModalKind::StockDetail => {
                self.modal = None;
                self.render_dirty = true;
                None
            }
            ModalKind::StockAlert => {
                let code = m.primary.clone();
                let parse = |s: &str| -> Option<f32> {
                    let t = s.trim();
                    if t.is_empty() { None } else { t.parse::<f32>().ok() }
                };
                let high = parse(&m.high);
                let low = parse(&m.low);
                let pct_up = parse(&m.pct_up);
                let pct_down = parse(&m.pct_down);
                let global_pct = m.global_pct;
                if high.is_none() && low.is_none() && pct_up.is_none() && pct_down.is_none() {
                    return None;
                }
                self.modal = None;
                self.render_dirty = true;
                Some(IslandAction::StockSetAlert(code, high, low, pct_up, pct_down, global_pct))
            }
        }
    }

    /// 主循环同步自选股与行情快照（版本变化时调用）。
    pub fn sync_stocks(
        &mut self,
        watchlist: Vec<crate::sys::stock::WatchStock>,
        quotes: HashMap<String, crate::sys::stock::StockQuote>,
        updated: String,
        source: &'static str,
    ) {
        self.stock_watchlist = watchlist;
        self.stock_quotes = quotes;
        self.stock_updated = updated;
        self.stock_source = source;
        // 每 30 秒行情刷新时同步更新已缓存 K 线的当日实时蜡烛与分时走势
        let keys: Vec<(String, KlinePeriod)> = self.stock_kline.keys().cloned().collect();
        for (code, period) in keys {
            if let Some(bars) = self.stock_kline.get_mut(&(code.clone(), period)) {
                merge_live_bar(bars, &code, period, &self.stock_quotes);
            }
        }
        let intraday_codes: Vec<String> = self.stock_intraday.keys().cloned().collect();
        for code in intraday_codes {
            if let Some(data) = self.stock_intraday.get_mut(&code) {
                merge_live_intraday(data, &code, &self.stock_quotes);
            }
        }
        let max_scroll = self.stock_watchlist.len().saturating_sub(STOCK_VISIBLE_ROWS);
        if self.stock_scroll > max_scroll {
            self.stock_scroll = max_scroll;
        }
        self.render_dirty = true;
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        self.mouse_pos = pos;
        if pos.is_none() {
            self.song_title_hover = None;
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
                tr!("Timer Complete").into(),
                tr!("Focus session finished").into(),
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
        self.close_output_picker();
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

    pub fn post_color_hud(&mut self, r: u8, g: u8, b: u8, hex: &str, copied: bool) {
        self.post_hud_toast(build_color_toast(r, g, b, hex, copied, Instant::now()));
    }

    pub fn post_snip_hud(&mut self, width: u32, height: u32, copied: bool) {
        self.post_hud_toast(build_snip_toast(width, height, copied, Instant::now()));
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

    pub fn post_ocr_hud(&mut self, word_count: usize, preview: &str, copied: bool) {
        self.post_hud_toast(build_ocr_toast(word_count, preview, copied, Instant::now()));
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
    pub fn record_notification(&mut self, gfx: &GfxContext, notif: &SystemNotification) {
        if is_duplicate_notification(&self.notif_history, notif) {
            return;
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
            self.expanded && self.current_page() == IslandPage::Memo;
        if self
            .notif_feed()
            .record_notification(notif, viewing_notifications, avatar)
        {
            self.render_dirty = true;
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

    /// Number of pending memos; used for the Memo tab badge and idle pill dot.
    pub fn pending_memo_count(&self) -> usize {
        self.memo_store.pending_count()
    }

    pub fn memos(&self) -> &[Memo] {
        self.memo_store.memos()
    }

    /// Reload memos from disk and raise toasts for any that are due.
    /// Returns true when a toast was posted (so the caller can redraw).
    /// Reload memos immediately after an edit/create/delete in another window
    /// (calendar popup or memo dialogs) instead of waiting for the periodic refresh.
    pub fn refresh_memos_from_disk(&mut self) {
        self.memo_store = MemoStore::load_default();
        prune_memo_selection(&mut self.memo_selected, self.memo_store.memos());
        self.memo_reload_epoch = Instant::now();
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn poll_memo_reminders(&mut self) -> bool {
        let now = Instant::now();
        if now.duration_since(self.memo_check_epoch) < Duration::from_secs(5) {
            return false;
        }
        self.memo_check_epoch = now;
        self.memo_store = MemoStore::load_default();
        prune_memo_selection(&mut self.memo_selected, self.memo_store.memos());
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

    fn post_reminder_toast(&mut self, memo: &Memo) -> bool {
        let mut subtitle = memo.text.clone();
        if memo.has_reminder() {
            let repeat = if memo.repeat == RepeatMode::Daily {
                tr!("Daily")
            } else {
                tr!("Once")
            };
            subtitle.push_str(&format!(" · {} · {}", memo.time_label(), repeat));
        }
        self.post_toast(tr!("Memo reminder").into(), subtitle, 6000);
        true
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

    /// 天气刷新按钮的即时视觉反馈：至少保持 1.2 秒“更新中”状态。
    pub fn notify_weather_refresh(&mut self) {
        self.weather_refresh_until = Some(Instant::now() + Duration::from_millis(1200));
        self.render_dirty = true;
    }

    pub fn move_page(&mut self, delta: isize) {
        let n = self.visible_pages.len().max(1);
        let cur = self.visible_pos_of(self.current_page()) as isize;
        let next_pos = (cur + delta).rem_euclid(n as isize) as usize;
        let page = self.visible_pages[next_pos % n];
        self.select_page(page_index_of(page));
    }

    pub fn select_page(&mut self, idx: usize) {
        let next = idx % IslandPage::ALL.len();
        if next != self.page_index {
            self.page_index = next;
            let page = IslandPage::ALL[next];
            self.tab_lens_slot.target = self.visible_pos_of(page) as f32;
            if next != page_index_of(IslandPage::Memo) {
                self.memo_selected.clear();
            }
            let page = self.current_page();
            if page != IslandPage::Weather {
                self.close_weather_search();
            }
            if page != IslandPage::Media {
                self.close_output_picker();
            }
            if page == IslandPage::Search && self.expanded {
                self.focus_web_search();
            } else {
                self.web_search_focused = false;
            }
            if page == IslandPage::Memo && self.expanded {
                self.mark_all_notifications_read();
            }
            self.hits.clear();
            self.hits_dirty = true;
            self.render_dirty = true;
        } else if self.current_page() == IslandPage::Memo && self.expanded {
            self.mark_all_notifications_read();
        }
    }

    pub fn is_weather_search_open(&self) -> bool {
        self.weather_search_open
    }

    fn is_web_search_active(&self) -> bool {
        self.expanded && self.current_page() == IslandPage::Search && self.web_search_focused
    }

    /// Returns `true` when either the inline Weather city search OR the Instant Web Search
    /// tab is actively accepting keyboard input.
    pub fn is_keyboard_input_active(&self) -> bool {
        self.modal.is_some()
            || is_keyboard_input_active_state(
                self.weather_search_open,
                self.expanded,
                self.current_page(),
                self.web_search_focused,
            )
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
        if self.modal.is_some() {
            return self.modal_on_char(ch);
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
        }
        None
    }

    pub fn on_key_down(&mut self, vk: u32) -> Option<IslandAction> {
        if let Some(m) = self.modal.as_ref() {
            if m.kind == ModalKind::StockDetail {
                // K 线弹窗仅右上角 × 可关闭，方向键在弹窗内切换自选股
                if vk == VK_LEFT || vk == VK_RIGHT {
                    let step: isize = if vk == VK_LEFT { -1 } else { 1 };
                    return self.stock_detail_switch(step);
                }
                return None;
            }
            if vk == VK_ESCAPE {
                self.close_modal();
                return None;
            }
            if vk == VK_RETURN {
                return self.modal_confirm();
            }
            return None;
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

        None
    }

    /// 将剪贴板文本粘贴到当前活跃输入框（AI Key / 自选股 / 预警 / 搜索）。
    pub fn on_paste(&mut self, text: &str) -> bool {
        let clean: String = text
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        if clean.is_empty() {
            return false;
        }
        if self.modal.is_some() {
            let Some(m) = self.modal.as_mut() else { return false };
            if m.kind == ModalKind::StockDetail {
                return false;
            }
            let is_numeric = m.kind == ModalKind::StockAlert && m.focus != ModalField::Primary;
            let replace_all = m.kind == ModalKind::AiService && m.focus == ModalField::Primary;
            let target = match m.focus {
                ModalField::Primary => &mut m.primary,
                ModalField::High => &mut m.high,
                ModalField::Low => &mut m.low,
                ModalField::PctUp => &mut m.pct_up,
                ModalField::PctDown => &mut m.pct_down,
            };
            let limit = if is_numeric {
                12
            } else if m.kind == ModalKind::StockAdd {
                600
            } else {
                200
            };
            let before = target.to_string();
            if replace_all {
                target.clear();
            }
            for c in clean.chars() {
                if target.len() >= limit {
                    break;
                }
                if !is_numeric || c.is_ascii_digit() || c == '.' || c == '-' {
                    target.push(c);
                }
            }
            if *target == before {
                return false;
            }
            m.caret_epoch = Instant::now();
            m.caret_on = true;
            self.render_dirty = true;
            return true;
        }
        if self.current_page() == IslandPage::Weather && self.weather_search_open {
            for c in clean.chars() {
                let _ = self.on_char(c);
            }
            return true;
        }
        if self.expanded && self.current_page() == IslandPage::Search {
            if !self.web_search_focused {
                self.web_search_focused = true;
            }
            for c in clean.chars() {
                let _ = self.on_char(c);
            }
            return true;
        }
        false
    }

    /// Handles mouse wheel scrolling inside Notifications and Shelf when scrollable;
    /// otherwise switches Dynamic Island pages cleanly. Returns `true` when state changed.
    fn music_list_max_start(&self) -> Option<usize> {
        let visible = 3;
        if self.music_track_count > visible {
            Some(self.music_track_count.saturating_sub(visible))
        } else {
            Some(0)
        }
    }

    pub fn on_wheel(&mut self, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let step_dir: isize = if delta > 0 { -1 } else { 1 };
        if let Some(m) = self.modal.as_mut() {
            if m.kind == ModalKind::AiService && m.dropdown_open {
                let max_scroll = AiProvider::ALL.len().saturating_sub(AI_DROPDOWN_VISIBLE);
                let next = (m.provider_scroll as isize + step_dir).clamp(0, max_scroll as isize) as usize;
                if next != m.provider_scroll {
                    m.provider_scroll = next;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                return true;
            }
            if m.kind == ModalKind::StockDetail {
                let factor = if delta > 0 { 0.85 } else { 1.18 };
                if m.kline_period == KlinePeriod::Intraday {
                    let next = ((self.intraday_zoom as f32) * factor)
                        .round()
                        .clamp(30.0, 240.0) as usize;
                    if next != self.intraday_zoom {
                        self.intraday_zoom = next;
                        self.render_dirty = true;
                    }
                } else {
                    let next = ((self.kline_zoom as f32) * factor)
                        .round()
                        .clamp(KLINE_ZOOM_MIN as f32, KLINE_ZOOM_MAX as f32) as usize;
                    if next != self.kline_zoom {
                        self.kline_zoom = next;
                        self.render_dirty = true;
                    }
                }
                return true;
            }
            return false;
        }
        let over_upper_tabs = self.mouse_pos.is_some_and(|(_, my)| {
            my >= self.pill_rect.top && my <= self.pill_rect.top + CONTENT_TOP_OFFSET - 2.0
        });

        if self.expanded && self.toast.is_none() && !over_upper_tabs {
            match self.current_page() {
                IslandPage::Ai => {
                    let visible = ai_chip_visible_count(EXPANDED_W - 32.0);
                    let max_scroll = self.configured_ai_providers().len().saturating_sub(visible);
                    let next = (self.ai_provider_scroll as isize + step_dir)
                        .clamp(0, max_scroll as isize) as usize;
                    if next != self.ai_provider_scroll {
                        self.ai_provider_scroll = next;
                        self.hits_dirty = true;
                        self.render_dirty = true;
                    }
                    return true;
                }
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
                IslandPage::Memo if self.memo_max_scroll > 0.5 => {
                    let next = (self.memo_scroll_spring.target + (step_dir as f32) * 48.0)
                        .clamp(0.0, self.memo_max_scroll);
                    self.memo_scroll_spring.target = next;
                    self.render_dirty = true;
                    return true;
                }
                IslandPage::Shelf if self.shelf_len > SHELF_VISIBLE_ROWS => {
                    self.scroll_shelf(step_dir);
                    self.render_dirty = true;
                    return true;
                }
                IslandPage::Stock => {
                    let max_scroll = self.stock_watchlist.len().saturating_sub(STOCK_VISIBLE_ROWS);
                    if max_scroll > 0 {
                        let next = (self.stock_scroll as isize + step_dir)
                            .clamp(0, max_scroll as isize) as usize;
                        if next != self.stock_scroll {
                            self.stock_scroll = next;
                            self.hits_dirty = true;
                            self.render_dirty = true;
                            return true;
                        }
                    }
                    return false;
                }
                _ => {}
            }
        }

        self.move_page(step_dir);
        self.render_dirty = true;
        true
    }

    pub fn select_shelf_page(&mut self) {
        self.select_page(IslandPage::SHELF_INDEX);
    }

    /// Expands the Dynamic Island directly to the specified `IslandPage`.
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

    /// Expands the Dynamic Island directly to the Media tab.
    pub fn expand_to_media(&mut self) {
        self.open_to_page(IslandPage::Media);
    }

    /// Expands the Dynamic Island directly to the Weather tab.
    pub fn expand_to_weather(&mut self) {
        self.open_to_page(IslandPage::Weather);
    }

    /// Expands the Dynamic Island directly to the AI tab.
    pub fn expand_to_ai(&mut self) {
        self.open_to_page(IslandPage::Ai);
    }

    /// Expands the Dynamic Island directly to the Shelf tab.
    pub fn expand_to_shelf(&mut self) {
        self.open_to_page(IslandPage::Shelf);
    }

    /// Expands the Dynamic Island directly to the Timer tab.
    pub fn expand_to_timer(&mut self) {
        self.open_to_page(IslandPage::Timer);
    }

    /// Expands the Dynamic Island directly to the Stock tab.
    pub fn expand_to_stock(&mut self) {
        self.open_to_page(IslandPage::Stock);
    }

    /// Returns `(running, formatted_mmss, remaining_fraction)` for the Focus Timer.
    pub fn timer_status_snapshot(&self) -> (bool, String, f32) {
        let rem = self.timer.remaining_at(Instant::now());
        let frac = (rem as f32 / self.timer.total_secs.max(1) as f32).clamp(0.0, 1.0);
        (self.timer.running, format_mmss(rem), frac)
    }

    pub fn expand_to_shelf_for_drag(&mut self) {
        self.drag_in_progress = true;
        self.dismiss_toast();
        self.close_weather_search();
        self.close_web_search();
        self.close_output_picker();
        if self.expanded && self.current_page() == IslandPage::Media {
            self.auto_expanded_for_drag = true;
            self.hits.clear();
            self.hits_dirty = true;
            return;
        }
        if apply_drag_enter(
            &mut self.expanded,
            &mut self.page_index,
            &mut self.auto_expanded_for_drag,
        ) {
            self.tab_lens_slot.target = self.visible_pos_of(self.current_page()) as f32;
            self.hits.clear();
            self.hits_dirty = true;
        }
    }

    pub fn collapse_after_drag_leave_if_auto(&mut self) {
        self.drag_in_progress = false;
        if apply_drag_leave(&mut self.expanded, &mut self.auto_expanded_for_drag) {
            self.close_weather_search();
            self.close_web_search();
            self.close_output_picker();
            self.hits.clear();
            self.hits_dirty = true;
        }
    }

    pub fn clear_drag_hover(&mut self) {
        self.auto_expanded_for_drag = false;
        self.drag_in_progress = false;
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

        for item in shelf.items().iter().take(MAX_SHELF_ITEMS) {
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

    pub fn release_mouse(&mut self) {
        self.scrub_drag = None;
    }

    pub fn active_scrub_action(&self) -> Option<IslandAction> {
        let (mx, my) = self.mouse_pos?;
        let drag = self.scrub_drag?;
        let target = match drag {
            ScrubDrag::Seek => HitTarget::ScrubSeek,
            ScrubDrag::Volume => HitTarget::ScrubVolume,
        };
        let rect = self
            .hits
            .iter()
            .find(|h| h.target == target)
            .map(|h| h.rect)?;
        let frac = ((mx - rect.left) / (rect.right - rect.left).max(1.0)).clamp(0.0, 1.0);
        let _ = my;
        Some(match drag {
            ScrubDrag::Seek => IslandAction::MediaSeek(frac as f64),
            ScrubDrag::Volume => IslandAction::SetVolume(frac),
        })
    }

    /// Resolve the interactive target under (x, y) without running any action.
    fn peek_hit_target(&self, x: f32, y: f32) -> Option<HitTarget> {
        resolve_island_click(
            x,
            y,
            self.expanded,
            self.toast.is_some(),
            self.hits_dirty,
            self.pill_rect,
            &self.hits,
        )
    }

    /// Mouse-down handling. Only media sliders start scrubbing immediately;
    /// every click action is deferred to `handle_click` on mouse-up so it runs
    /// exactly once and state-dependent buttons (weather search toggle, city
    /// rows, auto-location) never get invalidated between press and release.
    ///
    /// Returns `(landed_on_interactive_target, immediate_scrub_action)`.
    pub fn on_pointer_down(&mut self, x: f32, y: f32) -> (bool, Option<IslandAction>) {
        let Some(target) = self.peek_hit_target(x, y) else {
            return (false, None);
        };
        match target {
            HitTarget::ScrubSeek => {
                self.scrub_drag = Some(ScrubDrag::Seek);
                let rect = self
                    .hits
                    .iter()
                    .find(|h| h.target == HitTarget::ScrubSeek)
                    .map(|h| h.rect)
                    .unwrap_or_default();
                let frac = ((x - rect.left) / (rect.right - rect.left).max(1.0)).clamp(0.0, 1.0);
                (true, Some(IslandAction::MediaSeek(frac as f64)))
            }
            HitTarget::ScrubVolume => {
                self.scrub_drag = Some(ScrubDrag::Volume);
                let rect = self
                    .hits
                    .iter()
                    .find(|h| h.target == HitTarget::ScrubVolume)
                    .map(|h| h.rect)
                    .unwrap_or_default();
                let frac = ((x - rect.left) / (rect.right - rect.left).max(1.0)).clamp(0.0, 1.0);
                (true, Some(IslandAction::SetVolume(frac)))
            }
            _ => (true, None),
        }
    }

    pub fn handle_click(&mut self, x: f32, y: f32) -> Option<IslandAction> {
        let target = self.peek_hit_target(x, y)?;
        // 配置弹窗控件优先处理
        match target {
            HitTarget::ModalCancel => {
                self.close_modal();
                return None;
            }
            HitTarget::ModalConfirm => {
                return self.modal_confirm();
            }
            HitTarget::ModalProvider(idx) => {
                if let Some(m) = self.modal.as_mut() {
                    m.provider_idx = idx % AiProvider::ALL.len();
                    m.dropdown_open = false;
                    m.focus = ModalField::Primary;
                    m.caret_epoch = Instant::now();
                }
                self.hits_dirty = true;
                self.render_dirty = true;
                return None;
            }
            HitTarget::ModalDropdownToggle => {
                if let Some(m) = self.modal.as_mut() {
                    m.dropdown_open = !m.dropdown_open;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
                self.render_dirty = true;
                return None;
            }
            HitTarget::ModalKeyField => {
                if let Some(m) = self.modal.as_mut() {
                    m.dropdown_open = false;
                }
                self.hits_dirty = true;
                self.modal_focus(ModalField::Primary);
                return None;
            }
            HitTarget::ModalHighField => {
                self.modal_focus(ModalField::High);
                return None;
            }
            HitTarget::ModalLowField => {
                self.modal_focus(ModalField::Low);
                return None;
            }
            HitTarget::ModalPctUpField => {
                self.modal_focus(ModalField::PctUp);
                return None;
            }
            HitTarget::ModalPctDownField => {
                self.modal_focus(ModalField::PctDown);
                return None;
            }
            HitTarget::ModalGlobalToggle => {
                if let Some(m) = self.modal.as_mut() {
                    m.global_pct = !m.global_pct;
                }
                self.render_dirty = true;
                return None;
            }
            HitTarget::ModalKlinePeriod(idx) => {
                let period = KlinePeriod::ALL[idx % KlinePeriod::ALL.len()];
                let code = self.modal.as_ref().map(|m| m.primary.clone());
                if let Some(m) = self.modal.as_mut() {
                    m.kline_period = period;
                }
                if let Some(ref c) = code {
                    self.set_kline_loading(c.clone(), period);
                }
                self.hits_dirty = true;
                self.render_dirty = true;
                return code.map(|c| IslandAction::StockKlinePeriod(c, period));
            }
            HitTarget::ModalKlineRetry => {
                let Some(m) = self.modal.clone() else { return None };
                if m.kind == ModalKind::StockDetail {
                    self.set_kline_loading(m.primary.clone(), m.kline_period);
                    self.hits_dirty = true;
                    return Some(IslandAction::StockKlinePeriod(m.primary, m.kline_period));
                }
                return None;
            }
            HitTarget::ModalKlinePrevStock => {
                return self.stock_detail_switch(-1);
            }
            HitTarget::ModalKlineNextStock => {
                return self.stock_detail_switch(1);
            }
            _ => {}
        }
        match target {
            HitTarget::DismissNotifHistory(seq_id) => {
                self.notif_history.retain(|e| e.seq_id != seq_id);
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::ClearNotifHistory => {
                self.clear_notifications();
                None
            }
            HitTarget::SelectMemo(id) => {
                toggle_memo_selection(&mut self.memo_selected, id);
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::DeleteMemo(id) => {
                let _ = self.memo_store.delete(id);
                self.memo_selected.retain(|x| *x != id);
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::DeleteSelectedMemos => {
                let ids = std::mem::take(&mut self.memo_selected);
                for id in ids {
                    let _ = self.memo_store.delete(id);
                }
                self.memo_scroll_spring.snap(0.0);
                self.memo_max_scroll = 0.0;
                self.hits_dirty = true;
                self.render_dirty = true;
                None
            }
            HitTarget::SelectAiProvider(idx) => {
                self.ai_provider_index = idx % AiProvider::ALL.len().max(1);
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
            HitTarget::External(IslandAction::MediaSelectTrack(idx)) => {
                let now = Instant::now();
                let is_double = self
                    .last_click
                    .map(|(t, px, py, pidx)| {
                        t.elapsed() < Duration::from_millis(320)
                            && (px - x).abs() < 8.0
                            && (py - y).abs() < 8.0
                            && pidx == idx
                    })
                    .unwrap_or(false);
                self.last_click = Some((now, x, y, idx));
                if is_double {
                    Some(IslandAction::MediaSelectTrack(idx))
                } else {
                    None
                }
            }
            HitTarget::ScrubSeek => {
                self.scrub_drag = Some(ScrubDrag::Seek);
                let rect = self
                    .hits
                    .iter()
                    .find(|h| h.target == HitTarget::ScrubSeek)
                    .map(|h| h.rect)
                    .unwrap_or_default();
                let frac = ((x - rect.left) / (rect.right - rect.left).max(1.0)).clamp(0.0, 1.0);
                Some(IslandAction::MediaSeek(frac as f64))
            }
            HitTarget::ScrubVolume => {
                self.scrub_drag = Some(ScrubDrag::Volume);
                let rect = self
                    .hits
                    .iter()
                    .find(|h| h.target == HitTarget::ScrubVolume)
                    .map(|h| h.rect)
                    .unwrap_or_default();
                let frac = ((x - rect.left) / (rect.right - rect.left).max(1.0)).clamp(0.0, 1.0);
                Some(IslandAction::SetVolume(frac))
            }
            HitTarget::External(action) => {
                match action {
                    IslandAction::DismissToast => {
                        self.dismiss_toast();
                    }
                    IslandAction::TriggerAppUpdate => {
                        self.dismiss_toast();
                        self.render_dirty = true;
                    }
                    IslandAction::OpenAppSettings => {
                        self.expanded = false;
                        self.close_weather_search();
                        self.close_web_search();
                        self.close_output_picker();
                        self.hits.clear();
                        self.hits_dirty = true;
                        self.render_dirty = true;
                    }
                    IslandAction::OpenCalendar => {
                        // Keep the island expanded: the calendar popup opens as a
                        // separate window anchored just below the island. Collapsing
                        // here produced a visible "jitter" with no apparent result.
                        self.close_weather_search();
                        self.close_web_search();
                        self.close_output_picker();
                        self.hits.clear();
                        self.hits_dirty = true;
                        self.render_dirty = true;
                    }
                    IslandAction::SelectPage(idx) => {
                        let was_web_focused = self.is_web_search_active();
                        self.select_page(idx);
                        let now_web_focused = self.is_web_search_active();
                        if now_web_focused && !was_web_focused {
                            return Some(IslandAction::WebSearchFocusChanged(true));
                        }
                        if was_web_focused && !now_web_focused {
                            return Some(IslandAction::WebSearchFocusChanged(false));
                        }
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
                        self.close_output_picker();
                    }
                    IslandAction::ToggleExpand if !self.expanded => {
                        if self.current_page() == IslandPage::Memo {
                            self.mark_all_notifications_read();
                        } else if self.current_page() == IslandPage::Search {
                            self.focus_web_search();
                        }
                    }
                    _ => {}
                }
                Some(action)
            }
            // 弹窗控件已在上面的前置 match 中处理，此处兜底。
            _ => None,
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
        if self.expanded {
            let h = expanded_height_for_page(
                self.current_page(),
                self.output_picker_open,
                self.audio_outputs.len(),
            );
            return (EXPANDED_W, h, TOP_MARGIN);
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
                media.has_session,
                self.show_idle_media,
                self.show_idle_weather,
            )
    }

    fn compact_mode_is_timer_pill(&self, media: &MediaSnapshot) -> bool {
        let page = self.current_page();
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
                media.has_session,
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
                tr!("Timer Complete").into(),
                tr!("Focus session finished").into(),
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
        // Keep redrawing while the refresh feedback is visible, then clear it.
        if let Some(until) = self.weather_refresh_until {
            animating = true;
            if now >= until {
                self.weather_refresh_until = None;
                self.render_dirty = true;
            }
        }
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

        // Sync Smart Auto-Hide with the bottom Dock (with configurable hover-leave grace delay)
        let hovering_or_edge = self.mouse_pos.is_some() || cursor_at_top_edge;
        let want_hide = resolve_island_auto_hide(
            dock_hidden,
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

        // Expanded panel: collapse shortly after the mouse leaves, unless a toast,
        // active search, weather search or an in-progress drag keeps it open.
        let keep_expanded = self.mouse_pos.is_some()
            || self.toast.is_some()
            || self.web_search_focused
            || self.is_weather_search_open()
            || self.modal.is_some()
            || self.is_drag_active();
        if self.expanded {
            if keep_expanded {
                self.expand_was_hovering = true;
                self.expand_grace_until = None;
            } else if self.expand_was_hovering {
                self.expand_was_hovering = false;
                if self.expand_hide_delay_ms > 0 {
                    self.expand_grace_until =
                        Some(now + Duration::from_millis(self.expand_hide_delay_ms as u64));
                } else {
                    self.collapse_expanded();
                    animating = true;
                }
            } else if let Some(deadline) = self.expand_grace_until {
                if self.expand_hide_delay_ms == 0 || now >= deadline {
                    self.collapse_expanded();
                    animating = true;
                }
            }
        } else {
            self.expand_grace_until = None;
            self.expand_was_hovering = false;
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
        self.tab_lens_slot.target = self.visible_pos_of(self.current_page()) as f32;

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
        if !self.expanded || self.current_page() != IslandPage::Weather || self.toast.is_some() {
            self.close_weather_search();
        }
        if !self.expanded || self.current_page() != IslandPage::Search || self.toast.is_some() {
            self.web_search_focused = false;
        }
        if !self.expanded || self.current_page() != IslandPage::Media || self.toast.is_some() {
            self.close_output_picker();
        }
        if self.expanded && self.current_page() == IslandPage::Memo && self.toast.is_none()
        {
            self.mark_all_notifications_read();
        }

        // Smooth 5-bar waveform ticks at ~18fps when playing on Media page
        let mut wave_active = false;
        if self.hide_spring.value < 0.98
            && media.is_playing
            && self.current_page() == IslandPage::Media
            && (self.expanded || self.show_idle_media)
            && self.toast.is_none()
        {
            self.wave_phase += dt * 7.2;
            wave_active = true;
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

        // 股票页顶部时钟精确到秒：每秒触发一次重绘
        if self.expanded && self.current_page() == IslandPage::Stock {
            let now_sec = current_unix_secs();
            if now_sec != self.stock_clock_sec {
                self.stock_clock_sec = now_sec;
                self.render_dirty = true;
            }
        }

        let dirty = std::mem::take(&mut self.render_dirty);
        (animating, wave_active, timer_redraw || caret_redraw || dirty)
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
        update_status: &UpdateStatus,
    ) {
        self.set_hover_hide_delay_ms(cfg.island_hover_hide_delay_ms);
        self.update_available = matches!(update_status, UpdateStatus::Available(_));
        let next_show_media = cfg.widget_media.on_island();
        let next_show_weather = cfg.widget_weather.on_island();
        let next_show_timer = cfg.widget_timer.on_island();
        let next_show_awake = cfg.widget_awake.on_island();
        let next_show_ai = cfg.widget_ai.on_island();
        let next_show_shelf = cfg.widget_shelf.on_island();
        // 备忘录/搜索页签：按配置与内容智能显隐
        let search_has_content = !self.recent_web_searches.is_empty()
            || !self.web_search_query.trim().is_empty();
        let vp = visible_island_pages(
            cfg,
            self.pending_memo_count(),
            search_has_content,
            self.stock_watchlist.len(),
        );
        if vp != self.visible_pages {
            self.visible_pages = vp;
            self.hits_dirty = true;
            self.render_dirty = true;
        }
        // 当前页若被隐藏，切到第一个可见页
        if !self.visible_pages.contains(&self.current_page()) {
            if let Some(&first) = self.visible_pages.first() {
                self.page_index = page_index_of(first);
                self.tab_lens_slot.target = 0.0;
                self.hits_dirty = true;
                self.render_dirty = true;
            }
        }
        if next_show_media != self.show_idle_media
            || next_show_weather != self.show_idle_weather
            || next_show_timer != self.show_idle_timer
            || next_show_awake != self.show_idle_awake
            || next_show_ai != self.show_idle_ai
            || next_show_shelf != self.show_idle_shelf
        {
            self.show_idle_media = next_show_media;
            self.show_idle_weather = next_show_weather;
            self.show_idle_timer = next_show_timer;
            self.show_idle_awake = next_show_awake;
            self.show_idle_ai = next_show_ai;
            self.show_idle_shelf = next_show_shelf;
            self.render_dirty = true;
        }
        self.sync_shelf_bitmaps(gfx, shelf);
        self.shelf_len = shelf.items().len();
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
        // Countdown completion flash: pulse the glass brightness for ~3s.
        let flash_pulse = if self.alarm_flashing() {
            let t = Instant::now().elapsed().as_millis() as f32 / 1000.0;
            0.55 + 0.45 * (0.5 + 0.5 * (t * 10.0).sin())
        } else {
            1.0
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
        } else {
            let page = self.current_page();
            let (compact_alpha, expanded_alpha) = crossfade_alphas(self.expand_alpha.value);

            // Compact layer: fades out cleanly before expanded layer fades in
            if compact_alpha > 0.01 {
                if self.compact_mode_is_timer_pill(media) {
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
                        compact_alpha,
                    );
                }
            }

            // Expanded layer: content strictly below upper GlassTabs (y0 + 50.0)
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
                    IslandPage::Media => self.draw_expanded_media(
                        x0,
                        content_y,
                        w,
                        expanded_alpha,
                        cfg,
                        media,
                        audio,
                    ),
                    IslandPage::Memo => {
                        self.draw_expanded_memos(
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
                        self.draw_expanded_weather(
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
                        self.draw_expanded_ai(cfg, x0, content_y, w, expanded_alpha, ai);
                    }
                    IslandPage::Stock => {
                        self.draw_expanded_stock(cfg, x0, content_y, w, expanded_alpha);
                    }
                    IslandPage::Timer => {
                        self.draw_expanded_timer(cfg, x0, content_y, w, expanded_alpha);
                    }
                }
                if content_clipped {
                    self.surface.pop_rounded_clip();
                }

                // Clamp expanded content hitboxes strictly below the upper GlassTabs
                self.hits.retain_mut(|hit| {
                    if let Some(clamped) = clip_hit_rect(hit.rect, content_bounds) {
                        hit.rect = clamped;
                        true
                    } else {
                        false
                    }
                });

                // Pop outer pill clip before drawing Upper GlassTabs when expanded enough
                // so `draw_liquid_lens_over_surface` runs with clip_depth == 0 (live HLSL refraction!)
                let nav_hit_start = self.hits.len();
                let draw_unclipped_tabs = clipped && expanded_alpha >= 0.35 && w >= EXPANDED_W * 0.88;
                if draw_unclipped_tabs {
                    self.surface.pop_rounded_clip();
                    clipped = false;
                }
                self.draw_upper_glass_tabs(
                    cfg,
                    x0,
                    y0,
                    w,
                    expanded_alpha,
                    weather,
                    self.update_available,
                );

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
            }
        }

        if clipped {
            self.surface.pop_rounded_clip();
        }
        if let Some((title_r, title)) = self.song_title_hover.clone() {
            self.draw_title_tooltip(title_r, title, h);
        }
        // 配置弹窗覆盖在全部内容之上（剪裁已弹出，命中框按整块 pill 处理）
        let modal_alpha = crossfade_alphas(self.expand_alpha.value).1;
        if self.modal.is_some() && modal_alpha > 0.01 {
            self.draw_modal_overlay(cfg, x0, y0, w, h, modal_alpha);
        }
        self.surface.end_draw();
    }

    fn draw_title_tooltip(&self, title_r: D2D_RECT_F, title: String, island_h: f32) {
        let pad_x = 10.0;
        let line_h = 18.0;
        let approx_w = (title.chars().count() as f32).mul_add(8.2, pad_x * 2.0);
        let tip_w = approx_w.min(260.0);
        let tip_h = line_h + 10.0;
        let x = title_r.left.min(self.pill_rect.right - tip_w - 4.0);
        let y = if island_h > COMPACT_H + 14.0 {
            title_r.bottom + 8.0
        } else {
            title_r.top - tip_h - 6.0
        };
        let tip_r = rect_f(x, y, tip_w, tip_h);
        self.surface.fill_rounded_rect(
            tip_r,
            10.0,
            (0.08, 0.09, 0.12, 0.96),
        );
        self.surface.stroke_rounded_rect(
            tip_r,
            10.0,
            0.8,
            (0.72, 0.76, 0.84, 0.22),
        );
        self.surface.draw_text(
            &title,
            &self.fmt_tiny,
            rect_f(tip_r.left + pad_x, tip_r.top + 5.0, tip_w - pad_x * 2.0, line_h),
            (0.97, 0.98, 1.0, 0.98),
        );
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
        if charging || is_low_alert {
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
            if on { tr!("ON") } else { tr!("OFF") },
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
                    if muted { tr!("Unmute") } else { tr!("Mute") },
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

        if toast.is_update_notif {
            self.hits.push(HitBox {
                rect: self.pill_rect,
                target: HitTarget::External(IslandAction::TriggerAppUpdate),
            });
        }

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
        let action_reserve = if toast.is_update_notif { 36.0 } else { 0.0 };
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
            tr!("Focus"),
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
        let use_24h = cfg
            .hour_format
            .resolve_24h(crate::sys::stats::system_uses_24h());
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

                let temp_str = format!("{}°", weather.temp_c);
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
        alpha: f32,
    ) {
        let h = COMPACT_H;
        let mid_y = y0 + h * 0.5;
        let a = alpha.clamp(0.0, 1.0);

        match page {
            IslandPage::Media => {
                let art_r = rect_f(x0 + 12.0, mid_y - 13.0, 26.0, 26.0);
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
                    tr!("No Media Playing")
                };
                let artist = if media.has_session {
                    media.artist.as_str()
                } else {
                    tr!("Click to browse pages")
                };

                let action_w = 88.0;
                let text_right = x0 + w - action_w - 10.0;
                let title_r = rect_f(
                    x0 + 46.0,
                    y0 + 6.0,
                    (text_right - x0 - 46.0).max(0.0),
                    18.0,
                );
                let hovering_title = self
                    .mouse_pos
                    .map(|(mx, my)| point_in_rect(mx, my, title_r))
                    .unwrap_or(false);
                if hovering_title && !title.trim().is_empty() {
                    self.song_title_hover = Some((title_r, title.to_string()));
                } else if !hovering_title {
                    self.song_title_hover = None;
                }
                self.surface.draw_text(
                    title,
                    &self.fmt_title,
                    title_r,
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    artist,
                    &self.fmt_sub,
                    rect_f(x0 + 46.0, y0 + 23.0, (text_right - x0 - 46.0).max(0.0), 15.0),
                    (0.68, 0.71, 0.76, 0.85 * a),
                );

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
            IslandPage::Memo => {
                let bx = x0 + 24.0;
                self.draw_bell_icon_colored(bx, mid_y, 0.92, (0.94, 0.96, 1.0, 0.95 * a));
                let pending = self.pending_memo_count();
                if pending > 0 {
                    self.surface
                        .fill_ellipse(bx + 6.5, mid_y - 6.0, 2.8, 2.8, (1.0, 0.36, 0.36, a));
                }
                self.surface.draw_text(
                    tr!("Memos"),
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 140.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                let right_lbl = if pending > 0 {
                    tr!("{} pending").replace("{}", &pending.to_string())
                } else {
                    tr!("Clear").to_string()
                };
                self.surface.draw_text(
                    &right_lbl,
                    &self.fmt_right,
                    rect_f(x0 + w - 92.0, y0, 76.0, h),
                    if pending > 0 {
                        (1.0, 0.56, 0.56, 0.95 * a)
                    } else {
                        (0.72, 0.76, 0.82, 0.88 * a)
                    },
                );
            }
            IslandPage::Search => {
                self.draw_search_icon(x0 + 24.0, mid_y, 1.0, (0.94, 0.96, 1.0, 0.95 * a));
                self.surface.draw_text(
                    tr!("Web Search"),
                    &self.fmt_title,
                    rect_f(x0 + 44.0, y0, 140.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                self.surface.draw_text(
                    tr!("Click to search"),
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
                    tr!("Shelf"),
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
                    tr!("Weather")
                };
                let now_unix = crate::sys::weather::now_unix_secs();
                let stale = weather.is_hourly_stale(now_unix);
                let offline = weather.error.is_some();
                let (right_txt, right_col) = if weather.has_data {
                    if offline {
                        (
                            tr!("{}° · Offline").replace("{}", &weather.temp_c.to_string()),
                            (0.95, 0.74, 0.34, 0.88 * a),
                        )
                    } else if stale {
                        (
                            tr!("{}° · Cached").replace("{}", &weather.temp_c.to_string()),
                            (0.70, 0.74, 0.82, 0.86 * a),
                        )
                    } else {
                        (format!("{}°", weather.temp_c), (0.96, 0.97, 1.0, 0.96 * a))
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
                let prov = self.active_ai_provider();
                if let Some(bmp) = self.ai_logos.get(&prov) {
                    self.surface
                        .draw_bitmap(bmp, rect_f(x0 + 15.0, mid_y - 9.5, 19.0, 19.0), a);
                } else {
                    self.draw_sparkle_icon(x0 + 24.0, mid_y, 0.95, (0.94, 0.96, 1.0, a));
                }
                self.surface.draw_text(
                    tr!(prov.short_name()),
                    &self.fmt_title,
                    rect_f(x0 + 42.0, y0, 115.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );

                let slot = AiAccountStore::get_active_slot(prov);
                let st = ai.get_state(prov, &slot.id);
                if let Some(first) = st.windows.first() {
                    let pct = (first.used * 100.0).round() as i32;
                    let bar_x = x0 + w - 102.0;
                    self.surface.fill_rounded_rect(
                        rect_f(bar_x, mid_y - 2.5, 48.0, 5.0),
                        2.5,
                        (1.0, 1.0, 1.0, 0.16 * a),
                    );
                    let fill_col = usage_color(first.used);
                    self.surface.fill_rounded_rect(
                        rect_f(bar_x, mid_y - 2.5, (48.0 * first.used).max(2.0), 5.0),
                        2.5,
                        (fill_col.0, fill_col.1, fill_col.2, fill_col.3 * a),
                    );
                    self.surface.draw_text(
                        &format!("{pct}%"),
                        &self.fmt_right,
                        rect_f(bar_x + 52.0, y0, 36.0, h),
                        (0.96, 0.97, 0.99, 0.95 * a),
                    );
                } else {
                    let tag = if st.needs_sign_in { tr!("Sign in") } else { "—" };
                    self.surface.draw_text(
                        tag,
                        &self.fmt_right,
                        rect_f(x0 + w - 92.0, y0, 76.0, h),
                        (0.70, 0.73, 0.78, 0.85 * a),
                    );
                }
            }
            IslandPage::Stock => {
                let icx = x0 + 24.0;
                let icy = mid_y;
                let ic = (0.94, 0.96, 1.0, a);
                self.surface.draw_line(icx - 5.0, icy + 4.0, icx - 5.0, icy - 1.0, 1.5, ic);
                self.surface.draw_line(icx - 1.6, icy + 4.0, icx - 1.6, icy - 3.2, 1.5, ic);
                self.surface.draw_line(icx + 1.8, icy + 4.0, icx + 1.8, icy + 0.4, 1.5, ic);
                self.surface.draw_line(icx + 5.2, icy + 4.0, icx + 5.2, icy - 4.4, 1.5, ic);
                self.surface.draw_line(icx - 6.0, icy + 4.6, icx + 6.0, icy + 4.6, 1.0, ic);
                self.surface.draw_text(
                    tr!("Watchlist"),
                    &self.fmt_title,
                    rect_f(x0 + 42.0, y0, 115.0, h),
                    (0.97, 0.98, 1.0, 0.98 * a),
                );
                let up = self
                    .stock_watchlist
                    .iter()
                    .filter_map(|s| self.stock_quotes.get(&s.code))
                    .filter(|q| stock_change_is_up(q.change_pct))
                    .count();
                let down = self
                    .stock_watchlist
                    .iter()
                    .filter_map(|s| self.stock_quotes.get(&s.code))
                    .filter(|q| !stock_change_is_up(q.change_pct))
                    .count();
                // 红涨绿跌：▲ 红色代表上涨只数，▼ 绿色代表下跌只数
                let arrow_r = rect_f(x0 + w - 96.0, y0, 80.0, h);
                self.surface.draw_text(
                    &format!("▲{up}"),
                    &self.fmt_right,
                    rect_f(arrow_r.left, y0, 34.0, h),
                    (0.94, 0.32, 0.30, 0.95 * a),
                );
                self.surface.draw_text(
                    &format!("▼{down}"),
                    &self.fmt_right,
                    rect_f(arrow_r.left + 40.0, y0, 40.0, h),
                    (0.20, 0.78, 0.42, 0.95 * a),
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
                    tr!("Focus Timer"),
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
        }
    }

    /// Upper `GlassTabs` navigation bar (`y0 + 10.0 .. y0 + 42.0`, `32px` tall) with a live HLSL
    /// refractive traveling lens while gliding and a luminous `LightGlass` pill at rest.
    #[allow(clippy::too_many_arguments)]
    fn draw_upper_glass_tabs(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
        weather: &WeatherSnapshot,
        update_available: bool,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let track_r = upper_tabs_track_rect(x0, y0, w);
        if track_r.right - track_r.left < 60.0 {
            return;
        }
        let unread_count = self.pending_memo_count();

        // Smoked recessed glass track capsule
        self.surface.fill_rounded_rect(
            track_r,
            16.0,
            (14.0 / 255.0, 16.0 / 255.0, 22.0 / 255.0, 0.34 * a),
        );
        self.surface
            .stroke_rounded_rect(track_r, 16.0, 0.85, (1.0, 1.0, 1.0, 0.10 * a));
        let lip_l = track_r.left + 12.0;
        let lip_r = track_r.right - 12.0;
        if lip_r > lip_l {
            self.surface.draw_line(
                lip_l,
                track_r.top + 0.85,
                lip_r,
                track_r.top + 0.85,
                0.8,
                (1.0, 1.0, 1.0, 0.14 * a),
            );
        }

        // Visible tabs only: hidden widget pages must not occupy a slot or be clickable.
        let pages = self.visible_pages.clone();
        let tab_count = pages.len().max(1);
        let current = self.current_page();
        let active_pos = self.visible_pos_of(current);
        let inner_x = track_r.left + 3.0;
        let inner_w = (track_r.right - track_r.left - 6.0).max(7.0);
        let slot_w = inner_w / tab_count as f32;
        let slot_h = UPPER_TABS_H - 6.0;
        let slot_y = track_r.top + 3.0;

        let glide_disp = (self.tab_lens_slot.value - self.tab_lens_slot.target).abs();
        let glide_vel = self.tab_lens_slot.velocity.abs();
        let gliding_t = (glide_disp * 2.4 + glide_vel * 0.045).clamp(0.0, 1.0);
        let lens_x = inner_x + self.tab_lens_slot.value.clamp(0.0, (tab_count - 1) as f32) * slot_w;
        let lens_r = rect_f(lens_x, slot_y, slot_w, slot_h);
        let lens_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, lens_r));

        // 1. Draw hover fills + all inactive icons first so the traveling HLSL lens refracts them!
        for (i, &page) in pages.iter().enumerate() {
            let slot_r = upper_tab_slot_rect(x0, y0, w, i, tab_count);
            let active = page == current;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, slot_r));

            if !active && hov {
                self.surface
                    .fill_rounded_rect(slot_r, 13.0, (1.0, 1.0, 1.0, 0.09 * a));
            }

            // Draw inactive icons (and active icon softly underneath while lens is gliding)
            if !active || gliding_t > 0.04 {
                let icx = (slot_r.left + slot_r.right) * 0.5;
                let icy = (slot_r.top + slot_r.bottom) * 0.5;
                let icon_a = if hov { 0.92 * a } else { 0.68 * a };
                let ic = (0.96, 0.97, 1.0, icon_a);
                self.draw_upper_tab_icon(page, icx, icy, ic, false, weather, unread_count);
            }

            self.hits.push(HitBox {
                rect: slot_r,
                target: HitTarget::External(IslandAction::SelectPage(page_index_of(page))),
            });
        }

        // 2. Luminous LightGlass resting capsule (fades smoothly into refracting lens while gliding)
        let rest_alpha = a * (1.0 - gliding_t * 0.78);
        if rest_alpha > 0.02 {
            self.surface.draw_glass_button_capsule(
                cfg,
                lens_r,
                13.0,
                GlassButtonStyle::LightGlass,
                if lens_hov { 0.7 } else { 0.0 },
                0.0,
                rest_alpha,
            );
        }

        // 3. Live HLSL refractive traveling lens while gliding between tabs
        if gliding_t > 0.03 {
            let stretch = (gliding_t * 3.5).min(3.5);
            let refract_r = D2D_RECT_F {
                left: (lens_r.left - stretch).max(track_r.left + 1.0),
                top: lens_r.top - 1.0,
                right: (lens_r.right + stretch).min(track_r.right - 1.0),
                bottom: lens_r.bottom + 1.0,
            };
            self.surface.draw_liquid_lens_over_surface(
                cfg,
                LiquidDropletParams {
                    rect: refract_r,
                    radius: 14.0,
                    opacity: a * (0.45 + 0.55 * gliding_t),
                    accent_rgb: (0.86, 0.92, 1.0),
                    accent_strength: 0.24,
                    sheer_center: 0.88,
                },
            );
        }

        // 4. Crisp #14161B dark active icon on top of the luminous LightGlass pill
        let active_page = current;
        let active_slot = upper_tab_slot_rect(x0, y0, w, active_pos, tab_count);
        let acx = (active_slot.left + active_slot.right) * 0.5;
        let acy = (active_slot.top + active_slot.bottom) * 0.5;
        let dark_t = (1.0 - gliding_t * 0.85).clamp(0.0, 1.0);
        let ink_r = (20.0 / 255.0) * dark_t + 0.96 * (1.0 - dark_t);
        let ink_g = (22.0 / 255.0) * dark_t + 0.97 * (1.0 - dark_t);
        let ink_b = (27.0 / 255.0) * dark_t + 1.00 * (1.0 - dark_t);
        self.draw_upper_tab_icon(
            active_page,
            acx,
            acy,
            (ink_r, ink_g, ink_b, a * 0.98),
            dark_t > 0.5,
            weather,
            unread_count,
        );

        // 5. Crisp 32x32 circular icon-only ChalzDock Settings quick-access gear button
        let gear_r = upper_settings_button_rect(x0, y0, w);
        let gear_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, gear_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            gear_r,
            UPPER_SETTINGS_BTN_SIZE * 0.5,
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
            (0.90, 0.91, 0.94, 0.88 * a)
        };
        self.draw_settings_gear_icon(gcx, gcy, gear_col);
        if update_available {
            let dot_x = gear_r.right - 5.5;
            let dot_y = gear_r.top + 5.5;
            self.surface
                .fill_ellipse(dot_x, dot_y, 4.6, 4.6, (0.04, 0.05, 0.08, 0.72 * a));
            self.surface
                .fill_ellipse(dot_x, dot_y, 3.0, 3.0, (0.92, 0.93, 0.96, 0.98 * a));
        }
        self.hits.push(HitBox {
            rect: gear_r,
            target: HitTarget::External(IslandAction::OpenAppSettings),
        });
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
    fn draw_upper_tab_icon(
        &self,
        page: IslandPage,
        icx: f32,
        icy: f32,
        ic: (f32, f32, f32, f32),
        on_light_pill: bool,
        weather: &WeatherSnapshot,
        unread_count: usize,
    ) {
        match page {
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
            IslandPage::Memo => {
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
                if on_light_pill {
                    // Monochrome crisp sun + cloud glyph for high contrast on LightGlass
                    let sx = icx + 2.6;
                    let sy = icy - 2.6;
                    self.surface.fill_ellipse(sx, sy, 2.6, 2.6, (0.86, 0.56, 0.08, ic.3));
                    self.draw_cloud_shape(icx - 0.8, icy + 1.6, 0.56, ic);
                } else {
                    let kind = if weather.has_data {
                        weather.kind
                    } else {
                        WeatherKind::PartlyCloudyDay
                    };
                    self.draw_weather_icon(icx, icy, 0.54, kind, ic.3);
                }
            }
            IslandPage::Ai => {
                self.draw_sparkle_icon(icx, icy, 0.96, ic);
            }
            IslandPage::Stock => {
                // 简易上升折线 + 柱状图图标
                self.surface
                    .draw_line(icx - 5.0, icy + 4.0, icx - 5.0, icy - 1.0, 1.5, ic);
                self.surface
                    .draw_line(icx - 1.6, icy + 4.0, icx - 1.6, icy - 3.2, 1.5, ic);
                self.surface
                    .draw_line(icx + 1.8, icy + 4.0, icx + 1.8, icy + 0.4, 1.5, ic);
                self.surface
                    .draw_line(icx + 5.2, icy + 4.0, icx + 5.2, icy - 4.4, 1.5, ic);
                self.surface
                    .draw_line(icx - 6.0, icy + 4.6, icx + 6.0, icy + 4.6, 1.0, ic);
            }
            IslandPage::Timer => {
                let tc = if self.timer.running {
                    if on_light_pill {
                        (0.82, 0.46, 0.04, ic.3)
                    } else {
                        (0.98, 0.72, 0.24, ic.3)
                    }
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
            tr!("Not Playing")
        };
        let artist = if media.has_session {
            media.artist.as_str()
        } else {
            tr!("Play music in Spotify or browser")
        };
        let text_x = art.right + 12.0;
        let text_w = (x0 + w - pad - 36.0 - text_x).max(80.0);
        let title_r = rect_f(text_x, content_y + 11.0, text_w, 22.0);
        let hovering_title = self
            .mouse_pos
            .map(|(mx, my)| point_in_rect(mx, my, title_r))
            .unwrap_or(false);
        if hovering_title && !title.trim().is_empty() {
            self.song_title_hover = Some((title_r, title.to_string()));
        } else if !hovering_title {
            self.song_title_hover = None;
        }
        self.surface.draw_text(
            title,
            &self.fmt_title_lg,
            title_r,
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
        let live_pos = if media.is_playing {
            (media.position_secs + media.sampled_at.elapsed().as_secs_f64())
                .min(media.duration_secs.max(media.position_secs))
        } else {
            media.position_secs
        };
        let frac = if media.duration_secs > 0.1 {
            (live_pos / media.duration_secs).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let scrub_hit = rect_f(bar_x, bar_y - 8.0, bar_w, 21.0);
        let scrub_hov = self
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
            (1.0, 1.0, 1.0, 0.16 * a),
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
            let dot_r = if scrub_hov { 4.6 } else { 3.2 };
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
            self.hits.push(HitBox {
                rect: scrub_hit,
                target: HitTarget::ScrubSeek,
            });
        }

        // Dead-center transport controls + sleek right-side mute & volume slider
        let ctrl_y = content_y + 94.0;
        let ctrl_mid = ctrl_y + 19.0;
        let center_x = x0 + w * 0.5;

        let play_r = rect_f(center_x - 21.0, ctrl_y, 42.0, 38.0);
        let prev_r = rect_f(play_r.left - 8.0 - 36.0, ctrl_y + 2.0, 36.0, 34.0);
        let next_r = rect_f(play_r.right + 8.0, ctrl_y + 2.0, 36.0, 34.0);
        let repeat_w = 50.0;
        let repeat_r = rect_f(prev_r.left - 6.0 - repeat_w, ctrl_y + 4.0, repeat_w, 30.0);

        let play_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, play_r));
        let prev_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, prev_r));
        let next_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, next_r));
        let repeat_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, repeat_r));

        self.surface.draw_glass_button_capsule(
            cfg,
            repeat_r,
            15.0,
            GlassButtonStyle::DarkGlass,
            if repeat_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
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

        let repeat_label = match media.repeat_mode {
            crate::sys::folder_player::RepeatMode::RepeatAll => tr!("Loop all"),
            crate::sys::folder_player::RepeatMode::RepeatOne => tr!("Loop one"),
            crate::sys::folder_player::RepeatMode::Shuffle => tr!("Shuffle"),
        };
        self.surface.draw_text(
            repeat_label,
            &self.fmt_tiny,
            rect_f(repeat_r.left + 3.0, repeat_r.top + 8.0, repeat_r.right - repeat_r.left - 6.0, 16.0),
            soft_w,
        );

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
        self.hits.push(HitBox {
            rect: repeat_r,
            target: HitTarget::External(IslandAction::MediaToggleRepeat),
        });

        let list_y = ctrl_y + 46.0;
        let list_h = (content_y + 338.0 - list_y).max(104.0);
        let list_x = x0 + pad;
        let list_w = inner_w;
        self.music_list_rect = Some(rect_f(list_x, list_y, list_w, list_h));
        self.music_track_count = media.track_list.len();
        if !media.track_list.is_empty() {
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
            // Keep the playback counter anchored to the list card's left edge so it
            // never drifts into the track-number column or gets clipped by the controls.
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
            // Total uses the 11pt bold face, so give it enough room to avoid ellipsis.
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
            media.player_volume,
            audio.muted,
            sp_col,
        );
        self.hits.push(HitBox {
            rect: sp_btn,
            target: HitTarget::External(IslandAction::ToggleMute),
        });

        let vol_y = ctrl_mid - 2.25;
        let vol_hit = rect_f(vol_x, vol_y - 9.0, vol_w, 22.0);
        let vol_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, vol_hit));
        self.surface.fill_rounded_rect(
            rect_f(vol_x, vol_y, vol_w, 4.5),
            2.25,
            (1.0, 1.0, 1.0, 0.14 * a),
        );
        let v_fill = if audio.muted {
            0.0
        } else {
            vol_w * media.player_volume.clamp(0.0, 1.0)
        };
        if v_fill > 1.0 {
            self.surface.fill_rounded_rect(
                rect_f(vol_x, vol_y, v_fill, 4.5),
                2.25,
                (0.92, 0.94, 0.98, 0.90 * a),
            );
        }
        if vol_hov {
            self.surface.fill_ellipse(
                vol_x + v_fill,
                ctrl_mid,
                4.2,
                4.2,
                (0.98, 0.99, 1.0, a),
            );
        }
        self.hits.push(HitBox {
            rect: vol_hit,
            target: HitTarget::ScrubVolume,
        });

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

        if self.output_picker_open {
            let plate_r = media_audio_drawer_rect(x0, content_y, w, self.audio_outputs.len());
            self.draw_glass_plate(plate_r, 16.0, a, 0.30);
            self.surface.draw_text(
                tr!("AUDIO OUTPUT"),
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
                    tr!("No output devices found"),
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
    fn draw_expanded_memos(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        _h: f32,
        alpha: f32,
        _update_status: &UpdateStatus,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;

        // Reload memos from disk so edits made in the calendar popup show up here.
        // Throttled to avoid a disk read every frame; `poll_memo_reminders` also refreshes.
        if self.memo_reload_epoch.elapsed() >= Duration::from_millis(500) {
            self.memo_store = MemoStore::load_default();
            self.memo_reload_epoch = Instant::now();
        }
        prune_memo_selection(&mut self.memo_selected, self.memo_store.memos());
        let selected_count = self.memo_selected.len();

        // Header: "Memos" + count pill on the left; selection trash + "Calendar" on the right.
        self.surface.draw_text(
            tr!("Memos"),
            &self.fmt_title_lg,
            rect_f(x0 + pad, content_y + 2.0, 108.0, 24.0),
            (0.96, 0.97, 0.99, a),
        );
        let total = self.memo_store.memos().len();
        if total > 0 {
            let count_r = rect_f(x0 + pad + 92.0, content_y + 4.0, 34.0, 20.0);
            self.draw_glass_plate(count_r, 10.0, a, 0.24);
            self.surface.draw_text(
                &format!("{total}"),
                &self.fmt_tiny_center,
                count_r,
                (0.90, 0.92, 0.96, 0.94 * a),
            );
        }

        // Right-aligned "Calendar" pill button — opens the calendar popup to add a memo.
        let cal_w = 74.0f32;
        let cal_r = rect_f(x0 + w - pad - cal_w, content_y + 1.0, cal_w, 26.0);
        let cal_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, cal_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            cal_r,
            13.0,
            GlassButtonStyle::DarkGlass,
            if cal_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.surface.draw_text(
            tr!("Calendar"),
            &self.fmt_tiny_center,
            cal_r,
            (0.94, 0.96, 1.0, if cal_hov { 1.0 } else { 0.92 } * a),
        );
        self.hits.push(HitBox {
            rect: cal_r,
            target: HitTarget::External(IslandAction::OpenCalendar),
        });

        // Trash button appears at the top as soon as one or more memos are
        // ticked with the leading circle; tapping it deletes every selected memo.
        if selected_count > 0 {
            let sel_w = 54.0f32;
            let sel_r = rect_f(
                x0 + w - pad - cal_w - 6.0 - sel_w,
                content_y + 1.0,
                sel_w,
                26.0,
            );
            let sel_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, sel_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                sel_r,
                13.0,
                GlassButtonStyle::DarkGlass,
                if sel_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.fill_rounded_rect(
                sel_r,
                13.0,
                (
                    0.96,
                    0.36,
                    0.40,
                    if sel_hov { 0.50 } else { 0.34 } * a,
                ),
            );
            self.draw_trash_icon(
                sel_r.left + 16.0,
                (sel_r.top + sel_r.bottom) * 0.5,
                (1.0, 0.94, 0.95, a),
            );
            self.surface.draw_text(
                &format!("{selected_count}"),
                &self.fmt_tiny_center,
                rect_f(sel_r.left + 26.0, sel_r.top + 5.0, 22.0, 16.0),
                (1.0, 0.96, 0.97, a),
            );
            self.hits.push(HitBox {
                rect: sel_r,
                target: HitTarget::DeleteSelectedMemos,
            });
        }

        // Hint line
        self.surface.draw_text(
            tr!("Circle selects · Tap a memo for details"),
            &self.fmt_tiny,
            rect_f(x0 + pad, content_y + 28.0, w - pad * 2.0, 16.0),
            (0.68, 0.72, 0.80, 0.88 * a),
        );

        let list_top = content_y + 48.0;
        let vp_h = 232.0f32;
        let vp_r = rect_f(x0 + pad, list_top, w - pad * 2.0, vp_h);
        let row_h = 44.0f32;
        let mut memos: Vec<Memo> = self.memo_store.memos().to_vec();
        // Pending first, then most recent date first.
        memos.sort_by(|x, y| {
            x.done
                .cmp(&y.done)
                .then_with(|| y.created_unix.cmp(&x.created_unix))
        });
        let max_scroll = (memos.len() as f32 * row_h - vp_h).max(0.0);
        self.memo_max_scroll = max_scroll;
        let scroll_y = self.memo_scroll_spring.value.min(max_scroll);

        let vp_clip = self.surface.push_rounded_clip(vp_r, 12.0);
        if memos.is_empty() {
            self.surface.draw_text(
                tr!("No memos yet"),
                &self.fmt_sub,
                rect_f(vp_r.left, vp_r.top + 70.0, vp_r.right - vp_r.left, 24.0),
                (0.86, 0.90, 0.96, 0.88 * a),
            );
        } else {
            for (idx, memo) in memos.iter().enumerate() {
                let ry = vp_r.top + idx as f32 * row_h - scroll_y;
                if ry + row_h < vp_r.top || ry > vp_r.bottom {
                    continue;
                }
                let card_r = rect_f(vp_r.left + 2.0, ry + 2.0, vp_r.right - vp_r.left - 4.0, row_h - 4.0);
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, card_r));
                let is_sel = self.memo_selected.contains(&memo.id);
                self.draw_glass_plate(
                    card_r,
                    10.0,
                    a,
                    if is_sel { 0.34 } else if hov { 0.30 } else { 0.20 },
                );
                if is_sel {
                    self.surface
                        .stroke_rounded_rect(card_r, 10.0, 1.2, (0.50, 0.80, 1.0, 0.88 * a));
                }

                // Row hit boxes: circle = multi-select, X = delete, body = detail.
                let (check_r, del_r) = push_memo_row_hits(&mut self.hits, card_r, vp_r, memo.id);

                // Leading multi-select circle (ticks independent of done state).
                let cx = (check_r.left + check_r.right) * 0.5;
                let cy = (check_r.top + check_r.bottom) * 0.5;
                let check_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, check_r));
                self.surface.fill_ellipse(
                    cx,
                    cy,
                    9.0,
                    9.0,
                    if is_sel {
                        (0.36, 0.66, 1.0, 0.95 * a)
                    } else if check_hov {
                        (1.0, 1.0, 1.0, 0.28 * a)
                    } else {
                        (0.04, 0.045, 0.06, 0.36 * a)
                    },
                );
                self.surface.stroke_ellipse(
                    cx,
                    cy,
                    8.5,
                    8.5,
                    1.1,
                    if is_sel {
                        (0.72, 0.88, 1.0, 0.98 * a)
                    } else {
                        (1.0, 1.0, 1.0, 0.30 * a)
                    },
                );
                if is_sel {
                    self.surface.draw_line(cx - 3.5, cy, cx - 0.7, cy + 3.2, 1.7, (1.0, 1.0, 1.0, 0.98 * a));
                    self.surface.draw_line(cx - 0.7, cy + 3.2, cx + 4.0, cy - 3.2, 1.7, (1.0, 1.0, 1.0, 0.98 * a));
                }

                // Date + time caption
                let date_lbl = format!("{:02}/{:02}{}", memo.month, memo.day,
                    if memo.has_reminder() { format!(" · {}", memo.time_label()) } else { String::new() });
                let text_col = if memo.done {
                    (0.62, 0.66, 0.72, 0.70 * a)
                } else {
                    (0.96, 0.97, 1.0, 0.98 * a)
                };
                self.surface.draw_text(
                    &memo.text,
                    &self.fmt_title,
                    rect_f(card_r.left + 39.0, card_r.top + 5.0, card_r.right - card_r.left - 74.0, 19.0),
                    text_col,
                );
                let meta_col = if memo.done {
                    (0.55, 0.88, 0.72, 0.94 * a)
                } else if memo.repeat == RepeatMode::Daily {
                    (0.72, 0.88, 0.98, 0.92 * a)
                } else {
                    (0.66, 0.70, 0.78, 0.88 * a)
                };
                let mut meta = date_lbl;
                if memo.repeat == RepeatMode::Daily {
                    meta.push_str(" · ");
                    meta.push_str(tr!("Daily"));
                }
                if memo.done {
                    meta.push_str(" · ");
                    meta.push_str(tr!("Done"));
                }
                self.surface.draw_text(
                    &meta,
                    &self.fmt_tiny,
                    rect_f(card_r.left + 39.0, card_r.top + 24.0, card_r.right - card_r.left - 74.0, 14.0),
                    meta_col,
                );

                // Delete X (per-row quick delete)
                let del_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, del_r));
                if hov || is_sel {
                    let dcx = (del_r.left + del_r.right) * 0.5;
                    let dcy = (del_r.top + del_r.bottom) * 0.5;
                    self.surface.fill_ellipse(dcx, dcy, 9.0, 9.0,
                        if del_hov { (0.96, 0.36, 0.40, 0.32 * a) } else { (1.0, 1.0, 1.0, 0.12 * a) });
                    let xc = if del_hov { (1.0, 0.74, 0.76, 0.98 * a) } else { (0.86, 0.89, 0.94, 0.92 * a) };
                    self.surface.draw_line(dcx - 3.0, dcy - 3.0, dcx + 3.0, dcy + 3.0, 1.4, xc);
                    self.surface.draw_line(dcx + 3.0, dcy - 3.0, dcx - 3.0, dcy + 3.0, 1.4, xc);
                }
            }
        }

        if max_scroll > 1.0 {
            self.draw_scrollbar_thumb(vp_r, scroll_y, max_scroll, vp_h, a);
        }
        if vp_clip {
            self.surface.pop_rounded_clip();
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
                tr!("Search the web or enter URL..."),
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
                tr!("RECENT"),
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
                let chip_w = (term.chars().count() as f32 * 6.4 + 34.0)
                    .clamp(68.0, (inner_w - gap) * 0.5);
                if cx + chip_w > max_right + 0.5 && cx > x0 + pad {
                    cx = x0 + pad;
                    cy += chip_h + gap;
                    if cy + chip_h > content_y + (SEARCH_EXPANDED_H - CONTENT_TOP_OFFSET) - 6.0 {
                        break;
                    }
                }
                let chip_r = rect_f(cx, cy, chip_w.min(max_right - cx), chip_h);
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
                tr!("Press Enter to search in your default browser"),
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
        let items = shelf.items();
        let (clamped_scroll, vis_start, vis_end) =
            shelf_visible_range(items.len(), self.shelf_scroll, SHELF_VISIBLE_ROWS);
        self.shelf_scroll = clamped_scroll;

        self.surface.draw_text(
            tr!("Shelf"),
            &self.fmt_title_lg,
            rect_f(x0 + pad, content_y + 2.0, 56.0, 24.0),
            (0.96, 0.97, 0.99, a),
        );
        let count_r = rect_f(x0 + pad + 48.0, content_y + 4.0, 38.0, 20.0);
        self.draw_glass_plate(count_r, 10.0, a, 0.24);
        self.surface.draw_text(
            &format!("{}/{}", items.len(), MAX_SHELF_ITEMS),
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

        if !items.is_empty() {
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
                tr!("Drop files or copy text / images"),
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
            let text_w = (remove_r.left - 8.0 - text_x).max(40.0);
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

    #[allow(clippy::too_many_arguments)]
    fn draw_weather_header_actions(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        is_custom: bool,
        include_refresh: bool,
    ) {
        let (auto_opt, search_r, ref_r) =
            weather_header_button_rects(x0, content_y, w, is_custom);

        if let Some(auto_r) = auto_opt {
            let auto_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, auto_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                auto_r,
                12.0,
                GlassButtonStyle::DarkGlass,
                if auto_hov { 1.0 } else { 0.0 },
                0.0,
                alpha,
            );
            let a_col = if auto_hov {
                (0.98, 0.99, 1.0, alpha)
            } else {
                (0.84, 0.87, 0.92, 0.90 * alpha)
            };
            self.draw_crosshair_icon(auto_r.left + 12.0, auto_r.top + 12.0, 0.88, a_col);
            self.hits.push(HitBox {
                rect: auto_r,
                target: HitTarget::External(IslandAction::ResetWeatherLocationAuto),
            });
        }

        let search_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, search_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            search_r,
            12.0,
            if self.weather_search_open {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if search_hov { 1.0 } else { 0.0 },
            0.0,
            alpha,
        );
        let s_col = if self.weather_search_open {
            (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, alpha)
        } else if search_hov {
            (0.98, 0.99, 1.0, alpha)
        } else {
            (0.84, 0.87, 0.92, 0.90 * alpha)
        };
        self.draw_search_icon(search_r.left + 12.0, search_r.top + 12.0, 0.88, s_col);
        self.hits.push(HitBox {
            rect: search_r,
            target: HitTarget::External(IslandAction::WeatherSearchFocusChanged(
                !self.weather_search_open,
            )),
        });

        if include_refresh {
            let ref_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, ref_r));
            let refreshing = self
                .weather_refresh_until
                .is_some_and(|until| Instant::now() < until);
            self.surface.draw_glass_button_capsule(
                cfg,
                ref_r,
                12.0,
                if refreshing {
                    GlassButtonStyle::LightGlass
                } else {
                    GlassButtonStyle::DarkGlass
                },
                if ref_hov { 1.0 } else { 0.0 },
                0.0,
                alpha,
            );
            let rcx = ref_r.left + 12.0;
            let rcy = ref_r.top + 12.0;
            if refreshing {
                let progress = self
                    .weather_refresh_until
                    .map(|until| {
                        let elapsed = until.duration_since(Instant::now()).as_millis() as f32;
                        1.0 - (elapsed / 1200.0).clamp(0.0, 1.0)
                    })
                    .unwrap_or(0.0);
                self.surface.draw_arc(
                    rcx,
                    rcy,
                    5.8,
                    -90.0,
                    -90.0 + 320.0 * progress,
                    1.8,
                    (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, alpha),
                );
                self.surface.draw_text(
                    tr!("Updating weather…"),
                    &self.fmt_tiny,
                    rect_f(x0 + 16.0, content_y + 48.0, 130.0, 12.0),
                    (0.80, 0.85, 0.94, 0.92 * alpha),
                );
            } else {
                let r_col = if ref_hov {
                    (0.98, 0.99, 1.0, alpha)
                } else {
                    (0.84, 0.87, 0.92, 0.90 * alpha)
                };
                self.draw_refresh_icon(rcx, rcy, 4.8, r_col);
            }
            self.hits.push(HitBox {
                rect: ref_r,
                target: HitTarget::External(IslandAction::RefreshWeather),
            });
        }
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

    fn draw_weather_search_panel(
        &mut self,
        gfx: &GfxContext,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        weather: &WeatherSnapshot,
    ) {
        let (input_r, clear_r, list_y) = weather_search_layout_rects(x0, content_y, w);

        self.surface.fill_rounded_rect(
            input_r,
            12.0,
            (12.0 / 255.0, 14.0 / 255.0, 20.0 / 255.0, 0.36 * alpha),
        );
        self.surface
            .stroke_rounded_rect(input_r, 12.0, 0.95, (1.0, 1.0, 1.0, 0.16 * alpha));

        self.draw_search_icon(
            input_r.left + 16.0,
            input_r.top + (input_r.bottom - input_r.top) * 0.5,
            0.85,
            (0.68, 0.72, 0.78, 0.90 * alpha),
        );

        let text_left = input_r.left + 32.0;
        let text_w = (clear_r.left - 8.0 - text_left).max(24.0);
        let text_r = rect_f(text_left, input_r.top + 8.0, text_w, 18.0);
        let caret_top = input_r.top + 9.0;
        let caret_bot = input_r.bottom - 9.0;

        if self.weather_search_query.is_empty() {
            self.surface.draw_text(
                tr!("Search city..."),
                &self.fmt_title,
                text_r,
                (0.62, 0.66, 0.72, 0.74 * alpha),
            );
            if self.weather_search_caret_on {
                self.surface.draw_line(
                    text_r.left + 0.5,
                    caret_top,
                    text_r.left + 0.5,
                    caret_bot,
                    1.5,
                    (0.92, 0.94, 0.98, 0.92 * alpha),
                );
            }
        } else {
            self.surface.draw_text(
                &self.weather_search_query,
                &self.fmt_title,
                text_r,
                (0.96, 0.97, 0.99, alpha),
            );
            if self.weather_search_caret_on {
                let measured_w = measure_text_width_with_trailing(
                    gfx,
                    &self.weather_search_query,
                    &self.fmt_title,
                );
                let caret_x = (text_r.left + measured_w + 1.5).min(text_r.right - 1.5);
                self.surface.draw_line(
                    caret_x,
                    caret_top,
                    caret_x,
                    caret_bot,
                    1.5,
                    (0.92, 0.94, 0.98, 0.95 * alpha),
                );
            }
        }

        self.hits.push(HitBox {
            rect: input_r,
            target: HitTarget::External(IslandAction::WeatherSearchFocusChanged(true)),
        });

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
            (1.0, 1.0, 1.0, if clear_hov { 0.16 } else { 0.06 } * alpha),
        );
        self.draw_close_x_icon(
            ccx,
            ccy,
            3.5,
            if clear_hov {
                (0.96, 0.97, 0.99, alpha)
            } else {
                (0.70, 0.74, 0.80, 0.90 * alpha)
            },
        );
        let clear_action = if self.weather_search_query.is_empty() {
            IslandAction::WeatherSearchFocusChanged(false)
        } else {
            IslandAction::SearchWeatherLocations(String::new())
        };
        self.hits.push(HitBox {
            rect: clear_r,
            target: HitTarget::External(clear_action),
        });

        let trimmed = self.weather_search_query.trim();
        let pad = 16.0;
        let strip_w = w - pad * 2.0;

        if trimmed.is_empty() {
            if weather.is_custom_location {
                let auto_row = weather_search_row_rect(x0, content_y, w, 0);
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, auto_row));
                self.draw_glass_plate(auto_row, 11.0, alpha, if hov { 0.34 } else { 0.22 });
                self.draw_crosshair_icon(
                    auto_row.left + 17.0,
                    auto_row.top + WEATHER_SEARCH_ROW_H * 0.5,
                    0.88,
                    if hov {
                        (0.96, 0.97, 0.99, alpha)
                    } else {
                        (0.84, 0.86, 0.90, 0.92 * alpha)
                    },
                );
                self.surface.draw_text(
                    tr!("Use Automatic Location"),
                    &self.fmt_title,
                    rect_f(
                        auto_row.left + 32.0,
                        auto_row.top + 9.0,
                        strip_w - 44.0,
                        18.0,
                    ),
                    (0.92, 0.94, 0.97, alpha),
                );
                self.hits.push(HitBox {
                    rect: auto_row,
                    target: HitTarget::External(IslandAction::ResetWeatherLocationAuto),
                });

                self.surface.draw_text(
                    tr!("Type a city name"),
                    &self.fmt_center,
                    rect_f(x0 + pad, auto_row.bottom + 24.0, strip_w, 20.0),
                    (0.64, 0.68, 0.74, 0.78 * alpha),
                );
            } else {
                self.surface.draw_text(
                    tr!("Type a city name"),
                    &self.fmt_center,
                    rect_f(x0 + pad, list_y + 42.0, strip_w, 20.0),
                    (0.64, 0.68, 0.74, 0.78 * alpha),
                );
            }
            return;
        }

        if trimmed.chars().count() < 2 {
            self.surface.draw_text(
                tr!("Type a city name"),
                &self.fmt_center,
                rect_f(x0 + pad, list_y + 42.0, strip_w, 20.0),
                (0.64, 0.68, 0.74, 0.78 * alpha),
            );
            return;
        }

        if self.weather_search_loading || self.weather_search_results.is_empty() {
            let helper = if self.weather_search_loading {
                tr!("Searching cities...")
            } else if let Some(ref err) = self.weather_search_error {
                if err.is_empty() {
                    tr!("Search unavailable")
                } else {
                    err.as_str()
                }
            } else {
                tr!("No matching cities")
            };
            self.surface.draw_text(
                helper,
                &self.fmt_center,
                rect_f(x0 + pad, list_y + 42.0, strip_w, 20.0),
                (0.66, 0.70, 0.78, 0.84 * alpha),
            );
            return;
        }

        let visible_results: Vec<WeatherLocation> =
            self.weather_search_results.iter().take(5).cloned().collect();
        for (i, loc) in visible_results.into_iter().enumerate() {
            let row_r = weather_search_row_rect(x0, content_y, w, i);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, row_r));
            let selected = i == self.weather_search_selected;
            let active = selected || hov;

            self.draw_glass_plate(
                row_r,
                11.0,
                alpha,
                if active { 0.34 } else { 0.18 },
            );

            let pin_col = if active {
                (0.94, 0.96, 1.0, 0.96 * alpha)
            } else {
                (0.66, 0.70, 0.76, 0.84 * alpha)
            };
            self.draw_map_pin_icon(
                row_r.left + 15.0,
                row_r.top + WEATHER_SEARCH_ROW_H * 0.5 - 1.0,
                0.80,
                pin_col,
            );

            let sub = loc.subtitle();
            if sub.is_empty() {
                self.surface.draw_text(
                    &loc.city,
                    &self.fmt_title,
                    rect_f(row_r.left + 29.0, row_r.top + 9.0, strip_w - 40.0, 18.0),
                    (0.96, 0.97, 0.99, alpha),
                );
            } else {
                self.surface.draw_text(
                    &loc.city,
                    &self.fmt_title,
                    rect_f(row_r.left + 29.0, row_r.top + 3.0, strip_w - 40.0, 16.0),
                    (0.96, 0.97, 0.99, alpha),
                );
                self.surface.draw_text(
                    &sub,
                    &self.fmt_sub,
                    rect_f(row_r.left + 29.0, row_r.top + 19.0, strip_w - 40.0, 14.0),
                    (0.66, 0.70, 0.76, 0.90 * alpha),
                );
            }

            self.hits.push(HitBox {
                rect: row_r,
                target: HitTarget::External(IslandAction::SelectWeatherLocation(loc)),
            });
        }
    }

    /// Tab 4: Weather + Inline City Search.
    #[allow(clippy::too_many_arguments)]
    fn draw_expanded_weather(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        weather: &WeatherSnapshot,
    ) {
        let pad = 16.0;

        if !weather.has_data {
            if self.weather_search_open {
                let header_title = if weather.city.is_empty() {
                    tr!("Weather")
                } else {
                    weather.city.as_str()
                };
                if weather.is_custom_location {
                    self.draw_map_pin_icon(
                        x0 + pad + 5.0,
                        content_y + 15.0,
                        1.0,
                        (0.84, 0.86, 0.90, 0.92 * alpha),
                    );
                }
                let title_x = if weather.is_custom_location {
                    x0 + pad + 15.0
                } else {
                    x0 + pad
                };
                self.surface.draw_text(
                    header_title,
                    &self.fmt_title_lg,
                    rect_f(title_x, content_y + 4.0, 220.0, 22.0),
                    (0.96, 0.97, 0.99, alpha),
                );
                self.surface.draw_text(
                    tr!("Choose a city or switch to Auto"),
                    &self.fmt_sub,
                    rect_f(x0 + pad, content_y + 30.0, 240.0, 18.0),
                    (0.64, 0.68, 0.74, 0.88 * alpha),
                );
                self.draw_weather_header_actions(
                    cfg,
                    x0,
                    content_y,
                    w,
                    alpha,
                    weather.is_custom_location,
                    true,
                );
                self.draw_weather_search_panel(gfx, x0, content_y, w, alpha, weather);
                return;
            }

            self.draw_weather_header_actions(
                cfg,
                x0,
                content_y,
                w,
                alpha,
                weather.is_custom_location,
                !weather.loading,
            );

            if weather.loading {
                self.draw_weather_icon(
                    x0 + w * 0.5,
                    content_y + 72.0,
                    1.5,
                    WeatherKind::PartlyCloudyDay,
                    alpha,
                );
                self.surface.draw_text(
                    tr!("Detecting local weather..."),
                    &self.fmt_center,
                    rect_f(x0 + 24.0, content_y + 110.0, w - 48.0, 22.0),
                    (0.76, 0.80, 0.88, 0.92 * alpha),
                );
                return;
            }

            self.draw_weather_icon(
                x0 + w * 0.5,
                content_y + 64.0,
                1.35,
                WeatherKind::Cloudy,
                alpha * 0.85,
            );
            let err_txt = weather
                .error
                .as_deref()
                .unwrap_or(tr!("Unable to load local weather"));
            self.surface.draw_text(
                err_txt,
                &self.fmt_center,
                rect_f(x0 + 24.0, content_y + 98.0, w - 48.0, 20.0),
                (0.74, 0.78, 0.86, 0.92 * alpha),
            );
            let retry_r = rect_f(x0 + (w - 30.0) * 0.5, content_y + 128.0, 30.0, 30.0);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, retry_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                retry_r,
                15.0,
                GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                alpha,
            );
            let r_col = if hov {
                (0.98, 0.99, 1.0, alpha)
            } else {
                (0.88, 0.91, 0.96, 0.94 * alpha)
            };
            self.draw_refresh_icon(retry_r.left + 15.0, retry_r.top + 15.0, 5.4, r_col);
            self.hits.push(HitBox {
                rect: retry_r,
                target: HitTarget::External(IslandAction::RefreshWeather),
            });
            return;
        }

        let is_custom = weather.is_custom_location;
        if is_custom {
            self.draw_map_pin_icon(
                x0 + pad + 5.0,
                content_y + 15.0,
                1.0,
                (0.84, 0.86, 0.90, 0.92 * alpha),
            );
        }

        let city = if weather.city.is_empty() {
            tr!("Local Weather")
        } else {
            weather.city.as_str()
        };
        let (city_x, city_w, sub_w, hero_icon_cx, hero_icon_scale, temp_r) =
            weather_header_hero_geometry(x0, content_y, w, is_custom);
        self.surface.draw_text(
            city,
            &self.fmt_title_lg,
            rect_f(city_x, content_y + 4.0, city_w, 22.0),
            (0.98, 0.99, 1.0, alpha),
        );

        let now_unix = crate::sys::weather::now_unix_secs();
        let today_iso = if now_unix > 0 {
            crate::sys::weather::forecast_today_iso(now_unix, weather.utc_offset_secs)
        } else {
            let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
            format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
        };
        let daily_rows = crate::sys::weather::visible_daily_forecasts(&weather.daily, &today_iso, 5);
        let (hero_high, hero_low) = daily_rows
            .first()
            .filter(|(d, _)| d.iso_date == today_iso)
            .map(|(d, _)| (d.high_c, d.low_c))
            .unwrap_or((weather.high_c, weather.low_c));

        let sub_line = format!(
            "{}  ·  H:{}°  L:{}°  ·  {}",
            weather.condition, hero_high, hero_low, weather.source.label()
        );
        self.surface.draw_text(
            &sub_line,
            &self.fmt_sub,
            rect_f(x0 + pad, content_y + 30.0, sub_w, 18.0),
            (0.70, 0.74, 0.82, 0.90 * alpha),
        );

        self.draw_weather_icon(
            hero_icon_cx,
            content_y + 30.0,
            hero_icon_scale,
            weather.kind,
            alpha,
        );
        self.surface.draw_text(
            &format!("{}°", weather.temp_c),
            &self.fmt_temp_hero,
            temp_r,
            (0.98, 0.99, 1.0, alpha),
        );

        self.draw_weather_header_actions(cfg, x0, content_y, w, alpha, is_custom, true);

        if self.weather_search_open {
            self.draw_weather_search_panel(gfx, x0, content_y, w, alpha, weather);
            return;
        }

        // Airy smoked glass 5-Hour Forecast Band
        let strip_w = w - pad * 2.0;
        let band_r = rect_f(x0 + pad, content_y + 62.0, strip_w, 66.0);
        self.draw_glass_plate(band_r, 14.0, alpha, 0.20);

        if weather.is_hourly_stale(now_unix) || weather.hourly.is_empty() {
            self.surface.draw_text(
                tr!("Forecast outdated · Tap ↻ to refresh"),
                &self.fmt_center,
                band_r,
                (0.70, 0.74, 0.82, 0.88 * alpha),
            );
            self.hits.push(HitBox {
                rect: band_r,
                target: HitTarget::External(IslandAction::RefreshWeather),
            });
        } else {
            let col_w = strip_w / 5.0;
            for (i, slot) in weather.hourly.iter().take(5).enumerate() {
                let col_x = band_r.left + i as f32 * col_w;
                let col_cx = col_x + col_w * 0.5;
                let is_now = i == 0;

                self.surface.draw_text(
                    &slot.label,
                    &self.fmt_tiny_center,
                    rect_f(col_x, band_r.top + 6.0, col_w, 14.0),
                    if is_now {
                        (0.96, 0.97, 1.0, 0.96 * alpha)
                    } else {
                        (0.68, 0.72, 0.80, 0.84 * alpha)
                    },
                );
                self.draw_weather_icon(col_cx, band_r.top + 32.0, 0.65, slot.kind, alpha);
                self.surface.draw_text(
                    &format!("{}°", slot.temp_c),
                    &self.fmt_center,
                    rect_f(col_x, band_r.top + 46.0, col_w, 16.0),
                    (0.96, 0.97, 1.0, 0.95 * alpha),
                );
            }
        }

        // 5-Day Forecast Rows
        if !daily_rows.is_empty() {
            let week_min = daily_rows.iter().map(|(d, _)| d.low_c).min().unwrap_or(0);
            let week_max = daily_rows.iter().map(|(d, _)| d.high_c).max().unwrap_or(1);
            let list_y = content_y + 136.0;
            let row_h = 29.0f32;
            // 周几后面附带日期(如「周一（21/12）」)，标签区加宽，温度条整体右移。
            let bar_x = x0 + pad + 176.0;
            let bar_w = (x0 + w - pad - 44.0) - bar_x;

            for (i, (day, day_label)) in daily_rows.iter().enumerate() {
                let ry = list_y + i as f32 * row_h;
                let rmid = ry + row_h * 0.5;
                if i > 0 {
                    self.surface.draw_line(
                        x0 + pad,
                        ry,
                        x0 + w - pad,
                        ry,
                        1.0,
                        (1.0, 1.0, 1.0, 0.055 * alpha),
                    );
                }

                // day_label is already localized by visible_daily_forecasts(); calling
                // tr!() again with a runtime Chinese string would hit i18n's shared
                // fallback slot and repeat the first label ("今天") on every row.
                let is_today_row = !day.iso_date.is_empty() && day.iso_date == today_iso;
                let date_suffix = crate::sys::weather::daily_date_suffix(&day.iso_date);
                let label_with_date = format!("{}{}", day_label, date_suffix);
                self.surface.draw_text(
                    label_with_date.as_str(),
                    &self.fmt_title,
                    rect_f(x0 + pad, ry, 108.0, row_h),
                    if is_today_row {
                        (0.98, 0.99, 1.0, alpha)
                    } else {
                        (0.76, 0.80, 0.88, 0.92 * alpha)
                    },
                );

                self.draw_weather_icon(x0 + pad + 115.0, rmid, 0.60, day.kind, alpha);

                self.surface.draw_text(
                    &format!("{}°", day.low_c),
                    &self.fmt_right,
                    rect_f(x0 + pad + 134.0, ry, 34.0, row_h),
                    (0.66, 0.70, 0.78, 0.88 * alpha),
                );

                let track_y = rmid - 2.25;
                self.surface.fill_rounded_rect(
                    rect_f(bar_x, track_y, bar_w, 4.5),
                    2.25,
                    (1.0, 1.0, 1.0, 0.10 * alpha),
                );
                let (f_start, f_end) =
                    temp_range_bar_fraction(day.low_c, day.high_c, week_min, week_max);
                let seg_x = bar_x + f_start * bar_w;
                let seg_w = ((f_end - f_start) * bar_w)
                    .max(10.0)
                    .min((bar_w - (seg_x - bar_x)).max(4.0));
                self.surface.fill_rounded_rect(
                    rect_f(seg_x, track_y, seg_w, 4.5),
                    2.25,
                    (0.46, 0.76, 0.98, 0.92 * alpha),
                );
                if seg_w > 12.0 {
                    let warm_x = seg_x + seg_w * 0.42;
                    let warm_w = seg_w - (warm_x - seg_x);
                    self.surface.fill_rounded_rect(
                        rect_f(warm_x, track_y, warm_w, 4.5),
                        2.25,
                        (0.98, 0.74, 0.28, 0.94 * alpha),
                    );
                }

                self.surface.draw_text(
                    &format!("{}°", day.high_c),
                    &self.fmt_right,
                    rect_f(x0 + w - pad - 36.0, ry, 36.0, row_h),
                    (0.98, 0.99, 1.0, 0.98 * alpha),
                );
            }
        }

        // Metadata footer line
        let fy = content_y + 290.0;
        let fmid = fy + 9.0;
        let meta_col = (0.66, 0.70, 0.78, 0.86 * alpha);
        let glyph_col = (0.64, 0.76, 0.92, 0.86 * alpha);

        let tx = x0 + pad + 3.5;
        self.surface
            .draw_line(tx, fmid - 4.8, tx, fmid + 1.4, 1.5, glyph_col);
        self.surface
            .fill_ellipse(tx, fmid + 2.4, 2.3, 2.3, glyph_col);
        self.surface.draw_text(
            &format!("{}°", weather.feels_like_c),
            &self.fmt_sub,
            rect_f(tx + 7.0, fy, 30.0, 18.0),
            meta_col,
        );
        self.surface
            .fill_ellipse(tx + 38.0, fmid, 1.3, 1.3, (1.0, 1.0, 1.0, 0.28 * alpha));

        let dx = tx + 50.0;
        self.surface.fill_triangle(
            (dx, fmid - 4.8),
            (dx - 3.0, fmid + 1.0),
            (dx + 3.0, fmid + 1.0),
            glyph_col,
        );
        self.surface
            .fill_ellipse(dx, fmid + 1.4, 3.0, 2.8, glyph_col);
        self.surface.draw_text(
            &format!("{}%", weather.humidity_pct),
            &self.fmt_sub,
            rect_f(dx + 7.5, fy, 34.0, 18.0),
            meta_col,
        );
        self.surface
            .fill_ellipse(dx + 45.0, fmid, 1.3, 1.3, (1.0, 1.0, 1.0, 0.28 * alpha));

        let wx = dx + 56.0;
        self.surface
            .draw_line(wx, fmid - 2.6, wx + 8.5, fmid - 2.6, 1.25, glyph_col);
        self.surface
            .draw_line(wx + 1.5, fmid + 0.6, wx + 11.0, fmid + 0.6, 1.25, glyph_col);
        self.surface
            .draw_line(wx, fmid + 3.6, wx + 7.0, fmid + 3.6, 1.25, glyph_col);
        self.surface.draw_text(
            &format!("{} km/h", weather.wind_kmh),
            &self.fmt_sub,
            rect_f(wx + 15.0, fy, 64.0, 18.0),
            meta_col,
        );

        if let Some(fresh) = weather.freshness_label(now_unix) {
            let fresh_col = if weather.error.is_some() {
                (0.96, 0.74, 0.34, 0.88 * alpha)
            } else {
                (0.64, 0.68, 0.76, 0.82 * alpha)
            };
            self.surface.draw_text(
                &fresh,
                &self.fmt_right,
                rect_f(x0 + w - pad - 156.0, fy, 156.0, 18.0),
                fresh_col,
            );
        }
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

    /// Tab 5: Consolidated AI Quota Tab (Provider switcher + multi-account + blur + quota plate).
    fn draw_expanded_ai(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        ai: &AiQuotaManager,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let inner_w = w - pad * 2.0;
        let configured = self.configured_ai_providers();
        let provider = self.active_ai_provider();

        // 空起点：无任何已配置服务时，显示引导卡片 + 右键/加号添加入口。
        if configured.is_empty() {
            let card = rect_f(x0 + pad, content_y + 6.0, inner_w, 300.0);
            self.draw_glass_plate(card, 16.0, a, 0.22);
            self.draw_sparkle_icon(card.left + card.right * 0.5 - 18.0, card.top + 84.0, 1.6, (0.92, 0.95, 1.0, 0.9 * a));
            self.surface.draw_text(
                tr!("No AI services yet"),
                &self.fmt_title,
                rect_f(card.left + 12.0, card.top + 126.0, card.right - card.left - 24.0, 22.0),
                (0.96, 0.97, 0.99, a),
            );
            self.surface.draw_text(
                tr!("Right-click the island to add a provider and API key"),
                &self.fmt_sub,
                rect_f(card.left + 12.0, card.top + 156.0, card.right - card.left - 24.0, 18.0),
                (0.70, 0.74, 0.80, a),
            );
            let add_r = rect_f(card.left + card.right * 0.5 - 62.0, card.top + 204.0, 124.0, 34.0);
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, add_r));
            self.surface.draw_glass_button_capsule(
                cfg, add_r, 10.0, GlassButtonStyle::LightGlass,
                if hov { 0.6 } else { 0.0 }, 0.0, a,
            );
            self.surface.draw_text(
                tr!("Add AI service"),
                &self.fmt_center,
                add_r,
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a),
            );
            self.hits.push(HitBox {
                rect: add_r,
                target: HitTarget::External(IslandAction::OpenAiConfigDialog),
            });
            return;
        }

        let slots = AiAccountStore::get_slots(provider);
        let active = AiAccountStore::get_active_slot(provider);
        let blur_on = AiAccountStore::is_blur_enabled();
        let state = ai.get_state(provider, &active.id);
        let healthy_live = !state.windows.is_empty() && !state.stale && !state.needs_sign_in;
        let status_col = if healthy_live {
            (0.32, 0.85, 0.56, a)
        } else {
            (0.95, 0.72, 0.28, a)
        };
        let r_col = (0.90, 0.92, 0.97, a);
        let header_y = content_y + 2.0;

        // Header: 标题 + 状态灯 + 删除 / 添加 / 刷新 / 控制台按钮
        self.surface.draw_text(
            tr!("AI service"),
            &self.fmt_sub,
            rect_f(x0 + pad, header_y + 3.0, 120.0, 22.0),
            (0.90, 0.93, 0.98, a),
        );
        self.surface.fill_ellipse(x0 + w - pad - 124.0, header_y + 14.0, 3.2, 3.2, status_col);

        let del_r = rect_f(x0 + w - pad - 114.0, header_y + 1.0, 24.0, 24.0);
        let del_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, del_r));
        self.surface.draw_glass_button_capsule(
            cfg, del_r, 12.0, GlassButtonStyle::DarkGlass,
            if del_hov { 1.0 } else { 0.0 }, 0.0, a,
        );
        let dcx = del_r.left + 12.0;
        let dcy = del_r.top + 12.0;
        self.draw_close_x_icon(dcx, dcy, 3.8, (0.92, 0.62, 0.62, a));
        self.hits.push(HitBox {
            rect: del_r,
            target: HitTarget::External(IslandAction::RemoveAiService(provider)),
        });

        let add_r = rect_f(x0 + w - pad - 84.0, header_y + 1.0, 24.0, 24.0);
        let add_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, add_r));
        self.surface.draw_glass_button_capsule(
            cfg, add_r, 12.0, GlassButtonStyle::DarkGlass,
            if add_hov { 1.0 } else { 0.0 }, 0.0, a,
        );
        let acx = add_r.left + 12.0;
        let acy = add_r.top + 12.0;
        self.surface.draw_line(acx - 4.0, acy, acx + 4.0, acy, 1.5, r_col);
        self.surface.draw_line(acx, acy - 4.0, acx, acy + 4.0, 1.5, r_col);
        self.hits.push(HitBox {
            rect: add_r,
            target: HitTarget::External(IslandAction::OpenAiConfigDialog),
        });

        let ref_btn = rect_f(x0 + w - pad - 54.0, header_y + 1.0, 24.0, 24.0);
        let ref_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, ref_btn));
        self.surface.draw_glass_button_capsule(
            cfg, ref_btn, 12.0, GlassButtonStyle::DarkGlass,
            if ref_hov { 1.0 } else { 0.0 }, 0.0, a,
        );
        self.draw_refresh_icon(ref_btn.left + 12.0, ref_btn.top + 12.0, 4.6, r_col);
        self.hits.push(HitBox {
            rect: ref_btn,
            target: HitTarget::External(IslandAction::RefreshAi(provider)),
        });

        let dash_btn = rect_f(x0 + w - pad - 24.0, header_y + 1.0, 24.0, 24.0);
        let dash_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, dash_btn));
        self.surface.draw_glass_button_capsule(
            cfg, dash_btn, 12.0, GlassButtonStyle::DarkGlass,
            if dash_hov { 1.0 } else { 0.0 }, 0.0, a,
        );
        let dcx = dash_btn.left + 12.0;
        let dcy = dash_btn.top + 12.0;
        self.surface
            .draw_line(dcx - 4.2, dcy - 2.2, dcx - 4.2, dcy + 4.2, 1.3, r_col);
        self.surface
            .draw_line(dcx - 4.2, dcy + 4.2, dcx + 2.2, dcy + 4.2, 1.3, r_col);
        self.surface
            .draw_line(dcx - 1.0, dcy + 1.0, dcx + 4.2, dcy - 4.2, 1.4, r_col);
        self.surface
            .draw_line(dcx + 0.6, dcy - 4.2, dcx + 4.2, dcy - 4.2, 1.35, r_col);
        self.surface
            .draw_line(dcx + 4.2, dcy - 4.2, dcx + 4.2, dcy - 0.6, 1.35, r_col);
        self.hits.push(HitBox {
            rect: dash_btn,
            target: HitTarget::External(IslandAction::OpenAiDashboard(provider)),
        });

        // 已配置服务横排胶囊：一行显示多个，滚轮可横向翻页；添加服务统一用顶部 + 按钮
        const AI_CHIP_H: f32 = 36.0;
        let visible_chips = ai_chip_visible_count(inner_w);
        let max_prov_scroll = configured.len().saturating_sub(visible_chips);
        self.ai_provider_scroll = self.ai_provider_scroll.min(max_prov_scroll);
        let shown_chips = configured.len().min(visible_chips);
        let list_top = header_y + 30.0;
        let stride = AI_CHIP_W + AI_CHIP_GAP;
        for vis in 0..shown_chips {
            let idx = self.ai_provider_scroll + vis;
            let prov = configured[idx];
            let is_sel = idx == self.ai_provider_index % configured.len();
            let chip_r = rect_f(
                x0 + pad + vis as f32 * stride,
                list_top,
                AI_CHIP_W.min(inner_w - vis as f32 * stride),
                AI_CHIP_H,
            );
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, chip_r));
            if is_sel {
                self.surface.draw_glass_button_capsule(
                    cfg, chip_r, 11.0, GlassButtonStyle::LightGlass,
                    if hov { 0.6 } else { 0.25 }, 0.0, a,
                );
            } else {
                self.draw_glass_plate(chip_r, 11.0, a, if hov { 0.30 } else { 0.18 });
            }
            if let Some(bmp) = self.ai_logos.get(&prov) {
                self.surface.draw_bitmap(
                    bmp,
                    rect_f(chip_r.left + 9.0, chip_r.top + 10.0, 16.0, 16.0),
                    a,
                );
            }
            let txt_col = if is_sel {
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
            } else {
                (0.88, 0.91, 0.96, if hov { 1.0 } else { 0.82 } * a)
            };
            self.surface.draw_text(
                prov.display_name(),
                &self.fmt_tiny,
                rect_f(chip_r.left + 30.0, chip_r.top + 5.0, (chip_r.right - chip_r.left - 44.0).max(20.0), 15.0),
                txt_col,
            );
            self.surface.draw_text(
                prov.short_tag(),
                &self.fmt_tiny,
                rect_f(chip_r.left + 30.0, chip_r.top + 20.0, 42.0, 12.0),
                if is_sel { (0.36, 0.40, 0.46, a) } else { (0.56, 0.61, 0.68, a) },
            );
            self.surface.fill_ellipse(
                chip_r.right - 11.0,
                chip_r.top + AI_CHIP_H * 0.5,
                3.2,
                3.2,
                if is_sel { (0.18, 0.58, 0.36, a) } else { (0.60, 0.65, 0.72, 0.45 * a) },
            );
            self.hits.push(HitBox {
                rect: chip_r,
                target: HitTarget::SelectAiProvider(idx),
            });
        }
        // 超过一行可显示数量时，右侧给出翻页提示
        if max_prov_scroll > 0 {
            let shown = (configured.len() - self.ai_provider_scroll).min(visible_chips);
            self.surface.draw_text(
                &format!("{}-{} / {} · ↕", self.ai_provider_scroll + 1, self.ai_provider_scroll + shown, configured.len()),
                &self.fmt_tiny_right,
                rect_f(x0 + pad, list_top + AI_CHIP_H + 2.0, inner_w, 12.0),
                (0.58, 0.62, 0.70, a),
            );
        }

        // Account switcher bar（紧跟服务胶囊行）
        let mut cx = x0 + pad;
        let cy = list_top + AI_CHIP_H + 12.0 + if max_prov_scroll > 0 { 10.0 } else { 0.0 };
        let chip_h = 24.0;
        let strip_max_w = (inner_w - 58.0).max(60.0);
        let (win_start, win_end) = visible_account_window(&slots, &active.id, strip_max_w);

        if win_start > 0 {
            let prev_r = rect_f(cx, cy, 20.0, chip_h);
            let prev_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, prev_r));
            self.surface.fill_rounded_rect(
                prev_r,
                8.0,
                (1.0, 1.0, 1.0, if prev_hov { 0.16 } else { 0.07 } * a),
            );
            let pcx = prev_r.left + 10.0;
            let pcy = prev_r.top + 12.0;
            let cc = (0.86, 0.90, 0.96, a);
            self.surface
                .draw_line(pcx + 2.0, pcy - 3.6, pcx - 1.8, pcy, 1.4, cc);
            self.surface
                .draw_line(pcx - 1.8, pcy, pcx + 2.0, pcy + 3.6, 1.4, cc);
            self.hits.push(HitBox {
                rect: prev_r,
                target: HitTarget::External(IslandAction::SelectAiAccount(
                    provider,
                    slots[win_start - 1].id.clone(),
                )),
            });
            cx += 24.0;
        }

        for slot in &slots[win_start..win_end] {
            let is_act = slot.id.eq_ignore_ascii_case(&active.id);
            let chip_w = account_chip_base_width(slot);
            let r = rect_f(cx, cy, chip_w, chip_h);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            if is_act {
                self.surface.draw_glass_button_capsule(
                    cfg,
                    r,
                    10.0,
                    GlassButtonStyle::DarkGlass,
                    if hov { 1.0 } else { 0.4 },
                    0.0,
                    a,
                );
            } else {
                self.draw_glass_plate(r, 10.0, a, if hov { 0.28 } else { 0.16 });
            }

            let txt_col = if is_act {
                (0.98, 0.99, 1.0, a)
            } else {
                (0.74, 0.78, 0.84, a)
            };
            let slot_label = display_account_label(&slot.label);
            if blur_on && slot.is_sensitive_label() {
                self.surface
                    .draw_blurred_text(&slot_label, &self.fmt_center, r, txt_col, 3.6);
            } else {
                self.surface.draw_text(&slot_label, &self.fmt_center, r, txt_col);
            }
            self.hits.push(HitBox {
                rect: r,
                target: HitTarget::External(IslandAction::SelectAiAccount(
                    provider,
                    slot.id.clone(),
                )),
            });
            cx += chip_w + 5.0;

            if !slot.is_default && is_act {
                let del_r = rect_f(cx, cy + 1.0, 22.0, 22.0);
                let del_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, del_r));
                let xcx = del_r.left + 11.0;
                let xcy = del_r.top + 11.0;
                self.surface.fill_ellipse(
                    xcx,
                    xcy,
                    10.5,
                    10.5,
                    (1.0, 1.0, 1.0, if del_hov { 0.18 } else { 0.08 } * a),
                );
                self.draw_close_x_icon(xcx, xcy, 3.2, (0.88, 0.90, 0.95, a));
                self.hits.push(HitBox {
                    rect: del_r,
                    target: HitTarget::External(IslandAction::RemoveAiAccount(
                        provider,
                        slot.id.clone(),
                    )),
                });
                cx += 26.0;
            }
        }

        if win_end < slots.len() {
            let next_r = rect_f(cx, cy, 20.0, chip_h);
            let next_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, next_r));
            self.surface.fill_rounded_rect(
                next_r,
                8.0,
                (1.0, 1.0, 1.0, if next_hov { 0.16 } else { 0.07 } * a),
            );
            let ncx = next_r.left + 10.0;
            let ncy = next_r.top + 12.0;
            let cc = (0.86, 0.90, 0.96, a);
            self.surface
                .draw_line(ncx - 2.0, ncy - 3.6, ncx + 1.8, ncy, 1.4, cc);
            self.surface
                .draw_line(ncx + 1.8, ncy, ncx - 2.0, ncy + 3.6, 1.4, cc);
            self.hits.push(HitBox {
                rect: next_r,
                target: HitTarget::External(IslandAction::SelectAiAccount(
                    provider,
                    slots[win_end].id.clone(),
                )),
            });
        }

        // Right-anchored icon-only + Add button
        let at_limit = slots.len() >= MAX_SLOTS_PER_PROVIDER;
        let add_r = rect_f(x0 + w - pad - 53.0, cy, 24.0, 24.0);
        let add_hov = !at_limit
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, add_r));
        let acx = add_r.left + 12.0;
        let acy = add_r.top + 12.0;
        if at_limit {
            self.surface
                .fill_ellipse(acx, acy, 12.0, 12.0, (1.0, 1.0, 1.0, 0.04 * a));
        } else {
            self.surface.draw_glass_button_capsule(
                cfg,
                add_r,
                12.0,
                GlassButtonStyle::DarkGlass,
                if add_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
        }
        let ac_col = (0.90, 0.92, 0.96, if at_limit { 0.28 } else { 1.0 } * a);
        self.surface
            .draw_line(acx - 4.0, acy, acx + 4.0, acy, 1.5, ac_col);
        self.surface
            .draw_line(acx, acy - 4.0, acx, acy + 4.0, 1.5, ac_col);
        if !at_limit {
            self.hits.push(HitBox {
                rect: add_r,
                target: HitTarget::External(IslandAction::AddAiAccount(provider)),
            });
        }

        // Right-anchored icon-only Eye blur toggle button
        let eye_r = rect_f(x0 + w - pad - 24.0, cy, 24.0, 24.0);
        let eye_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, eye_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            eye_r,
            12.0,
            if blur_on {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if eye_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let ecx = eye_r.left + 12.0;
        let ecy = eye_r.top + 12.0;
        let ec_col = if blur_on {
            (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
        } else {
            (0.95, 0.96, 0.99, a)
        };
        self.surface
            .stroke_ellipse(ecx, ecy, 5.4, 3.3, 1.35, ec_col);
        self.surface.fill_ellipse(ecx, ecy, 1.6, 1.6, ec_col);
        if blur_on {
            self.surface
                .draw_line(ecx - 4.6, ecy + 4.2, ecx + 4.6, ecy - 4.2, 1.45, ec_col);
        }
        self.hits.push(HitBox {
            rect: eye_r,
            target: HitTarget::External(IslandAction::ToggleAiBlur),
        });

        // Quota Body Plate (airy smoked glass plate，紧贴账户栏，充分利用空间)
        let plate_top = cy + 32.0;
        let plate_h = (AI_EXPANDED_H - CONTENT_TOP_OFFSET - (plate_top - content_y) - 8.0).max(120.0);
        let plate_r = rect_f(x0 + pad, plate_top, inner_w, plate_h);
        self.draw_glass_plate(plate_r, 14.0, a, 0.20);

        let inner_x = plate_r.left + 14.0;
        let inner_bw = inner_w - 28.0;
        let footer_y = plate_r.bottom - 20.0;
        let mut by = plate_r.top + 12.0;
        self.surface.draw_text(
            tr!("Balance & quota"),
            &self.fmt_tiny,
            rect_f(inner_x, by, inner_bw, 13.0),
            (0.76, 0.80, 0.86, a),
        );
        self.surface.draw_line(
            inner_x,
            by + 16.0,
            inner_x + inner_bw,
            by + 16.0,
            0.6,
            (1.0, 1.0, 1.0, 0.07 * a),
        );
        by += 22.0;

        if state.needs_sign_in {
            let msg = state
                .error_message
                .as_deref()
                .unwrap_or(tr!("Sign in to track quota for this account."));
            self.surface.draw_text(
                msg,
                &self.fmt_sub,
                rect_f(inner_x, by + 10.0, inner_bw, 22.0),
                (0.74, 0.78, 0.84, a),
            );
            let safe_lbl: String = if blur_on && active.is_sensitive_label() {
                tr!("Account").to_string()
            } else {
                display_account_label(&active.label)
            };
            let btn = rect_f(inner_x, by + 42.0, 140.0, 32.0);
            let btn_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, btn));
            self.surface.draw_glass_button_capsule(
                cfg,
                btn,
                16.0,
                GlassButtonStyle::LightGlass,
                if btn_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.draw_text(
                &format!("Sign in ({safe_lbl})"),
                &self.fmt_center,
                btn,
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a),
            );
            self.hits.push(HitBox {
                rect: btn,
                target: HitTarget::External(IslandAction::SignInAiAccount(provider, active)),
            });
        } else if state.windows.is_empty() {
            let msg = if state.loading {
                tr!("Syncing {} quota...").replace("{}", provider.display_name())
            } else {
                state
                    .error_message
                    .clone()
                    .unwrap_or_else(|| tr!("Waiting for network connection...").into())
            };
            self.surface.draw_text(
                &msg,
                &self.fmt_sub,
                rect_f(inner_x, by + 10.0, inner_bw, 20.0),
                (0.74, 0.78, 0.84, a),
            );
            if !state.loading {
                let retry_btn = rect_f(inner_x, by + 40.0, 30.0, 30.0);
                let r_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, retry_btn));
                self.surface.draw_glass_button_capsule(
                    cfg,
                    retry_btn,
                    15.0,
                    GlassButtonStyle::DarkGlass,
                    if r_hov { 1.0 } else { 0.0 },
                    0.0,
                    a,
                );
                let r_col = if r_hov {
                    (0.98, 0.99, 1.0, a)
                } else {
                    (0.88, 0.91, 0.96, 0.94 * a)
                };
                self.draw_refresh_icon(retry_btn.left + 15.0, retry_btn.top + 15.0, 5.4, r_col);
                self.hits.push(HitBox {
                    rect: retry_btn,
                    target: HitTarget::External(IslandAction::RefreshAi(provider)),
                });
            }
            by += 76.0;
        } else if state.windows.len() == 1
            && state.windows[0].label == tr!("Check balance in provider console")
        {
            // 未提供余额接口的服务商：清晰说明，下方统一提供「打开控制台」按钮
            let title = state
                .error_message
                .as_deref()
                .unwrap_or_else(|| tr!("No balance API for this provider"));
            self.surface.draw_text(
                title,
                &self.fmt_sub,
                rect_f(inner_x, by + 14.0, inner_bw, 20.0),
                (0.94, 0.96, 0.99, a),
            );
            self.surface.draw_text(
                tr!("API key is saved. Check balance in the provider console."),
                &self.fmt_tiny,
                rect_f(inner_x, by + 40.0, inner_bw, 26.0),
                (0.68, 0.72, 0.78, a),
            );
            by += 70.0;
        } else {
            // 余额类字段一行两个，额度/用量类保持整行进度条
            const BAL_CELL_H: f32 = 46.0;
            const BAL_GAP: f32 = 8.0;
            let max_content_y = footer_y - (if state.windows.len() > 1 { 22.0 } else { 4.0 });
            let mut last_group: Option<&str> = None;
            let mut bal_col = 0usize;
            for win in state.windows.iter().take(8) {
                let needs_group_hdr = win
                    .group
                    .as_deref()
                    .map(|g| last_group != Some(g))
                    .unwrap_or(false);
                if needs_group_hdr {
                    if by + 14.0 > max_content_y {
                        break;
                    }
                    if let Some(ref g) = win.group {
                        last_group = Some(g.as_str());
                        self.surface.draw_text(
                            g,
                            &self.fmt_tiny,
                            rect_f(inner_x, by, inner_bw, 13.0),
                            (0.68, 0.72, 0.78, a),
                        );
                        by += 16.0;
                    }
                    bal_col = 0;
                }
                let has_reset = !win.reset_text.is_empty();
                let is_balance = !win.balance_text.is_empty()
                    && !has_reset
                    && win.label.chars().count() <= 12;
                if is_balance {
                    let cell_w = (inner_bw - BAL_GAP) * 0.5;
                    if bal_col == 0 && by + BAL_CELL_H > max_content_y {
                        break;
                    }
                    let cell_r = rect_f(
                        inner_x + bal_col as f32 * (cell_w + BAL_GAP),
                        by,
                        cell_w,
                        BAL_CELL_H,
                    );
                    self.draw_glass_plate(cell_r, 9.0, a, 0.12);
                    self.surface.draw_text(
                        &win.label,
                        &self.fmt_tiny,
                        rect_f(cell_r.left + 9.0, cell_r.top + 6.0, cell_w - 16.0, 13.0),
                        (0.70, 0.74, 0.80, a),
                    );
                    self.surface.draw_text(
                        &win.balance_text,
                        &self.fmt_sub_bold,
                        rect_f(cell_r.left + 9.0, cell_r.top + 22.0, cell_w - 16.0, 18.0),
                        (0.96, 0.97, 0.99, a),
                    );
                    bal_col += 1;
                    if bal_col >= 2 {
                        bal_col = 0;
                        by += BAL_CELL_H + BAL_GAP;
                    }
                    continue;
                }
                if bal_col > 0 {
                    by += BAL_CELL_H + BAL_GAP;
                    bal_col = 0;
                }
                let needed_h = if has_reset { 39.0 } else { 29.0 };
                if by + needed_h > max_content_y {
                    break;
                }
                self.surface.draw_text(
                    &win.label,
                    &self.fmt_title,
                    rect_f(inner_x, by, inner_bw - 92.0, 15.0),
                    (0.96, 0.97, 0.99, a),
                );
                if !win.balance_text.is_empty() {
                    self.surface.draw_text(
                        &win.balance_text,
                        &self.fmt_right,
                        rect_f(inner_x + inner_bw - 88.0, by, 88.0, 15.0),
                        (0.96, 0.97, 0.99, a),
                    );
                    if has_reset {
                        self.surface.draw_text(
                            &win.reset_text,
                            &self.fmt_tiny,
                            rect_f(inner_x, by + 18.0, inner_bw, 13.0),
                            (0.62, 0.66, 0.72, a),
                        );
                        by += 35.0;
                    } else {
                        by += 25.0;
                    }
                    continue;
                }
                self.surface.draw_text(
                    &format!("{}%", (win.used * 100.0).round() as i32),
                    &self.fmt_right,
                    rect_f(inner_x + inner_bw - 56.0, by, 56.0, 15.0),
                    (0.96, 0.97, 0.99, a),
                );
                self.surface.fill_rounded_rect(
                    rect_f(inner_x, by + 18.0, inner_bw, 4.5),
                    2.25,
                    (1.0, 1.0, 1.0, 0.14 * a),
                );
                let col = usage_color(win.used);
                self.surface.fill_rounded_rect(
                    rect_f(inner_x, by + 18.0, (inner_bw * win.used).max(2.0), 4.5),
                    2.25,
                    (col.0, col.1, col.2, a),
                );
                if has_reset {
                    self.surface.draw_text(
                        &win.reset_text,
                        &self.fmt_tiny,
                        rect_f(inner_x, by + 24.0, inner_bw, 13.0),
                        (0.62, 0.66, 0.72, a),
                    );
                    by += 39.0;
                } else {
                    by += 29.0;
                }
            }
            if bal_col > 0 {
                by += BAL_CELL_H + BAL_GAP;
            }
        }

        // 无法直接查询余额的服务商：在下方提供可点击的「打开控制台 ↗」按钮
        let has_direct_balance = state
            .windows
            .iter()
            .any(|w| !w.balance_text.is_empty() && w.balance_text != "—");
        if !state.needs_sign_in && !has_direct_balance {
            let btn_y = (by + 8.0).min(footer_y - 36.0);
            let btn = rect_f(inner_x, btn_y, 160.0, 32.0);
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, btn));
            self.surface.draw_glass_button_capsule(
                cfg,
                btn,
                16.0,
                GlassButtonStyle::LightGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.draw_text(
                &format!("{} ↗", tr!("Open console")),
                &self.fmt_center,
                btn,
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a),
            );
            self.hits.push(HitBox {
                rect: btn,
                target: HitTarget::External(IslandAction::OpenAiDashboard(provider)),
            });
        }

        // 底部提示：哪些服务商可直接查询余额
        if state.windows.len() > 1 && by + 18.0 < footer_y {
            self.surface.draw_text(
                tr!("Live balance providers hint"),
                &self.fmt_tiny,
                rect_f(inner_x, footer_y - 17.0, inner_bw, 13.0),
                (0.54, 0.58, 0.65, a),
            );
            self.surface.draw_line(
                inner_x,
                footer_y - 21.0,
                inner_x + inner_bw,
                footer_y - 21.0,
                0.6,
                (1.0, 1.0, 1.0, 0.06 * a),
            );
        }

        // Quiet footer timestamp
        if !state.updated_label.is_empty() {
            let foot = if state.stale {
                tr!("Cached {} • retrying").replace("{}", &state.updated_label)
            } else {
                tr!("Updated {}").replace("{}", &state.updated_label)
            };
            self.surface.draw_text(
                &foot,
                &self.fmt_tiny,
                rect_f(inner_x, footer_y, inner_bw, 15.0),
                (0.58, 0.62, 0.68, a),
            );
        }
    }

    /// Tab 7: 自选股（东财主源 + 腾讯兜底）。
    fn draw_expanded_stock(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let inner_w = w - pad * 2.0;

        // 顶部标题 + 添加/刷新按钮
        let title = tr!("Watchlist");
        self.surface.draw_text(
            title,
            &self.fmt_title,
            rect_f(x0 + pad, content_y + 4.0, 140.0, 22.0),
            (0.97, 0.98, 1.0, a),
        );
        // 时间放大一号、奶白色，整体左移，与数据源标识之间留约两个空格间距
        self.surface.draw_text(
            &format_local_hms(),
            &self.fmt_stock_clock,
            rect_f(x0 + w - pad - 239.0, content_y + 4.0, 94.0, 20.0),
            (0.98, 0.96, 0.90, a),
        );
        let src_tag = if self.stock_source == "tencent" { "Tencent" } else { "EastMoney" };
        self.surface.draw_text(
            src_tag,
            &self.fmt_tiny_right,
            rect_f(x0 + w - pad - 156.0, content_y + 8.0, 76.0, 14.0),
            (0.62, 0.66, 0.72, a),
        );

        let add_r = rect_f(x0 + w - pad - 54.0, content_y + 2.0, 24.0, 24.0);
        let refresh_r = rect_f(x0 + w - pad - 24.0, content_y + 2.0, 24.0, 24.0);
        for (r, is_add) in [(add_r, true), (refresh_r, false)] {
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            self.surface.draw_glass_button_capsule(
                cfg, r, 12.0, GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 }, 0.0, a,
            );
            let cx = r.left + 12.0;
            let cy = r.top + 12.0;
            let col = (0.90, 0.92, 0.97, a);
            if is_add {
                self.surface.draw_line(cx - 4.0, cy, cx + 4.0, cy, 1.5, col);
                self.surface.draw_line(cx, cy - 4.0, cx, cy + 4.0, 1.5, col);
            } else {
                self.draw_refresh_icon(cx, cy, 4.6, col);
            }
        }
        self.hits.push(HitBox {
            rect: add_r,
            target: HitTarget::External(IslandAction::StockAddDialog),
        });
        self.hits.push(HitBox {
            rect: refresh_r,
            target: HitTarget::External(IslandAction::StockRefresh),
        });

        // 列表底板
        let list_top = content_y + 34.0;
        let list_h = STOCK_EXPANDED_H - CONTENT_TOP_OFFSET - 46.0;
        let plate = rect_f(x0 + pad, list_top, inner_w, list_h);
        self.draw_glass_plate(plate, 14.0, a, 0.20);

        self.stock_row_rects.clear();
        let watchlist = self.stock_watchlist.clone();
        if watchlist.is_empty() {
            let msg = tr!("No watchlist stocks yet");
            let hint = tr!("Right-click or tap + to add a stock");
            self.surface.draw_text(
                msg,
                &self.fmt_sub,
                rect_f(plate.left + 16.0, plate.top + 22.0, inner_w - 32.0, 20.0),
                (0.80, 0.84, 0.90, a),
            );
            self.surface.draw_text(
                hint,
                &self.fmt_tiny,
                rect_f(plate.left + 16.0, plate.top + 48.0, inner_w - 32.0, 16.0),
                (0.60, 0.64, 0.70, a),
            );
            return;
        }

        // 六列单行布局：名称 | 代码 | 换手 | 价格 | 涨跌% | 涨跌额
        let col_x = |l: f32, i: usize| -> f32 {
            l + 8.0 + [0.0, 90.0, 154.0, 198.0, 256.0, 308.0][i]
        };
        let col_w = [90.0, 64.0, 44.0, 58.0, 52.0, 48.0];
        let hdr_y = plate.top + 4.0;
        let hdr_col = (0.56, 0.61, 0.68, 0.90 * a);
        let headers = ["名称", "代码", "换手", "价格", "涨跌%", "涨跌"];
        for i in 0..6 {
            let fmt = if i < 2 { &self.fmt_tiny } else { &self.fmt_tiny_right };
            self.surface.draw_text(
                headers[i],
                fmt,
                rect_f(col_x(plate.left + 6.0, i), hdr_y, col_w[i], 14.0),
                hdr_col,
            );
        }
        self.surface.draw_line(
            plate.left + 10.0,
            hdr_y + 16.0,
            plate.right - 10.0,
            hdr_y + 16.0,
            0.7,
            (1.0, 1.0, 1.0, 0.08 * a),
        );

        let rows_top = plate.top + 22.0;
        let max_rows = ((plate.bottom - rows_top - 2.0) / STOCK_ROW_H).floor() as usize;
        let visible = max_rows.min(STOCK_VISIBLE_ROWS).max(1);
        let max_scroll = watchlist.len().saturating_sub(visible);
        if self.stock_scroll > max_scroll {
            self.stock_scroll = max_scroll;
        }
        let shown = watchlist.len().min(visible);
        let dim = (0.58, 0.62, 0.68, a);
        let amber = (0.98, 0.74, 0.30, a);
        for i in 0..shown {
            let stock = &watchlist[self.stock_scroll + i];
            let ry = rows_top + i as f32 * STOCK_ROW_H;
            let row_r = rect_f(plate.left + 6.0, ry, plate.right - plate.left - 12.0, STOCK_ROW_H - 3.0);
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, row_r));
            if hov {
                self.surface.fill_rounded_rect(row_r, 8.0, (1.0, 1.0, 1.0, 0.07 * a));
            }

            let quote = self.stock_quotes.get(&stock.code);
            let name = quote.map(|q| q.name.as_str()).filter(|s| !s.is_empty()).unwrap_or(stock.display_name());
            let (up, col) = quote.map(|q| {
                let u = stock_change_is_up(q.change_pct);
                (u, if u { (0.94, 0.32, 0.30, a) } else { (0.20, 0.78, 0.42, a) })
            }).unwrap_or((true, dim));

            if stock.has_any_alert() {
                self.surface.fill_ellipse(row_r.left + 3.0, row_r.top + 15.0, 2.4, 2.4, amber);
            }

            // 1 名称
            self.surface.draw_text(
                name,
                &self.fmt_sub_bold,
                rect_f(col_x(row_r.left, 0), row_r.top + 6.0, col_w[0], 18.0),
                (0.97, 0.98, 1.0, a),
            );
            // 2 代码
            self.surface.draw_text(
                &stock.code,
                &self.fmt_tiny,
                rect_f(col_x(row_r.left, 1), row_r.top + 9.0, col_w[1], 15.0),
                dim,
            );
            if let Some(q) = quote {
                // 3 换手
                self.surface.draw_text(
                    &format!("{:.2}%", q.turnover),
                    &self.fmt_tiny_right,
                    rect_f(col_x(row_r.left, 2), row_r.top + 9.0, col_w[2], 15.0),
                    (0.70, 0.74, 0.80, a),
                );
                // 4 价格
                self.surface.draw_text(
                    &format!("{:.2}", q.price),
                    &self.fmt_right,
                    rect_f(col_x(row_r.left, 3), row_r.top + 6.0, col_w[3], 18.0),
                    (0.98, 0.99, 1.0, a),
                );
                // 5 涨跌%
                let pct = format!("{}{:.2}%", if up { "+" } else { "" }, q.change_pct);
                self.surface.draw_text(
                    &pct,
                    &self.fmt_right,
                    rect_f(col_x(row_r.left, 4), row_r.top + 6.0, col_w[4], 18.0),
                    col,
                );
                // 6 涨跌额
                let chg = format!("{}{:.2}", if up { "+" } else { "" }, q.change);
                self.surface.draw_text(
                    &chg,
                    &self.fmt_tiny_right,
                    rect_f(col_x(row_r.left, 5), row_r.top + 9.0, col_w[5], 15.0),
                    col,
                );
            } else {
                self.surface.draw_text(
                    "—",
                    &self.fmt_tiny_right,
                    rect_f(col_x(row_r.left, 3), row_r.top + 9.0, 150.0, 15.0),
                    dim,
                );
            }

            // 命中：行体=K 线详情弹窗，X=删除
            self.stock_row_rects.push((stock.code.clone(), row_r));
            self.hits.push(HitBox {
                rect: row_r,
                target: HitTarget::External(IslandAction::StockDetailDialog(stock.code.clone())),
            });
            let del_r = rect_f(row_r.right - 24.0, row_r.top + 7.0, 18.0, 18.0);
            let dcx = del_r.left + 9.0;
            let dcy = del_r.top + 9.0;
            self.surface.fill_ellipse(dcx, dcy, 8.0, 8.0, (1.0, 1.0, 1.0, 0.08 * a));
            self.draw_close_x_icon(dcx, dcy, 2.5, (0.86, 0.88, 0.93, a));
            self.hits.push(HitBox {
                rect: del_r,
                target: HitTarget::External(IslandAction::StockRemove(stock.code.clone())),
            });
        }
        if !self.stock_updated.is_empty() {
            self.surface.draw_text(
                &tr!("Updated {}").replace("{}", &self.stock_updated),
                &self.fmt_tiny,
                rect_f(x0 + pad + 2.0, plate.bottom + 4.0, inner_w * 0.65, 14.0),
                (0.56, 0.60, 0.66, a),
            );
        }
        if max_scroll > 0 {
            self.surface.draw_text(
                &format!("{}-{} / {}", self.stock_scroll + 1, self.stock_scroll + shown, watchlist.len()),
                &self.fmt_tiny_right,
                rect_f(plate.left, plate.bottom + 4.0, plate.right - plate.left, 14.0),
                (0.62, 0.66, 0.72, a),
            );
        }
    }

    /// 内嵌配置弹窗：AI 服务 / 自选股 / 预警 / K 线详情。
    fn draw_modal_overlay(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        expand_alpha: f32,
    ) {
        let a = expand_alpha.clamp(0.0, 1.0);
        // 暗化背景 + 拦截点击（K 线弹窗仅右上角 × 可关闭）
        self.surface.fill_rounded_rect(self.pill_rect, 18.0, (0.0, 0.0, 0.0, 0.55 * a));
        let is_detail_now = self.modal.as_ref().is_some_and(|m| m.kind == ModalKind::StockDetail);
        self.hits.push(HitBox {
            rect: self.pill_rect,
            target: if is_detail_now {
                HitTarget::ModalBlocker
            } else {
                HitTarget::ModalCancel
            },
        });

        let kind = self.modal.as_ref().map(|m| m.kind);
        let is_detail = kind == Some(ModalKind::StockDetail);
        let is_ai = kind == Some(ModalKind::AiService);
        let is_alert = kind == Some(ModalKind::StockAlert);
        let mw = (w - if is_detail { 16.0 } else { 44.0 }).max(200.0);
        let mh = if is_detail {
            372.0
        } else if is_alert {
            364.0
        } else if is_ai {
            320.0
        } else {
            218.0
        };
        let mx = x0 + (w - mw) * 0.5;
        let my = (y0 + (h - mh) * 0.5).max(y0 + CONTENT_TOP_OFFSET + 6.0);
        let card = rect_f(mx, my, mw, mh);
        // 卡片本身使用不透明底色，避免下拉框与底层内容透出
        self.surface.fill_rounded_rect(card, 18.0, (0.12, 0.13, 0.17, a));
        self.surface.stroke_rounded_rect(card, 18.0, 1.0, (1.0, 1.0, 1.0, 0.18 * a));

        let pad = 16.0;
        let ix = card.left + pad;
        let iw = card.right - card.left - pad * 2.0;
        let ms = self.modal.clone();
        let Some(ms) = ms else { return };

        let (title, subtitle): (String, String) = match ms.kind {
            ModalKind::AiService => (tr!("Add AI service").to_string(), tr!("Choose a provider and paste its API key").to_string()),
            ModalKind::StockAdd => (tr!("Add watchlist stocks").to_string(), tr!("Comma-separated codes, Chinese names or pinyin initials").to_string()),
            ModalKind::StockAlert => (tr!("Price alert").to_string(), tr!("Price limits + gain/loss % limits").to_string()),
            ModalKind::StockDetail => {
                let q = self.stock_quotes.get(&ms.primary);
                let name = q.map(|v| v.name.as_str()).filter(|s| !s.is_empty()).unwrap_or(ms.primary.as_str());
                let sub = if let Some(q) = q {
                    format!(
                        "{}  {:.2}  {:+.2}%  {:+.2}",
                        ms.primary, q.price, q.change_pct, q.change
                    )
                } else {
                    ms.primary.clone()
                };
                (format!("{} · {}", name, tr!("Stock detail")), sub)
            }
        };
        let detail_pos = if ms.kind == ModalKind::StockDetail {
            self.stock_watchlist.iter().position(|s| s.code == ms.primary)
        } else {
            None
        };
        let show_nav = ms.kind == ModalKind::StockDetail && self.stock_watchlist.len() > 1;
        let head_x = if show_nav { ix + 48.0 } else { ix };
        let head_w = iw - (head_x - ix) - 30.0;
        self.surface.draw_text(&title, &self.fmt_title, rect_f(head_x, card.top + 12.0, head_w, 20.0), (0.98, 0.99, 1.0, a));
        self.surface.draw_text(&subtitle, &self.fmt_tiny, rect_f(head_x, card.top + 34.0, iw - (head_x - ix), 14.0), (0.64, 0.68, 0.74, a));

        if show_nav {
            for (is_prev, nx) in [(true, ix), (false, ix + 24.0)] {
                let r = rect_f(nx, card.top + 12.0, 20.0, 22.0);
                let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, r));
                self.surface.draw_glass_button_capsule(
                    cfg, r, 7.0, GlassButtonStyle::DarkGlass,
                    if hov { 0.6 } else { 0.0 }, 0.0, a,
                );
                self.surface.draw_text(
                    if is_prev { "‹" } else { "›" },
                    &self.fmt_center, r, (0.90, 0.92, 0.97, a),
                );
                self.hits.push(HitBox {
                    rect: r,
                    target: if is_prev {
                        HitTarget::ModalKlinePrevStock
                    } else {
                        HitTarget::ModalKlineNextStock
                    },
                });
            }
            if let Some(p) = detail_pos {
                self.surface.draw_text(
                    &format!("{}/{}", p + 1, self.stock_watchlist.len()),
                    &self.fmt_tiny_right,
                    rect_f(card.right - 78.0, card.top + 38.0, 40.0, 13.0),
                    (0.58, 0.62, 0.70, a),
                );
            }
        }

        // 关闭 X
        let close_r = rect_f(card.right - 34.0, card.top + 12.0, 22.0, 22.0);
        let ccx = close_r.left + 11.0;
        let ccy = close_r.top + 11.0;
        self.draw_close_x_icon(ccx, ccy, 3.4, (0.86, 0.88, 0.93, a));
        self.hits.push(HitBox { rect: close_r, target: HitTarget::ModalCancel });

        if ms.kind == ModalKind::StockDetail {
            self.draw_stock_kline_modal(cfg, &ms, card, ix, iw, a);
            return;
        }

        let mut fy = card.top + 56.0;
        let field_h = 32.0;

        // AI 服务商下拉框（不透明、可滚轮滚动）
        if ms.kind == ModalKind::AiService {
            self.surface.draw_text(tr!("Provider"), &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
            fy += 15.0;
            let drop_r = rect_f(ix, fy, iw, field_h);
            let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, drop_r));
            self.surface.fill_rounded_rect(drop_r, 9.0, (0.18, 0.19, 0.24, a));
            self.surface.stroke_rounded_rect(drop_r, 9.0, 0.8, (1.0, 1.0, 1.0, 0.16 * a));
            if hov {
                self.surface.fill_rounded_rect(drop_r, 9.0, (1.0, 1.0, 1.0, 0.06 * a));
            }
            let prov = AiProvider::ALL[ms.provider_idx % AiProvider::ALL.len()];
            self.surface.draw_text(
                prov.display_name(),
                &self.fmt_sub,
                rect_f(drop_r.left + 10.0, drop_r.top, drop_r.right - drop_r.left - 30.0, field_h),
                (0.95, 0.96, 0.99, a),
            );
            self.surface.draw_line(drop_r.right - 18.0, fy + 13.0, drop_r.right - 13.0, fy + 18.0, 1.6, (0.82, 0.86, 0.92, a));
            self.surface.draw_line(drop_r.right - 13.0, fy + 18.0, drop_r.right - 8.0, fy + 13.0, 1.6, (0.82, 0.86, 0.92, a));
            self.hits.push(HitBox { rect: drop_r, target: HitTarget::ModalDropdownToggle });
            fy += field_h + 8.0;

            if ms.dropdown_open {
                let row_h = 26.0;
                let max_scroll = AiProvider::ALL.len().saturating_sub(AI_DROPDOWN_VISIBLE);
                let scroll = ms.provider_scroll.min(max_scroll);
                let list_h = AI_DROPDOWN_VISIBLE as f32 * row_h + 8.0;
                let list_r = rect_f(ix, fy - 4.0, iw, list_h);
                // 纯色不透明背景
                self.surface.fill_rounded_rect(list_r, 9.0, (0.14, 0.15, 0.20, a));
                self.surface.stroke_rounded_rect(list_r, 9.0, 1.0, (1.0, 1.0, 1.0, 0.26 * a));
                for vis in 0..AI_DROPDOWN_VISIBLE {
                    let idx = scroll + vis;
                    if idx >= AiProvider::ALL.len() {
                        break;
                    }
                    let p = AiProvider::ALL[idx];
                    let opt_r = rect_f(
                        list_r.left + 4.0,
                        list_r.top + 4.0 + vis as f32 * row_h,
                        list_r.right - list_r.left - 8.0,
                        row_h - 2.0,
                    );
                    let sel = idx == ms.provider_idx % AiProvider::ALL.len();
                    if sel {
                        self.surface.fill_rounded_rect(opt_r, 6.0, (0.86, 0.90, 1.0, 0.18 * a));
                    }
                    self.surface.draw_text(
                        p.display_name(),
                        &self.fmt_sub,
                        rect_f(opt_r.left + 8.0, opt_r.top, opt_r.right - opt_r.left - 54.0, opt_r.bottom - opt_r.top),
                        if sel { (1.0, 1.0, 1.0, a) } else { (0.88, 0.91, 0.96, a) },
                    );
                    let grp = if p.is_domestic() { tr!("Domestic") } else { tr!("International") };
                    self.surface.draw_text(
                        grp,
                        &self.fmt_tiny_right,
                        rect_f(opt_r.right - 54.0, opt_r.top + 5.0, 48.0, opt_r.bottom - opt_r.top - 5.0),
                        (0.52, 0.56, 0.64, a),
                    );
                    self.hits.push(HitBox { rect: opt_r, target: HitTarget::ModalProvider(idx) });
                }
                // 滚动条
                if max_scroll > 0 {
                    let sb_x = list_r.right - 5.0;
                    let sb_top = list_r.top + 6.0;
                    let sb_h = list_h - 12.0;
                    self.surface.fill_rounded_rect(
                        rect_f(sb_x, sb_top, 2.0, sb_h),
                        1.0,
                        (1.0, 1.0, 1.0, 0.12 * a),
                    );
                    let thumb_h = sb_h * (AI_DROPDOWN_VISIBLE as f32 / AiProvider::ALL.len() as f32);
                    let thumb_y = sb_top + (scroll as f32 / max_scroll as f32) * (sb_h - thumb_h);
                    self.surface.fill_rounded_rect(
                        rect_f(sb_x, thumb_y, 2.0, thumb_h.max(14.0)),
                        1.0,
                        (0.80, 0.85, 0.94, 0.75 * a),
                    );
                }
                fy += list_h + 8.0;
            }
            let key_label = tr!("API Key");
            self.surface.draw_text(key_label, &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
            fy += 15.0;
            self.draw_modal_input(cfg, rect_f(ix, fy, iw, field_h), &ms.primary, ms.focus == ModalField::Primary, ms.caret_epoch, ms.caret_on, a, true);
            self.hits.push(HitBox { rect: rect_f(ix, fy, iw, field_h), target: HitTarget::ModalKeyField });
            self.surface.draw_text(
                tr!("Ctrl+V to paste · Endpoint and model are built in"),
                &self.fmt_tiny,
                rect_f(ix, fy + field_h + 8.0, iw, 14.0),
                (0.58, 0.62, 0.70, a),
            );
        } else if ms.kind == ModalKind::StockAdd {
            self.surface.draw_text(tr!("Stock codes / names"), &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
            fy += 15.0;
            self.draw_modal_input(cfg, rect_f(ix, fy, iw, field_h), &ms.primary, ms.focus == ModalField::Primary, ms.caret_epoch, ms.caret_on, a, false);
            self.hits.push(HitBox { rect: rect_f(ix, fy, iw, field_h), target: HitTarget::ModalKeyField });
            self.surface.draw_text(
                tr!("Stock add hint"),
                &self.fmt_tiny,
                rect_f(ix, fy + field_h + 8.0, iw, 14.0),
                (0.58, 0.62, 0.70, a),
            );
        } else {
            // 预警：价格上限/下限 + 涨幅上限/跌幅下限，四行
            let fields = [
                (tr!("Upper limit"), ms.high.clone(), ModalField::High, HitTarget::ModalHighField),
                (tr!("Lower limit"), ms.low.clone(), ModalField::Low, HitTarget::ModalLowField),
                (tr!("Gain % limit"), ms.pct_up.clone(), ModalField::PctUp, HitTarget::ModalPctUpField),
                (tr!("Loss % limit"), ms.pct_down.clone(), ModalField::PctDown, HitTarget::ModalPctDownField),
            ];
            for (i, (label, value, field, target)) in fields.into_iter().enumerate() {
                if i > 0 {
                    fy += 2.0;
                }
                self.surface.draw_text(label, &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
                fy += 15.0;
                self.draw_modal_input(cfg, rect_f(ix, fy, iw, field_h), &value, ms.focus == field, ms.caret_epoch, ms.caret_on, a, false);
                self.hits.push(HitBox { rect: rect_f(ix, fy, iw, field_h), target });
                fy += field_h + 6.0;
            }
            // 全局复选框：勾选后涨跌幅预警同步到全部自选股
            let cb_r = rect_f(ix, fy + 2.0, 16.0, 16.0);
            let cb_hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, cb_r));
            self.surface.fill_rounded_rect(
                cb_r,
                4.0,
                if ms.global_pct { (0.92, 0.95, 1.0, 0.92 * a) } else { (1.0, 1.0, 1.0, if cb_hov { 0.18 } else { 0.08 } * a) },
            );
            self.surface.stroke_rounded_rect(cb_r, 4.0, 1.0, (1.0, 1.0, 1.0, 0.28 * a));
            if ms.global_pct {
                self.surface.draw_line(cb_r.left + 3.5, cb_r.top + 8.5, cb_r.left + 6.8, cb_r.top + 12.0, 1.7, (0.08, 0.09, 0.12, a));
                self.surface.draw_line(cb_r.left + 6.8, cb_r.top + 12.0, cb_r.left + 12.5, cb_r.top + 4.5, 1.7, (0.08, 0.09, 0.12, a));
            }
            self.surface.draw_text(
                tr!("Global gain/loss %"),
                &self.fmt_tiny,
                rect_f(cb_r.right + 8.0, fy + 2.0, iw - 26.0, 16.0),
                (0.80, 0.84, 0.90, a),
            );
            let cb_hit = rect_f(ix, fy, iw, 22.0);
            self.hits.push(HitBox { rect: cb_hit, target: HitTarget::ModalGlobalToggle });
        }

        // 底部按钮
        let by = card.bottom - 50.0;
        let cancel_r = rect_f(ix, by, 96.0, 34.0);
        let save_r = rect_f(card.right - pad - 110.0, by, 110.0, 34.0);
        for (r, primary, label, target) in [
            (cancel_r, false, tr!("Cancel"), HitTarget::ModalCancel),
            (save_r, true, if is_ai { tr!("Confirm") } else { tr!("Save") }, HitTarget::ModalConfirm),
        ] {
            let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, r));
            self.surface.draw_glass_button_capsule(
                cfg, r, 10.0,
                if primary { GlassButtonStyle::LightGlass } else { GlassButtonStyle::DarkGlass },
                if hov { 0.6 } else { 0.0 }, 0.0, a,
            );
            let col = if primary { (20.0/255.0, 22.0/255.0, 27.0/255.0, a) } else { (0.90, 0.92, 0.97, a) };
            self.surface.draw_text(label, &self.fmt_center, r, col);
            self.hits.push(HitBox { rect: r, target });
        }
    }

    /// 五档盘口宽度：按当前价格/成交量位数智能伸缩，默认紧凑，长数字自动加宽。
    fn order_book_panel_width(ob: &OrderBook) -> f32 {
        let max_price = ob
            .bids
            .iter()
            .chain(ob.asks.iter())
            .map(|l| l.price)
            .fold(0.0f32, f32::max);
        let max_vol = ob
            .bids
            .iter()
            .chain(ob.asks.iter())
            .map(|l| l.volume)
            .fold(0.0f32, f32::max);
        let price_chars = format!("{max_price:.2}").len() as f32;
        let vol_chars = format!("{}", max_vol.round() as i64).len() as f32;
        // 20px 标签 + 价格列 + 量列 + 左右留白
        (20.0 + price_chars * 6.4 + 8.0 + vol_chars * 6.4 + 8.0 + 12.0)
            .clamp(86.0, 136.0)
    }

    /// 股票详情弹窗：日/周/月/年 K 线蜡烛图 + 成交量 + 右侧五档买卖盘口。
    fn draw_stock_kline_modal(
        &mut self,
        cfg: &AppConfig,
        ms: &ModalState,
        card: D2D_RECT_F,
        ix: f32,
        iw: f32,
        a: f32,
    ) {
        let period = ms.kline_period;
        let key = (ms.primary.clone(), period);
        let bars_all = self.stock_kline.get(&key).cloned().unwrap_or_default();
        let zoom = self.kline_zoom.clamp(KLINE_ZOOM_MIN, KLINE_ZOOM_MAX);
        let bars = &bars_all[bars_all.len().saturating_sub(zoom)..];
        let loading = self.stock_kline_loading.as_ref() == Some(&key);
        let err = self.stock_detail_error.clone();

        let right_w = Self::order_book_panel_width(&self.stock_order_book);
        let left_w = (iw - right_w - 8.0).max(120.0);
        let right_x = ix + left_w + 8.0;

        let tab_y = card.top + 54.0;
        let tab_w = left_w / KlinePeriod::ALL.len() as f32;
        for (i, p) in KlinePeriod::ALL.iter().enumerate() {
            let r = rect_f(ix + i as f32 * tab_w, tab_y, tab_w - 4.0, 24.0);
            let active = *p == period;
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            self.surface.draw_glass_button_capsule(
                cfg,
                r,
                8.0,
                if active { GlassButtonStyle::LightGlass } else { GlassButtonStyle::DarkGlass },
                if hov && !active { 0.5 } else { 0.0 },
                0.0,
                a,
            );
            let col = if active { (20.0/255.0, 22.0/255.0, 27.0/255.0, a) } else { (0.88, 0.91, 0.96, a) };
            self.surface.draw_text(p.label(), &self.fmt_tiny_center, r, col);
            self.hits.push(HitBox {
                rect: r,
                target: HitTarget::ModalKlinePeriod(i),
            });
        }

        let chart_r = rect_f(ix, card.top + 84.0, left_w, card.bottom - card.top - 130.0);
        if period == KlinePeriod::Intraday {
            self.draw_intraday_modal(
                cfg, ms, card, ix, iw, chart_r, right_x, right_w, a, loading, &err,
            );
            return;
        }

        self.draw_glass_plate(chart_r, 10.0, a, 0.18);

        // 右侧五档盘口
        let ob_r = rect_f(right_x, tab_y, right_w, card.bottom - tab_y - 46.0);
        self.draw_order_book_panel(ob_r, a);

        if bars.is_empty() {
            let msg = if loading { tr!("Loading...") } else { tr!("No K-line data") };
            self.surface.draw_text(&msg, &self.fmt_center, chart_r, (0.72, 0.76, 0.82, a));
            if !loading {
                let retry_r = rect_f(chart_r.left + 40.0, chart_r.top + 40.0, 88.0, 28.0);
                self.surface.draw_glass_button_capsule(
                    cfg, retry_r, 8.0, GlassButtonStyle::DarkGlass, 0.0, 0.0, a,
                );
                self.surface.draw_text(tr!("Retry"), &self.fmt_center, retry_r, (0.90, 0.92, 0.97, a));
                self.hits.push(HitBox { rect: retry_r, target: HitTarget::ModalKlineRetry });
            }
            if let Some(e) = err {
                self.surface.draw_text(&e, &self.fmt_tiny, rect_f(ix, card.bottom - 40.0, iw, 14.0), (0.78, 0.62, 0.44, a));
            }
            return;
        }

        let vol_h = 34.0;
        let price_h = (chart_r.bottom - chart_r.top - vol_h - 10.0).max(40.0);
        let min_l = bars.iter().map(|b| b.low).fold(f32::INFINITY, f32::min);
        let max_h = bars.iter().map(|b| b.high).fold(f32::NEG_INFINITY, f32::max);
        let span = (max_h - min_l).max(0.01);
        let pad_p = span * 0.06;
        let lo = min_l - pad_p;
        let hi = max_h + pad_p;
        let y_of = |v: f32| -> f32 {
            chart_r.top + 6.0 + (1.0 - ((v - lo) / (hi - lo)).clamp(0.0, 1.0)) * (price_h - 10.0)
        };
        let max_vol = bars.iter().map(|b| b.volume).fold(0.0f32, f32::max).max(1.0);

        // 参考线
        for frac in [0.0, 0.5, 1.0] {
            let gy = chart_r.top + 6.0 + frac * (price_h - 10.0);
            self.surface.draw_line(chart_r.left + 4.0, gy, chart_r.right - 4.0, gy, 0.6, (1.0, 1.0, 1.0, 0.07 * a));
            let pv = hi - (hi - lo) * frac;
            self.surface.draw_text(
                &format!("{pv:.2}"),
                &self.fmt_tiny_right,
                rect_f(chart_r.left + 6.0, gy - 7.0, 58.0, 12.0),
                (0.58, 0.62, 0.68, 0.85 * a),
            );
        }

        let n = bars.len();
        let step = (chart_r.right - chart_r.left - 72.0) / n as f32;
        let body_w = (step * 0.64).clamp(1.4, 8.0);
        let x_start = chart_r.left + 66.0;
        let vol_top = chart_r.top + price_h + 4.0;
        let vol_base = chart_r.bottom - 4.0;
        for (i, b) in bars.iter().enumerate() {
            let cx = x_start + (i as f32 + 0.5) * step;
            let up = b.close >= b.open;
            let col = if up { (0.94, 0.32, 0.30, a) } else { (0.20, 0.78, 0.42, a) };
            let yh = y_of(b.high);
            let yl = y_of(b.low);
            self.surface.draw_line(cx, yh, cx, yl, 1.0, col);
            let yo = y_of(b.open);
            let yc = y_of(b.close);
            let top = yo.min(yc);
            let bh = (yc - yo).abs().max(1.2);
            self.surface.fill_rounded_rect(rect_f(cx - body_w * 0.5, top, body_w, bh), 0.8, col);
            let vh = (b.volume / max_vol) * (vol_base - vol_top - 2.0);
            self.surface.fill_rounded_rect(
                rect_f(cx - body_w * 0.5, vol_base - vh.max(1.0), body_w, vh.max(1.0)),
                0.6,
                (col.0, col.1, col.2, 0.55 * a),
            );
        }

        let last = bars.last().unwrap();
        let last_col = if last.close >= last.open {
            (0.94, 0.32, 0.30, a)
        } else {
            (0.20, 0.78, 0.42, a)
        };
        self.surface.draw_text(
            &format!("{}  开 {:.2}  高 {:.2}  低 {:.2}  收 {:.2}  {:+.2}%",
                last.date, last.open, last.high, last.low, last.close, last.change_pct),
            &self.fmt_tiny,
            rect_f(ix + 2.0, card.bottom - 40.0, left_w, 15.0),
            last_col,
        );
        self.surface.draw_text(
            &tr!("Wheel to zoom · {n} bars").replace("{n}", &n.to_string()),
            &self.fmt_tiny_right,
            rect_f(ix + 2.0, card.bottom - 22.0, iw - 4.0, 14.0),
            (0.56, 0.60, 0.66, a),
        );
        if let Some(e) = err {
            self.surface.draw_text(&e, &self.fmt_tiny_right, rect_f(right_x, card.bottom - 22.0, right_w, 14.0), (0.78, 0.62, 0.44, a));
        }
    }

    /// 右侧五档买卖盘口（K 线与分时共用）。
    fn draw_order_book_panel(&mut self, ob_r: D2D_RECT_F, a: f32) {
        let right_w = ob_r.right - ob_r.left;
        self.draw_glass_plate(ob_r, 10.0, a, 0.22);
        self.surface.draw_text(
            tr!("Order book"),
            &self.fmt_tiny_center,
            rect_f(ob_r.left, ob_r.top + 4.0, right_w, 14.0),
            (0.78, 0.82, 0.88, a),
        );
        let ob = &self.stock_order_book;
        let row_h = 23.0;
        let label_w = 20.0;
        let vol_w = (right_w - label_w - 12.0) * 0.42;
        let price_w = right_w - label_w - vol_w - 10.0;
        let vol_text = |v: f32| -> String {
            if v < 100.0 && v.fract() > 0.001 {
                format!("{v:.2}")
            } else {
                format!("{}", v.round() as i64)
            }
        };
        let mut ry = ob_r.top + 22.0;
        for i in (0..5).rev() {
            if let Some(lv) = ob.asks.get(i) {
                self.surface.draw_text(
                    &format!("{}{}", tr!("Ask"), 5 - i),
                    &self.fmt_tiny,
                    rect_f(ob_r.left + 4.0, ry, label_w, 16.0),
                    (0.78, 0.82, 0.88, a),
                );
                self.surface.draw_text(
                    &format!("{:.2}", lv.price),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.left + 4.0 + label_w, ry, price_w, 16.0),
                    (0.94, 0.34, 0.32, a),
                );
                self.surface.draw_text(
                    &vol_text(lv.volume),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.right - 4.0 - vol_w, ry, vol_w, 16.0),
                    (0.80, 0.84, 0.90, a),
                );
            }
            ry += row_h;
        }
        ry += 4.0;
        self.surface.draw_line(ob_r.left + 6.0, ry - 3.0, ob_r.right - 6.0, ry - 3.0, 0.7, (1.0, 1.0, 1.0, 0.12 * a));
        for i in 0..5 {
            if let Some(lv) = ob.bids.get(i) {
                self.surface.draw_text(
                    &format!("{}{}", tr!("Bid"), i + 1),
                    &self.fmt_tiny,
                    rect_f(ob_r.left + 4.0, ry, label_w, 16.0),
                    (0.78, 0.82, 0.88, a),
                );
                self.surface.draw_text(
                    &format!("{:.2}", lv.price),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.left + 4.0 + label_w, ry, price_w, 16.0),
                    (0.22, 0.80, 0.44, a),
                );
                self.surface.draw_text(
                    &vol_text(lv.volume),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.right - 4.0 - vol_w, ry, vol_w, 16.0),
                    (0.80, 0.84, 0.90, a),
                );
            }
            ry += row_h;
        }
    }

    /// 当日实时分时走势图：价格线 + 均价线 + 昨收基准 + 每分钟成交量，随行情实时刷新。
    fn draw_intraday_modal(
        &mut self,
        cfg: &AppConfig,
        ms: &ModalState,
        card: D2D_RECT_F,
        ix: f32,
        iw: f32,
        chart_r: D2D_RECT_F,
        right_x: f32,
        right_w: f32,
        a: f32,
        loading: bool,
        err: &Option<String>,
    ) {
        self.draw_glass_plate(chart_r, 10.0, a, 0.18);
        let ob_r = rect_f(right_x, card.top + 54.0, right_w, card.bottom - (card.top + 54.0) - 46.0);
        self.draw_order_book_panel(ob_r, a);

        let cached = self.stock_intraday.get(&ms.primary).cloned().unwrap_or_default();
        let mut timed: Vec<(usize, IntradayPoint)> = cached
            .points
            .iter()
            .filter_map(|p| trading_minute_slot(&p.time).map(|slot| (slot, p.clone())))
            .collect();
        timed.sort_by_key(|(slot, _)| *slot);
        timed.dedup_by_key(|(slot, _)| *slot);

        if timed.is_empty() {
            let msg = if loading { tr!("Loading...") } else { tr!("No K-line data") };
            self.surface.draw_text(&msg, &self.fmt_center, chart_r, (0.72, 0.76, 0.82, a));
            if !loading {
                let retry_r = rect_f(chart_r.left + 40.0, chart_r.top + 40.0, 88.0, 28.0);
                self.surface.draw_glass_button_capsule(
                    cfg, retry_r, 8.0, GlassButtonStyle::DarkGlass, 0.0, 0.0, a,
                );
                self.surface.draw_text(tr!("Retry"), &self.fmt_center, retry_r, (0.90, 0.92, 0.97, a));
                self.hits.push(HitBox { rect: retry_r, target: HitTarget::ModalKlineRetry });
            }
            if let Some(e) = err {
                self.surface.draw_text(&e, &self.fmt_tiny, rect_f(ix, card.bottom - 40.0, iw, 14.0), (0.78, 0.62, 0.44, a));
            }
            return;
        }

        // 固定在 09:30–11:30 / 13:00–15:00 共 240 分钟的真实时间轴上，上午数据只占左半边
        let last_slot = timed.last().unwrap().0;
        let span = self.intraday_zoom.clamp(30, 240);
        let start_slot = last_slot.saturating_sub(span - 1);
        let end_slot = (start_slot + span - 1).min(240).max(start_slot + 1);
        let points: Vec<(usize, IntradayPoint)> = timed
            .into_iter()
            .filter(|(slot, _)| *slot >= start_slot && *slot <= end_slot)
            .collect();
        let n = points.len();

        let vol_h = 34.0;
        let price_h = (chart_r.bottom - chart_r.top - vol_h - 10.0).max(40.0);
        let prev_close = if cached.prev_close > 0.0 {
            cached.prev_close
        } else {
            points[0].1.price
        };
        let max_dev = points
            .iter()
            .map(|(_, p)| (p.price - prev_close).abs().max((p.avg - prev_close).abs()))
            .fold(prev_close * 0.01, f32::max);
        let hi = prev_close + max_dev * 1.08;
        let lo = prev_close - max_dev * 1.08;
        let y_of = |v: f32| -> f32 {
            chart_r.top + 6.0 + (1.0 - ((v - lo) / (hi - lo).max(0.01)).clamp(0.0, 1.0)) * (price_h - 10.0)
        };
        let max_vol = points.iter().map(|(_, p)| p.volume).fold(0.0f32, f32::max).max(1.0);
        let x_start = chart_r.left + 54.0;
        let plot_w = (chart_r.right - x_start - 4.0).max(20.0);
        let slot_span = (end_slot - start_slot) as f32;
        let x_of = |slot: usize| -> f32 {
            x_start + (slot.saturating_sub(start_slot) as f32 / slot_span) * plot_w
        };

        // 昨收基准虚线 + 左侧涨跌幅刻度
        let base_y = y_of(prev_close);
        for frac in [0.0, 0.5, 1.0] {
            let gy = chart_r.top + 6.0 + frac * (price_h - 10.0);
            let pv = hi - (hi - lo) * frac;
            let pct = (pv / prev_close - 1.0) * 100.0;
            let col = if pct > 0.01 { (0.94, 0.34, 0.32, 0.65 * a) } else if pct < -0.01 { (0.20, 0.78, 0.42, 0.65 * a) } else { (0.72, 0.76, 0.82, 0.85 * a) };
            self.surface.draw_text(
                &format!("{:+.2}%", pct),
                &self.fmt_tiny_right,
                rect_f(chart_r.left + 2.0, gy - 7.0, 48.0, 12.0),
                col,
            );
            self.surface.draw_line(chart_r.left + 52.0, gy, chart_r.right - 4.0, gy, 0.5, (1.0, 1.0, 1.0, 0.06 * a));
        }
        self.surface.draw_line(chart_r.left + 52.0, base_y, chart_r.right - 4.0, base_y, 0.8, (0.80, 0.84, 0.90, 0.38 * a));

        let vol_top = chart_r.top + price_h + 4.0;
        let vol_base = chart_r.bottom - 4.0;
        let bar_w = ((plot_w / slot_span) * 0.85).max(1.0).min(4.0);

        // 午间休市分隔线（11:30 / 13:00）
        if start_slot <= 120 && end_slot >= 120 {
            let mid_x = x_of(120);
            self.surface.draw_line(mid_x, chart_r.top + 4.0, mid_x, vol_base, 0.7, (1.0, 1.0, 1.0, 0.14 * a));
        }

        // 分时价格线（红涨绿跌）与均价线（黄）
        for i in 1..n {
            let (s0, p0) = &points[i - 1];
            let (s1, p1) = &points[i];
            let x0 = x_of(*s0);
            let x1 = x_of(*s1);
            let up = p1.price >= prev_close;
            let col = if up { (0.94, 0.34, 0.32, a) } else { (0.20, 0.78, 0.42, a) };
            self.surface.draw_line(x0, y_of(p0.price), x1, y_of(p1.price), 1.6, col);
            self.surface.draw_line(x0, y_of(p0.avg), x1, y_of(p1.avg), 1.0, (0.96, 0.78, 0.28, 0.9 * a));
        }
        if n == 1 {
            let y = y_of(points[0].1.price);
            let x = x_of(points[0].0);
            self.surface.draw_line(x - 4.0, y, x + 4.0, y, 2.0, (0.94, 0.34, 0.32, a));
        }
        // 分时成交量柱
        for (i, (slot, p)) in points.iter().enumerate() {
            let cx = x_of(*slot);
            let vh = (p.volume / max_vol) * (vol_base - vol_top - 2.0);
            let prev = if i > 0 { points[i - 1].1.price } else { prev_close };
            let col = if p.price >= prev { (0.94, 0.34, 0.32, 0.62 * a) } else { (0.20, 0.78, 0.42, 0.62 * a) };
            self.surface.fill_rounded_rect(
                rect_f(cx - bar_w * 0.5, vol_base - vh.max(1.0), bar_w, vh.max(1.0)),
                0.5,
                col,
            );
        }
        // 时间刻度：只在可见范围内绘制，避免上午数据被标到 15:00
        for (slot, label) in [(0usize, "09:30"), (120, "11:30/13:00"), (240, "15:00")] {
            if slot < start_slot || slot > end_slot {
                continue;
            }
            let tx = x_of(slot);
            let align_x = if slot == 0 { tx - 4.0 } else if slot == 240 { tx - 52.0 } else { tx - 26.0 };
            self.surface.draw_text(
                label,
                &self.fmt_tiny,
                rect_f(align_x, vol_base + 1.0, 56.0, 12.0),
                (0.54, 0.58, 0.66, a),
            );
        }

        let last = &points.last().unwrap().1;
        let pct = (last.price / prev_close - 1.0) * 100.0;
        let last_col = if pct >= 0.0 { (0.94, 0.34, 0.32, a) } else { (0.20, 0.78, 0.42, a) };
        self.surface.draw_text(
            &format!("{}  现价 {:.2}  均价 {:.2}  {:+.2}%",
                last.time, last.price, last.avg, pct),
            &self.fmt_tiny,
            rect_f(ix + 2.0, card.bottom - 40.0, chart_r.right - chart_r.left, 15.0),
            last_col,
        );
        self.surface.draw_text(
            &tr!("Wheel to zoom · {n} mins").replace("{n}", &n.to_string()),
            &self.fmt_tiny_right,
            rect_f(ix + 2.0, card.bottom - 22.0, iw - 4.0, 14.0),
            (0.56, 0.60, 0.66, a),
        );
        if let Some(e) = err {
            self.surface.draw_text(&e, &self.fmt_tiny_right, rect_f(right_x, card.bottom - 22.0, right_w, 14.0), (0.78, 0.62, 0.44, a));
        }
    }

    fn draw_modal_input(
        &mut self,
        cfg: &AppConfig,
        r: D2D_RECT_F,
        value: &str,
        focused: bool,
        caret_epoch: Instant,
        caret_on: bool,
        alpha: f32,
        secret: bool,
    ) {
        self.surface.fill_rounded_rect(r, 9.0, (0.0, 0.0, 0.0, 0.34 * alpha));
        self.surface.stroke_rounded_rect(
            r, 9.0, 1.0,
            if focused { (0.55, 0.72, 0.98, 0.75 * alpha) } else { (1.0, 1.0, 1.0, 0.10 * alpha) },
        );
        let shown = if secret {
            "*".repeat(value.chars().count().min(40))
        } else {
            value.to_string()
        };
        self.surface.draw_text(&shown, &self.fmt_sub, rect_f(r.left + 10.0, r.top, r.right - r.left - 18.0, r.bottom - r.top), (0.95, 0.96, 0.99, alpha));
        if focused && caret_on && ((caret_epoch.elapsed().as_millis() / 530) % 2 == 0) {
            let tx = r.left + 10.0 + shown.chars().count() as f32 * 6.6;
            self.surface.draw_line(tx.min(r.right - 8.0), r.top + 7.0, tx.min(r.right - 8.0), r.bottom - 7.0, 1.2, (0.90, 0.93, 0.98, alpha));
        }
        let _ = cfg;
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
            tr!("Focus"),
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
        let url = provider.dashboard_url();
        let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let ok = unsafe {
            ShellExecuteW(
                HWND::default(),
                w!("open"),
                windows::core::PCWSTR(wide.as_ptr()),
                None,
                None,
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        }
        .0 as isize
            > 32;
        if !ok {
            launch_target(url);
        }
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 本地时间 HH:MM:SS（精确到秒），用于股票页顶部时钟
fn format_local_hms() -> String {
    let st = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
}

/// 红涨绿跌的统一判定：0% 显示为红色，因此计入「涨」，
/// 与自选股行颜色、▲/▼ 统计保持一致。
fn stock_change_is_up(change_pct: f32) -> bool {
    change_pct >= 0.0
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
        return tr!("Just now").into();
    }
    let delta = now_unix.saturating_sub(received_unix);
    if delta < 60 {
        tr!("Just now").into()
    } else if delta < 3600 {
        tr!("{}m ago").replace("{}", &(delta / 60).to_string())
    } else if delta < 86_400 {
        tr!("{}h ago").replace("{}", &(delta / 3600).to_string())
    } else {
        tr!("{}d ago").replace("{}", &(delta / 86_400).to_string())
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

fn expanded_height_for_page(
    page: IslandPage,
    output_picker_open: bool,
    output_count: usize,
) -> f32 {
    let base = match page {
        IslandPage::Media => MEDIA_EXPANDED_H,
        IslandPage::Memo => NOTIF_EXPANDED_H,
        IslandPage::Search => SEARCH_EXPANDED_H,
        IslandPage::Shelf => SHELF_EXPANDED_H,
        IslandPage::Weather => WEATHER_EXPANDED_H,
        IslandPage::Ai => AI_EXPANDED_H,
        IslandPage::Stock => STOCK_EXPANDED_H,
        IslandPage::Timer => TIMER_EXPANDED_H,
    };
    if page == IslandPage::Media && output_picker_open {
        let rows = output_count.clamp(1, 4) as f32;
        let drawer_h = 30.0 + rows * 34.0 + 12.0;
        (base + drawer_h).min(ISLAND_HOST_H as f32 - TOP_MARGIN)
    } else {
        base
    }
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

fn upper_settings_button_rect(x0: f32, y0: f32, w: f32) -> D2D_RECT_F {
    rect_f(
        x0 + w - UPPER_HEADER_SIDE_PAD - UPPER_SETTINGS_BTN_SIZE,
        y0 + UPPER_TABS_TOP_OFFSET,
        UPPER_SETTINGS_BTN_SIZE,
        UPPER_SETTINGS_BTN_SIZE,
    )
}

fn upper_tabs_track_rect(x0: f32, y0: f32, w: f32) -> D2D_RECT_F {
    let gear_left = x0 + w - UPPER_HEADER_SIDE_PAD - UPPER_SETTINGS_BTN_SIZE;
    let left = x0 + UPPER_HEADER_SIDE_PAD;
    let right = gear_left - UPPER_HEADER_GAP;
    rect_f(
        left,
        y0 + UPPER_TABS_TOP_OFFSET,
        (right - left).max(0.0),
        UPPER_TABS_H,
    )
}

fn upper_tab_slot_rect(x0: f32, y0: f32, w: f32, idx: usize, count: usize) -> D2D_RECT_F {
    let track_r = upper_tabs_track_rect(x0, y0, w);
    let inner_x = track_r.left + 3.0;
    let inner_w = (track_r.right - track_r.left - 6.0).max(7.0);
    let slot_w = inner_w / count.max(1) as f32;
    let slot_h = UPPER_TABS_H - 6.0;
    let slot_y = track_r.top + 3.0;
    rect_f(inner_x + idx as f32 * slot_w, slot_y, slot_w, slot_h)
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

fn temp_range_bar_fraction(low: i32, high: i32, week_min: i32, week_max: i32) -> (f32, f32) {
    let span = (week_max - week_min) as f32;
    if span <= 0.0 {
        return (0.0, 1.0);
    }
    let lo = ((low.min(high) - week_min) as f32 / span).clamp(0.0, 1.0);
    let hi = ((high.max(low) - week_min) as f32 / span).clamp(lo, 1.0);
    (lo, hi)
}

/// 将内置的 "Acc 1" 槽位标签按界面语言显示（中文为「账户 1」），存储层仍保留原标签。
fn display_account_label(label: &str) -> String {
    if let Some(num) = label.strip_prefix("Acc ") {
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            return tr!("Account {}").replace("{}", num);
        }
    }
    label.to_string()
}

fn account_chip_base_width(slot: &AccountSlot) -> f32 {
    let label = display_account_label(&slot.label);
    (label.chars().count() as f32 * 8.6 + 18.0).clamp(48.0, 96.0)
}

/// AI 服务横排胶囊：单行可容纳的个数（宽度自适应，至少 1 个）。
const AI_CHIP_W: f32 = 128.0;
const AI_CHIP_GAP: f32 = 6.0;
fn ai_chip_visible_count(inner_w: f32) -> usize {
    (((inner_w + AI_CHIP_GAP) / (AI_CHIP_W + AI_CHIP_GAP)).floor() as usize).max(1)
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

/// Toggles a memo id in the multi-select list; returns true when now selected.
fn toggle_memo_selection(selected: &mut Vec<u64>, id: u64) -> bool {
    if let Some(pos) = selected.iter().position(|&x| x == id) {
        selected.remove(pos);
        false
    } else {
        selected.push(id);
        true
    }
}

/// Drops selected ids that no longer exist (deleted in the detail dialog or
/// from disk), so the header trash button never counts phantom selections.
fn prune_memo_selection(selected: &mut Vec<u64>, memos: &[Memo]) {
    selected.retain(|id| memos.iter().any(|m| m.id == *id));
}

/// Row hit layout shared by drawing and hit-testing: the row opens the detail
/// dialog, the leading circle toggles multi-select, and the trailing X deletes
/// this single memo. Icons are pushed after the row so the reverse scan in
/// `resolve_island_click` gives them priority over the row body.
fn push_memo_row_hits(
    hits: &mut Vec<HitBox>,
    card_r: D2D_RECT_F,
    vp_r: D2D_RECT_F,
    id: u64,
) -> (D2D_RECT_F, D2D_RECT_F) {
    let check_r = rect_f(card_r.left + 6.0, card_r.top + 7.0, 28.0, 28.0);
    let del_r = rect_f(card_r.right - 28.0, card_r.top + 10.0, 20.0, 20.0);
    let open_r = rect_f(
        card_r.left + 34.0,
        card_r.top,
        ((card_r.right - card_r.left) - 64.0).max(24.0),
        card_r.bottom - card_r.top,
    );
    if let Some(r) = clip_hit_rect(open_r, vp_r) {
        hits.push(HitBox {
            rect: r,
            target: HitTarget::External(IslandAction::OpenMemoDetail(id)),
        });
    }
    if let Some(r) = clip_hit_rect(check_r, vp_r) {
        hits.push(HitBox {
            rect: r,
            target: HitTarget::SelectMemo(id),
        });
    }
    if let Some(r) = clip_hit_rect(del_r, vp_r) {
        hits.push(HitBox {
            rect: r,
            target: HitTarget::DeleteMemo(id),
        });
    }
    (check_r, del_r)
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
        if _expanded {
            return None;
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

fn compact_mode_shows_idle_pill(
    has_toast: bool,
    timer_running: bool,
    show_idle_timer: bool,
    page: IslandPage,
    media_has_session: bool,
    show_idle_media: bool,
    show_idle_weather: bool,
) -> bool {
    !(has_toast || (timer_running && show_idle_timer))
        && ((page == IslandPage::Media && !(media_has_session && show_idle_media))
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
            || (page == IslandPage::Media && !(media_has_session && show_idle_media))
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

fn weather_header_button_rects(
    x0: f32,
    content_y: f32,
    w: f32,
    is_custom: bool,
) -> (Option<D2D_RECT_F>, D2D_RECT_F, D2D_RECT_F) {
    let ref_r = rect_f(x0 + w - 16.0 - 24.0, content_y + 4.0, 24.0, 24.0);
    let search_r = rect_f(ref_r.left - 6.0 - 24.0, content_y + 4.0, 24.0, 24.0);
    let auto_r = if is_custom {
        Some(rect_f(
            search_r.left - 6.0 - 24.0,
            content_y + 4.0,
            24.0,
            24.0,
        ))
    } else {
        None
    };
    (auto_r, search_r, ref_r)
}

fn weather_header_hero_geometry(
    x0: f32,
    content_y: f32,
    w: f32,
    is_custom: bool,
) -> (f32, f32, f32, f32, f32, D2D_RECT_F) {
    let pad = 16.0;
    let (auto_opt, search_r, _) = weather_header_button_rects(x0, content_y, w, is_custom);
    let buttons_left = auto_opt.map(|r| r.left).unwrap_or(search_r.left);
    let temp_w = if is_custom { 66.0 } else { 72.0 };
    let temp_r = rect_f(buttons_left - 8.0 - temp_w, content_y + 6.0, temp_w, 48.0);
    let hero_icon_scale = if is_custom { 1.28 } else { 1.44 };
    let hero_icon_cx = temp_r.left - if is_custom { 16.0 } else { 18.0 };
    let left_limit = hero_icon_cx - if is_custom { 22.0 } else { 24.0 };
    let city_x = if is_custom { x0 + pad + 15.0 } else { x0 + pad };
    let city_w = (left_limit - city_x).max(60.0);
    let sub_w = (left_limit - (x0 + pad)).max(80.0);
    (city_x, city_w, sub_w, hero_icon_cx, hero_icon_scale, temp_r)
}

fn weather_search_layout_rects(
    x0: f32,
    content_y: f32,
    w: f32,
) -> (D2D_RECT_F, D2D_RECT_F, f32) {
    let pad = 16.0;
    let strip_w = (w - pad * 2.0).max(80.0);
    let input_r = rect_f(x0 + pad, content_y + 62.0, strip_w, 34.0);
    let clear_r = rect_f(input_r.right - 29.0, input_r.top + 6.0, 22.0, 22.0);
    let list_y = input_r.bottom + 8.0;
    (input_r, clear_r, list_y)
}

fn weather_search_row_rect(x0: f32, content_y: f32, w: f32, idx: usize) -> D2D_RECT_F {
    let pad = 16.0;
    let strip_w = (w - pad * 2.0).max(80.0);
    let (_, _, list_y) = weather_search_layout_rects(x0, content_y, w);
    let ry = list_y + idx as f32 * (WEATHER_SEARCH_ROW_H + WEATHER_SEARCH_ROW_GAP);
    rect_f(x0 + pad, ry, strip_w, WEATHER_SEARCH_ROW_H)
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

    #[test]
    fn display_account_label_localizes_default_slots() {
        assert_eq!(display_account_label("Acc 1"), tr!("Account {}").replace("{}", "1"));
        assert_eq!(display_account_label("Acc 2"), tr!("Account {}").replace("{}", "2"));
        assert_eq!(display_account_label("My Key"), "My Key");
    }

    #[test]
    fn ai_chips_fit_multiple_providers_in_one_row() {
        assert_eq!(ai_chip_visible_count(EXPANDED_W - 32.0), 3);
        assert_eq!(ai_chip_visible_count(200.0), 1);
        assert_eq!(ai_chip_visible_count(600.0), 4);
    }

    fn make_notif(id: i64, app: &str, title: &str, body: &str, unix: u64) -> SystemNotification {
        SystemNotification {
            id,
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
    fn page_order_and_indices_match_8_tab_upper_spec() {
        assert_eq!(IslandPage::ALL.len(), 8);
        assert_eq!(page_index_of(IslandPage::Media), 0);
        assert_eq!(page_index_of(IslandPage::Memo), 1);
        assert_eq!(page_index_of(IslandPage::Search), 2);
        assert_eq!(page_index_of(IslandPage::Shelf), 3);
        assert_eq!(IslandPage::SHELF_INDEX, 3);
        assert_eq!(page_index_of(IslandPage::Weather), 4);
        assert_eq!(page_index_of(IslandPage::Ai), 5);
        assert_eq!(page_index_of(IslandPage::Stock), 6);
        assert_eq!(page_index_of(IslandPage::Timer), 7);
    }

    #[test]
    fn memo_search_stock_pages_follow_placement_and_content() {
        let mut cfg = AppConfig::default();
        cfg.widget_memo = WidgetPlacement::Off;
        cfg.widget_search = WidgetPlacement::Dock;
        cfg.widget_stock = WidgetPlacement::Off;
        let pages = visible_island_pages(&cfg, 2, false, 1);
        assert!(!pages.contains(&IslandPage::Memo));
        assert!(!pages.contains(&IslandPage::Search));
        assert!(!pages.contains(&IslandPage::Stock));

        cfg.widget_memo = WidgetPlacement::Dock;
        cfg.widget_stock = WidgetPlacement::Dock;
        let pages = visible_island_pages(&cfg, 2, false, 1);
        assert!(pages.contains(&IslandPage::Memo));
        assert!(!pages.contains(&IslandPage::Search));
        assert!(pages.contains(&IslandPage::Stock));

        let pages = visible_island_pages(&cfg, 0, true, 0);
        assert!(!pages.contains(&IslandPage::Memo));
        assert!(pages.contains(&IslandPage::Search));
        assert!(!pages.contains(&IslandPage::Stock));

        cfg.widget_memo = WidgetPlacement::Island;
        cfg.widget_search = WidgetPlacement::Both;
        cfg.widget_stock = WidgetPlacement::Both;
        let pages = visible_island_pages(&cfg, 0, false, 0);
        assert!(pages.contains(&IslandPage::Memo));
        assert!(pages.contains(&IslandPage::Search));
        assert!(pages.contains(&IslandPage::Stock));
    }

    #[test]
    fn upper_tab_bar_bounds_and_hit_testing_cover_all_7_pages_inside_top_header() {
        let x0 = (ISLAND_HOST_W as f32 - EXPANDED_W) * 0.5;
        let y0 = TOP_MARGIN;
        let track_r = upper_tabs_track_rect(x0, y0, EXPANDED_W);

        // Strictly inside top y0..y0+46
        let gear_r = upper_settings_button_rect(x0, y0, EXPANDED_W);
        assert!(track_r.top >= y0 + 10.0);
        assert!(track_r.bottom <= y0 + 46.0);
        assert!(track_r.left >= x0 + UPPER_HEADER_SIDE_PAD);
        assert!(track_r.right <= gear_r.left - UPPER_HEADER_GAP + 0.01);

        let pill = rect_f(x0, y0, EXPANDED_W, MEDIA_EXPANDED_H);
        let mut hits = Vec::new();
        let mut prev_right = track_r.left;
        for i in 0..IslandPage::ALL.len() {
            let slot_r = upper_tab_slot_rect(x0, y0, EXPANDED_W, i, IslandPage::ALL.len());
            assert!(slot_r.top >= track_r.top && slot_r.bottom <= track_r.bottom);
            assert!(slot_r.left >= prev_right - 0.01);
            assert!(slot_r.right <= track_r.right + 0.01);
            prev_right = slot_r.right;
            hits.push(HitBox {
                rect: slot_r,
                target: HitTarget::External(IslandAction::SelectPage(i)),
            });
        }

        // Every one of the 7 tabs is clickable in the upper bar
        for i in 0..IslandPage::ALL.len() {
            let slot_r = upper_tab_slot_rect(x0, y0, EXPANDED_W, i, IslandPage::ALL.len());
            let cx = (slot_r.left + slot_r.right) * 0.5;
            let cy = (slot_r.top + slot_r.bottom) * 0.5;
            assert!(cy < y0 + 46.0);
            assert!(matches!(
                resolve_island_click(cx, cy, true, false, false, pill, &hits),
                Some(HitTarget::External(IslandAction::SelectPage(idx))) if idx == i
            ));
        }
    }

    #[test]
    fn upper_settings_gear_button_bounds_no_overlap_and_emits_open_app_settings() {
        let x0 = (ISLAND_HOST_W as f32 - EXPANDED_W) * 0.5;
        let y0 = TOP_MARGIN;
        let track_r = upper_tabs_track_rect(x0, y0, EXPANDED_W);
        let gear_r = upper_settings_button_rect(x0, y0, EXPANDED_W);

        // 32x32 circular button strictly inside upper header (x0..x0+w, y0..y0+46)
        assert!((gear_r.right - gear_r.left - 32.0).abs() < 0.01);
        assert!((gear_r.bottom - gear_r.top - 32.0).abs() < 0.01);
        assert!((gear_r.left - (x0 + EXPANDED_W - 12.0 - 32.0)).abs() < 0.01);
        assert!(gear_r.left >= x0 && gear_r.right <= x0 + EXPANDED_W);
        assert!(gear_r.top >= y0 + 10.0 && gear_r.bottom <= y0 + 46.0);

        // Clean 8px gap between 7-tab GlassTabs bar (x0+12 .. gear_left-8) and gear button
        assert!((track_r.left - (x0 + 12.0)).abs() < 0.01);
        assert!((track_r.right - (gear_r.left - 8.0)).abs() < 0.01);
        assert!(track_r.right < gear_r.left);

        // Must not overlap any of the 7 tab rects
        let mut hits = Vec::new();
        for i in 0..IslandPage::ALL.len() {
            let slot_r = upper_tab_slot_rect(x0, y0, EXPANDED_W, i, IslandPage::ALL.len());
            let overlaps = slot_r.left < gear_r.right
                && slot_r.right > gear_r.left
                && slot_r.top < gear_r.bottom
                && slot_r.bottom > gear_r.top;
            assert!(
                !overlaps,
                "Settings gear rect must not overlap tab slot {i}"
            );
            hits.push(HitBox {
                rect: slot_r,
                target: HitTarget::External(IslandAction::SelectPage(i)),
            });
        }
        hits.push(HitBox {
            rect: gear_r,
            target: HitTarget::External(IslandAction::OpenAppSettings),
        });

        // Clicking gear button emits IslandAction::OpenAppSettings
        let pill = rect_f(x0, y0, EXPANDED_W, MEDIA_EXPANDED_H);
        let gcx = (gear_r.left + gear_r.right) * 0.5;
        let gcy = (gear_r.top + gear_r.bottom) * 0.5;
        assert!(matches!(
            resolve_island_click(gcx, gcy, true, false, false, pill, &hits),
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
        // 已展开时点空白处不做任何事(避免误触收起);收起状态下点空白处才是 ToggleExpand。
        assert!(resolve_island_click(30.0, 20.0, true, false, false, pill, &hits).is_none());
        assert!(matches!(
            resolve_island_click(30.0, 20.0, false, false, false, pill, &hits),
            Some(HitTarget::External(IslandAction::ToggleExpand))
        ));
        // 有通知条时,点空白处是关掉通知条。
        assert!(matches!(
            resolve_island_click(30.0, 20.0, true, true, false, pill, &hits),
            Some(HitTarget::External(IslandAction::DismissToast))
        ));
    }

    #[test]
    fn temp_range_bar_fraction_handles_normal_equal_and_clamped_ranges() {
        let (lo, hi) = temp_range_bar_fraction(25, 31, 20, 35);
        assert!((lo - 5.0 / 15.0).abs() < 1e-5);
        assert!((hi - 11.0 / 15.0).abs() < 1e-5);
        assert_eq!(temp_range_bar_fraction(28, 28, 28, 28), (0.0, 1.0));
        assert_eq!(temp_range_bar_fraction(10, 50, 20, 30), (0.0, 1.0));
        let (lo2, hi2) = temp_range_bar_fraction(30, 24, 20, 40);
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
    fn weather_search_layout_and_header_buttons_never_overlap_or_clip_under_upper_tabs() {
        let x0 = (ISLAND_HOST_W as f32 - EXPANDED_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let pill_bottom = y0 + WEATHER_EXPANDED_H;

        for is_custom in [false, true] {
            let (auto_opt, search_r, ref_r) =
                weather_header_button_rects(x0, content_y, EXPANDED_W, is_custom);
            assert_eq!(auto_opt.is_some(), is_custom);
            assert!(search_r.right < ref_r.left);
            assert!(search_r.top >= content_y);
            if let Some(auto_r) = auto_opt {
                assert!(auto_r.right < search_r.left);
            }
            let (city_x, city_w, _sub_w, hero_icon_cx, _scale, temp_r) =
                weather_header_hero_geometry(x0, content_y, EXPANDED_W, is_custom);
            let leftmost_btn = auto_opt.map(|r| r.left).unwrap_or(search_r.left);
            assert!(temp_r.right < leftmost_btn);
            assert!(hero_icon_cx < temp_r.left);
            assert!(city_x + city_w < hero_icon_cx);
        }

        let (input_r, clear_r, list_y) = weather_search_layout_rects(x0, content_y, EXPANDED_W);
        assert!(input_r.top >= content_y + 60.0);
        assert!(clear_r.left > input_r.left && clear_r.right < input_r.right);
        assert!(list_y > input_r.bottom);

        for idx in 0..5 {
            let row_r = weather_search_row_rect(x0, content_y, EXPANDED_W, idx);
            assert_eq!(row_r.bottom - row_r.top, WEATHER_SEARCH_ROW_H);
            assert!(
                row_r.bottom <= pill_bottom - 10.0,
                "row {idx} bottom ({}) must fit inside pill ({pill_bottom})",
                row_r.bottom
            );
        }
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

        let notif = make_notif(42, "Discord", "Alice", "Queued banner", 1700);
        {
            let mut feed = NotifFeedState {
                notif_history: &mut notif_history,
                next_notif_seq: &mut next_notif_seq,
                notif_scroll_spring: &mut notif_scroll_spring,
                notif_max_scroll: &mut notif_max_scroll,
                toast: &mut toast,
                notif_hover_anchor: &mut notif_hover_anchor,
            };
            assert!(feed.record_notification(&notif, false, None));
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
        let notif2 = make_notif(43, "Slack", "Bob", "Interrupted banner", 1701);
        let mut feed = NotifFeedState {
            notif_history: &mut notif_history,
            next_notif_seq: &mut next_notif_seq,
            notif_scroll_spring: &mut notif_scroll_spring,
            notif_max_scroll: &mut notif_max_scroll,
            toast: &mut toast,
            notif_hover_anchor: &mut notif_hover_anchor,
        };
        assert!(feed.record_notification(&notif2, false, None));
        let seq_id = feed.notif_history.front().unwrap().seq_id;
        feed.notif_history.retain(|e| e.seq_id != seq_id);
        assert!(feed.notif_history.is_empty());

        feed.post_notification(&notif2, false, Instant::now());
        assert!(feed.notif_history.is_empty());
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
        assert_eq!(p_in.hud_kind, HudKind::Power { charging: true });
        assert_eq!(p_in.title, "Charging");
        assert_eq!(p_in.subtitle, "Power adapter connected");
        assert!(p_in.is_power() && p_in.is_charging());
        assert_eq!(p_in.accent, (0.24, 0.84, 0.52));

        let p_full = build_power_toast(PowerEvent::PluggedIn(100), base);
        assert_eq!(p_full.hud_kind, HudKind::Power { charging: true });
        assert_eq!(p_full.title, "Fully Charged");
        assert_eq!(p_full.subtitle, "Connected to power");
        assert!(p_full.is_power() && p_full.is_charging());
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
        let color = build_color_toast(0x26, 0x84, 0xFF, "#2684FF", true, base);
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

        let color_busy = build_color_toast(0x26, 0x84, 0xFF, "#2684FF", false, base);
        assert_eq!(color_busy.subtitle, "Saved to Shelf (Clipboard busy)");

        let dark_color = build_color_toast(0, 0, 0, "#000000", true, base);
        assert_eq!(
            dark_color.hud_kind,
            HudKind::ColorPick { r: 0, g: 0, b: 0 }
        );
        assert!(dark_color.accent.0 > 0.4 && dark_color.accent.1 > 0.4 && dark_color.accent.2 > 0.4);

        let navy_color = build_color_toast(10, 22, 42, "#0A162A", true, base);
        assert!(navy_color.accent.2 > navy_color.accent.0);
        assert!(navy_color.accent.2 > 0.25);

        // Snip HUD
        let snip = build_snip_toast(1920, 1080, true, base);
        assert_eq!(snip.hud_kind, HudKind::Snip);
        assert_eq!(snip.title, "Snip Copied");
        assert_eq!(snip.subtitle, "1920 × 1080 · Saved to Shelf");
        assert_eq!(snip.accent, (0.42, 0.76, 1.0));
        assert_eq!(snip.expires_at, base + Duration::from_millis(2200));

        let snip_busy = build_snip_toast(1920, 1080, false, base);
        assert_eq!(snip_busy.title, "Snip Saved");
        assert_eq!(snip_busy.subtitle, "Saved to Shelf (Clipboard busy)");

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

        // Expanded height adapts for 0..=6 devices and strictly fits inside ISLAND_HOST_H - TOP_MARGIN
        for count in 0..=6 {
            let h = expanded_height_for_page(IslandPage::Media, true, count);
            let rows = count.clamp(1, 4) as f32;
            // 抽屉高度会被夹到"岛宿主高度 - 上边距"以内,所以期望值是取 min 之后的结果。
            let unclamped = MEDIA_EXPANDED_H + 30.0 + rows * 34.0 + 12.0;
            let limit = ISLAND_HOST_H as f32 - TOP_MARGIN;
            assert_eq!(h, unclamped.min(limit));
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

        // OCR HUD: with text (copied)
        let ocr_ok = build_ocr_toast(14, "Hello world from OCR", true, base);
        assert_eq!(ocr_ok.hud_kind, HudKind::Ocr);
        assert_eq!(ocr_ok.title, "Extracted 14 words");
        assert_eq!(ocr_ok.subtitle, "Hello world from OCR");
        assert_eq!(ocr_ok.accent, (0.46, 0.80, 1.0));
        assert_eq!(ocr_ok.expires_at, base + Duration::from_millis(2400));

        // OCR HUD: with text (copied, empty preview fallback)
        let ocr_empty_preview = build_ocr_toast(3, "   ", true, base);
        assert_eq!(ocr_empty_preview.title, "Extracted 3 words");
        assert_eq!(ocr_empty_preview.subtitle, "Copied & saved to Shelf");

        // OCR HUD: clipboard busy
        let ocr_busy = build_ocr_toast(7, "Ignored", false, base);
        assert_eq!(ocr_busy.hud_kind, HudKind::Ocr);
        assert_eq!(ocr_busy.title, "Text Saved to Shelf");
        assert_eq!(ocr_busy.subtitle, "Clipboard busy · Saved to Shelf");
        assert_eq!(ocr_busy.accent, (0.46, 0.80, 1.0));
        assert_eq!(ocr_busy.expires_at, base + Duration::from_millis(2400));

        // OCR HUD: 0 words
        let ocr_zero = build_ocr_toast(0, "", true, base);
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

        let update_notif = SystemNotification {
            id: -1001,
            app_name: "ChalzDock".into(),
            title: "Update v1.4.1 ready".into(),
            body: "Click to install".into(),
            received_unix: 100,
            avatar_bgra: None,
        };
        let regular_notif = SystemNotification {
            id: 77,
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
        assert!(feed.record_notification(&update_notif, false, None));
        assert!(feed.record_notification(&regular_notif, false, None));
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
            false,
            false,
            false,
            450,
            t_leave2 + Duration::from_millis(400),
            &mut was_hover,
            &mut grace,
        ));
        assert!(resolve_island_auto_hide(
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
            true,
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
    fn memo_selection_toggles_multiple_and_prunes_missing() {
        let mut sel: Vec<u64> = Vec::new();
        assert!(toggle_memo_selection(&mut sel, 3));
        assert!(toggle_memo_selection(&mut sel, 5));
        assert!(toggle_memo_selection(&mut sel, 8));
        assert_eq!(sel, vec![3, 5, 8]);

        // Clicking a ticked circle again removes it from the selection.
        assert!(!toggle_memo_selection(&mut sel, 5));
        assert_eq!(sel, vec![3, 8]);

        // Deleting one row drops only that id; stale ids are pruned on reload.
        sel.retain(|id| *id != 3);
        assert_eq!(sel, vec![8]);
        let memo = |id: u64| Memo {
            id,
            text: format!("memo {id}"),
            year: 2026,
            month: 12,
            day: 21,
            hour: None,
            minute: None,
            repeat: RepeatMode::Once,
            done: false,
            last_fired: None,
            created_unix: id,
        };
        let mut refreshed = vec![8, 99];
        prune_memo_selection(&mut refreshed, &[memo(8), memo(12)]);
        assert_eq!(refreshed, vec![8]);
        let mut empty = vec![42];
        prune_memo_selection(&mut empty, &[memo(8)]);
        assert!(empty.is_empty());
    }

    #[test]
    fn memo_row_hits_route_circle_to_select_x_to_delete_body_to_detail() {
        let vp_r = rect_f(100.0, 200.0, 380.0, 232.0);
        let card_r = rect_f(vp_r.left + 2.0, vp_r.top + 2.0, 376.0, 40.0);
        let mut hits: Vec<HitBox> = Vec::new();
        let (check_r, del_r) = push_memo_row_hits(&mut hits, card_r, vp_r, 7);
        assert_eq!(hits.len(), 3);

        let far_pill = rect_f(0.0, 0.0, 4.0, 4.0);
        let click = |x: f32, y: f32| {
            resolve_island_click(x, y, true, false, false, far_pill, &hits)
        };
        let check_cx = (check_r.left + check_r.right) * 0.5;
        let check_cy = (check_r.top + check_r.bottom) * 0.5;
        assert_eq!(click(check_cx, check_cy), Some(HitTarget::SelectMemo(7)));

        // Right half of the enlarged circle still selects (does not leak to detail).
        assert_eq!(
            click(card_r.left + 32.5, card_r.top + 20.0),
            Some(HitTarget::SelectMemo(7))
        );
        // Row body just past the circle opens the detail dialog.
        assert_eq!(
            click(card_r.left + 36.0, card_r.top + 20.0),
            Some(HitTarget::External(IslandAction::OpenMemoDetail(7)))
        );
        // Center of the body also opens detail.
        let body_cx = (card_r.left + card_r.right) * 0.5;
        assert!(matches!(
            click(body_cx, card_r.top + 18.0),
            Some(HitTarget::External(IslandAction::OpenMemoDetail(7)))
        ));
        // Trailing X deletes only this row.
        let del_cx = (del_r.left + del_r.right) * 0.5;
        let del_cy = (del_r.top + del_r.bottom) * 0.5;
        assert_eq!(click(del_cx, del_cy), Some(HitTarget::DeleteMemo(7)));

        // Rows scrolled above the viewport are clipped out of the hit list.
        let hidden_card = rect_f(vp_r.left + 2.0, vp_r.top - 44.0, 376.0, 40.0);
        let mut hidden_hits: Vec<HitBox> = Vec::new();
        let _ = push_memo_row_hits(&mut hidden_hits, hidden_card, vp_r, 9);
        assert!(hidden_hits.is_empty(), "fully hidden row must not be clickable");
    }

    #[test]
    fn stock_change_is_up_counts_flat_red_as_up() {
        assert!(stock_change_is_up(1.5));
        assert!(stock_change_is_up(0.0), "0% is displayed red and must count as up");
        assert!(!stock_change_is_up(-1.5));
        // 与股票行显示颜色/▲▼ 统计完全同源：每个标的必落入涨或跌之一
        let samples = [1.2_f32, 0.0, -0.8, 0.01, -0.01, -3.4];
        let up = samples.iter().filter(|&&v| stock_change_is_up(v)).count();
        let down = samples.iter().filter(|&&v| !stock_change_is_up(v)).count();
        assert_eq!(up + down, samples.len());
        assert_eq!(up, 3);
    }
}
