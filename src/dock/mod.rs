use crate::ai::store::AiProvider;
use crate::config::{
    AppConfig, DockPosition, DockStackConfig, StackIcon, MAX_DOCK_STACKS,
};
use crate::gfx::dcomp::{
    point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext, LiquidDropletParams,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::gfx::spring::{fisheye_scale, Spring};
use crate::shell::icons::{extract_icon, RawIcon, RECYCLE_BIN_SHELL};
use crate::shell::windows::DockAppItem;
use crate::sys::audio::AudioState;
use crate::sys::media::MediaSnapshot;
use crate::sys::stats::SystemSnapshot;
use crate::sys::weather::{format_temp, WeatherKind, WeatherSnapshot};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::time::Instant;
use windows::Win32::Foundation::{HWND, RECT, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
    D2D1_COLOR_SPACE_SRGB, D2D1_EXTEND_MODE_CLAMP, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    MonitorFromRect, MonitorFromWindow, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindowVisible, IsZoomed,
};

const DEFAULT_PLATINUM_ACCENT: (f32, f32, f32) = (0.86, 0.91, 1.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockAction {
    ToggleStartMenu,
    ToggleSpotlight,
    ToggleAudioPopup,
    ToggleStatsPopup,
    ToggleClockPopup,
    ToggleTrayPopup,
    TriggerAppUpdate,
    AdjustVolume(i32),
    OpenRecycleBin,
    ActivateApp(usize),
    ToggleStack(usize),
    MediaPrevious,
    MediaTogglePlayPause,
    MediaNext,
    OpenWeatherWidget,
    OpenStockWidget,
    OpenMediaWidget,
    OpenAiWidget,
    OpenTimerWidget,
    ToggleTimerWidget,
    OpenShelfWidget,
    CycleAwakeWidget,
    ToggleDndWidget,
    StartColorPicker,
    StartRegionSnip,
    StartTextExtract,
}

pub struct DockWidgetsData<'a> {
    pub media: &'a MediaSnapshot,
    pub weather: &'a WeatherSnapshot,
    pub stock_name: &'a str,
    pub stock_price: &'a str,
    pub stock_pct: &'a str,
    pub stock_up: bool,
    pub stock_tooltip: &'a str,
    pub ai_provider: Option<AiProvider>,
    pub ai_label: &'a str,            // e.g. "CLD" / "CDX" / "AGY" / "AI"
    pub ai_pct: Option<u8>,           // 0..=100 remaining quota
    pub ai_tooltip: &'a str,          // full multi-provider summary
    pub timer_running: bool,
    pub timer_text: &'a str,          // e.g. "24:59" or "25:00"
    pub timer_progress: f32,          // 0.0..=1.0 remaining fraction
    pub shelf_count: usize,
    pub shelf_preview: &'a str,       // short top clip/file preview
    pub awake_badge: Option<&'a str>, // e.g. Some("30m"), Some("1h"), Some("∞"), or None
    pub battery_has_battery: bool,
    pub battery_pct: u8,
    pub battery_charging: bool,
    pub battery_ac_online: bool,
    pub dnd_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaTransportGlyph {
    Previous,
    PlayPause,
    Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickToolGlyph {
    ColorPicker,
    RegionSnip,
    TextExtract,
}

#[derive(Debug, Clone, Copy)]
pub struct HoveredAppAnchor {
    pub item_idx: usize,
    pub rect: D2D_RECT_F,
}

const LAUNCH_PRESS_SECS: f32 = 0.075;
const LAUNCH_SURGE_END_SECS: f32 = 0.34;
const LAUNCH_MAX_SECS: f32 = 1.35;
const LAUNCH_RIPPLE_SECS: f32 = 0.55;

#[derive(Debug, Clone)]
struct LaunchAnim {
    #[allow(dead_code)]
    started: Instant,
    elapsed: f32,
    initial_hwnd_count: usize,
    lift: Spring,
    scale: Spring,
    ripple_t: f32,
    accent: (f32, f32, f32),
}

impl LaunchAnim {
    fn new(initial_hwnd_count: usize, accent: (f32, f32, f32)) -> Self {
        let mut lift = Spring::new(0.0, 340.0, 22.0);
        lift.target = -3.0;
        let mut scale = Spring::new(1.0, 420.0, 26.0);
        scale.target = 0.88;
        Self {
            started: Instant::now(),
            elapsed: 0.0,
            initial_hwnd_count,
            lift,
            scale,
            ripple_t: 0.0,
            accent,
        }
    }

    /// Advances the Liquid Lift & Pulse animation by `dt` seconds.
    /// Returns `true` while the animation is still active and should be kept.
    fn step(&mut self, dt: f32, current_hwnd_count: usize) -> bool {
        let dt = dt.clamp(0.001, 0.05);
        self.elapsed += dt;
        self.ripple_t = (self.ripple_t + dt / LAUNCH_RIPPLE_SECS).min(1.0);

        let window_opened = current_hwnd_count > self.initial_hwnd_count;
        if self.elapsed < LAUNCH_PRESS_SECS {
            self.lift.target = -3.0;
            self.scale.target = 0.88;
        } else if !window_opened && self.elapsed < LAUNCH_MAX_SECS {
            if self.elapsed < LAUNCH_SURGE_END_SECS {
                self.lift.target = 16.0;
                self.scale.target = 1.08;
            } else {
                let phase = (self.elapsed - LAUNCH_SURGE_END_SECS) * std::f32::consts::TAU * 1.45;
                let wave = phase.cos();
                self.lift.target = 10.5 + 4.5 * wave;
                self.scale.target = 1.03 + 0.035 * wave.max(0.0);
            }
        } else {
            self.lift.target = 0.0;
            self.scale.target = 1.0;
        }

        self.lift.step(dt);
        self.scale.step(dt);

        let done_timing = self.elapsed >= LAUNCH_MAX_SECS || (window_opened && self.ripple_t >= 1.0);
        !(done_timing && self.lift.is_settled() && self.scale.is_settled())
    }

    #[cfg(test)]
    fn lift_offset(&self, pos: DockPosition) -> (f32, f32) {
        inward_lift_offset(pos, self.lift.value)
    }

    fn scale_factor(&self) -> f32 {
        self.scale.value.clamp(0.75, 1.35)
    }
}

fn trigger_launch_anim_in(
    anims: &mut HashMap<String, LaunchAnim>,
    item_idx: usize,
    items: &[DockAppItem],
    icon_accents: &HashMap<String, (f32, f32, f32)>,
    cfg: &AppConfig,
) {
    if !cfg.launch_animation_enabled {
        return;
    }
    let Some(item) = items.get(item_idx) else {
        return;
    };
    let accent = icon_accents
        .get(&item.id)
        .copied()
        .or_else(|| item.icon.as_ref().map(extract_dominant_accent))
        .unwrap_or(DEFAULT_PLATINUM_ACCENT);
    anims.insert(item.id.clone(), LaunchAnim::new(item.hwnds.len(), accent));
}

fn step_launch_anims(
    anims: &mut HashMap<String, LaunchAnim>,
    dt: f32,
    items: &[DockAppItem],
) -> bool {
    if anims.is_empty() {
        return false;
    }
    anims.retain(|id, anim| {
        let cur_hwnds = items
            .iter()
            .find(|it| &it.id == id)
            .map(|it| it.hwnds.len())
            .unwrap_or(anim.initial_hwnd_count);
        anim.step(dt, cur_hwnds)
    });
    !anims.is_empty()
}

fn effective_rest_slot(slot: f32) -> f32 {
    if slot.is_finite() && slot > 0.0 {
        slot
    } else {
        40.0
    }
}

fn compute_fisheye_sigma(base_slot: f32) -> f32 {
    let slot = effective_rest_slot(base_slot);
    (86.0 * (slot / 40.0).min(1.0)).max(slot * 1.6).max(12.0)
}

fn compute_app_strip_leading_offset(
    vertical: bool,
    core: DockCoreElements,
    dividers: DockDividerLayout,
) -> f32 {
    if vertical {
        10.0
            + (if core.show_start { 34.0 } else { 0.0 })
            + (if core.show_search { 34.0 } else { 0.0 })
            + (if dividers.show_left_divider { 10.0 } else { 0.0 })
    } else {
        12.0
            + (if core.show_start { 38.0 } else { 0.0 })
            + (if core.show_search { 38.0 } else { 0.0 })
            + (if dividers.show_left_divider { 12.0 } else { 0.0 })
    }
}

fn compute_active_app_slots(
    item_count: usize,
    base_slot: f32,
    mag_gain: f32,
    avail_apps_len: f32,
    icon_springs: &[Spring],
) -> (Vec<f32>, f32) {
    let slot = effective_rest_slot(base_slot);
    let mut slot_sizes: Vec<f32> = Vec::with_capacity(item_count);
    let mut apps_total_len = 0.0f32;
    let mut extra_len = 0.0f32;
    for i in 0..item_count {
        let sc = icon_springs.get(i).map(|s| s.value).unwrap_or(1.0);
        let grow = ((sc - 1.0) * mag_gain).max(0.0);
        extra_len += grow;
        slot_sizes.push(slot + grow);
        apps_total_len += slot + grow;
    }
    if apps_total_len > avail_apps_len && extra_len > 0.0 {
        let rest_len = item_count as f32 * slot;
        let allowed_extra = (avail_apps_len - rest_len).max(0.0);
        let scale = (allowed_extra / extra_len).clamp(0.0, 1.0);
        apps_total_len = 0.0;
        for s in &mut slot_sizes {
            *s = slot + (*s - slot) * scale;
            apps_total_len += *s;
        }
    }
    (slot_sizes, apps_total_len)
}

fn app_visual_slot_extent(slot_len: f32, icon_base: f32) -> f32 {
    let max_fit = (slot_len - 2.0).max(slot_len * 0.85).max(1.0);
    let desired = (icon_base + 8.0).max(26.0);
    desired.min(max_fit)
}

#[derive(Debug, Clone, Copy)]
struct AppIconGeometry {
    slot_cx: f32,
    slot_cy: f32,
    bitmap_rect: D2D_RECT_F,
    fallback_rect: D2D_RECT_F,
    tooltip_protrusion: f32,
}

#[allow(clippy::too_many_arguments)]
fn compute_app_icon_geometry(
    pos: DockPosition,
    dock_rect: D2D_RECT_F,
    slot_start: f32,
    active_slot_len: f32,
    cross_mid: f32,
    icon_base: f32,
    spring_scale: f32,
    launch_scale: f32,
    launch_lift: f32,
) -> AppIconGeometry {
    let vertical = pos.is_vertical();
    let max_slot = if active_slot_len.is_finite() && active_slot_len > 0.0 {
        active_slot_len
    } else {
        0.0
    };
    let requested = (icon_base * spring_scale * launch_scale).max(0.0);
    let draw_size = if requested.is_finite() {
        requested.min(max_slot)
    } else {
        0.0
    };
    let lift_gain = if vertical { 18.0 } else { 20.0 };
    let lift = (spring_scale - 1.0) * lift_gain + launch_lift;
    let (lift_dx, lift_dy) = inward_lift_offset(pos, lift);

    let (slot_cx, slot_cy, ix, iy) = if vertical {
        let base_bias_x = if matches!(pos, DockPosition::Left) { 1.0 } else { -1.0 };
        let cx = cross_mid + base_bias_x;
        let cy = slot_start + max_slot * 0.5;
        let ix = cx - draw_size * 0.5 + lift_dx;
        let iy = slot_start + (max_slot - draw_size) * 0.5 + lift_dy;
        (cx, cy, ix, iy)
    } else {
        let base_bias_y = if pos.is_top() { 1.0 } else { -1.0 };
        let cx = slot_start + max_slot * 0.5;
        let cy = cross_mid + base_bias_y;
        let ix = slot_start + (max_slot - draw_size) * 0.5 + lift_dx;
        let iy = cy - draw_size * 0.5 + lift_dy;
        (cx, cy, ix, iy)
    };
    let bitmap_rect = rect_f(ix, iy, draw_size, draw_size);

    let fb = (draw_size - 4.0).max(1.0).min(draw_size);
    let fallback_rect = rect_f(
        ix + (draw_size - fb) * 0.5,
        iy + (draw_size - fb) * 0.5,
        fb,
        fb,
    );

    let tooltip_protrusion = match pos {
        DockPosition::Bottom => (dock_rect.top - bitmap_rect.top).max(0.0),
        DockPosition::Top => (bitmap_rect.bottom - dock_rect.bottom).max(0.0),
        DockPosition::Left => (bitmap_rect.right - dock_rect.right).max(0.0),
        DockPosition::Right => (dock_rect.left - bitmap_rect.left).max(0.0),
    };

    AppIconGeometry {
        slot_cx,
        slot_cy,
        bitmap_rect,
        fallback_rect,
        tooltip_protrusion,
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_dock_fisheye_params(
    pos: DockPosition,
    dock_rect: D2D_RECT_F,
    rest_apps_start_axis: Option<f32>,
    apps_start_axis: Option<f32>,
    apps_end_axis: Option<f32>,
    current_base_slot: f32,
    item_count: usize,
    stack_count: usize,
    has_update: bool,
    cfg: &AppConfig,
) -> (f32, f32, f32, f32, f32) {
    let vertical = pos.is_vertical();
    let base_slot = effective_rest_slot(current_base_slot);
    let core = DockCoreElements::from_cfg(cfg);
    let has_middle = core.show_audio
        || cfg.dock_stats_enabled
        || DockWidgetFlags::from_cfg(cfg, has_update).any_inline_widget()
        || core.show_clock;
    let dividers = core.divider_layout(item_count > 0, has_middle, has_update, stack_count);
    let fallback_origin = (if vertical {
        dock_rect.top
    } else {
        dock_rect.left
    }) + compute_app_strip_leading_offset(vertical, core, dividers);
    let rest_start = rest_apps_start_axis
        .filter(|v| v.is_finite())
        .or_else(|| apps_start_axis.filter(|v| v.is_finite()))
        .unwrap_or(fallback_origin);
    let actual_start = apps_start_axis
        .filter(|v| v.is_finite())
        .unwrap_or(rest_start);
    let rest_end = rest_start + item_count as f32 * base_slot;
    let actual_end = apps_end_axis
        .filter(|v| v.is_finite())
        .unwrap_or(rest_end);
    let band_start = actual_start.min(rest_start);
    let band_end = actual_end.max(rest_end);
    let sigma = compute_fisheye_sigma(base_slot);
    (rest_start, band_start, band_end, base_slot, sigma)
}

/// Applies smooth cosine fisheye magnification exclusively across the pinned/open app band
/// along all 4 dock edges; utility icons (Folder Stacks, Recycle Bin, etc.) remain stationary.
#[allow(clippy::too_many_arguments)]
fn update_app_fisheye_springs_with_band(
    pos: DockPosition,
    dock_rect: D2D_RECT_F,
    rest_apps_start: f32,
    band_start: f32,
    band_end: f32,
    base_slot: f32,
    fisheye_sigma: f32,
    mouse_pos: Option<(f32, f32)>,
    is_hidden: bool,
    dragging: bool,
    cfg: &AppConfig,
    dt: f32,
    icon_springs: &mut [Spring],
) -> bool {
    let vertical = pos.is_vertical();
    let slot = effective_rest_slot(base_slot);
    let max_scale = if cfg.magnification_enabled && !dragging {
        cfg.magnification_max_scale
    } else {
        1.0
    };
    let margin = (slot * 0.3).clamp(2.0, 12.0);
    let mut animating = false;

    for (i, sp) in icon_springs.iter_mut().enumerate() {
        let target = if dragging || !cfg.magnification_enabled {
            1.0
        } else if let Some((mx, my)) = mouse_pos {
            let in_band = if is_hidden {
                false
            } else {
                match pos {
                    DockPosition::Bottom => {
                        my >= dock_rect.top - 16.0
                            && mx >= band_start - margin
                            && mx <= band_end + margin
                    }
                    DockPosition::Top => {
                        my <= dock_rect.bottom + 16.0
                            && mx >= band_start - margin
                            && mx <= band_end + margin
                    }
                    DockPosition::Left => {
                        mx <= dock_rect.right + 16.0
                            && my >= band_start - margin
                            && my <= band_end + margin
                    }
                    DockPosition::Right => {
                        mx >= dock_rect.left - 16.0
                            && my >= band_start - margin
                            && my <= band_end + margin
                    }
                }
            };
            if in_band {
                let coord = if vertical { my } else { mx };
                let center = rest_apps_start + (i as f32 + 0.5) * slot;
                fisheye_scale(coord - center, fisheye_sigma, max_scale)
            } else {
                1.0
            }
        } else {
            1.0
        };
        sp.target = target;
        if sp.step(dt) {
            animating = true;
        }
    }

    animating
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn update_app_fisheye_springs(
    pos: DockPosition,
    dock_rect: D2D_RECT_F,
    apps_start: f32,
    base_slot: f32,
    fisheye_sigma: f32,
    mouse_pos: Option<(f32, f32)>,
    is_hidden: bool,
    dragging: bool,
    cfg: &AppConfig,
    dt: f32,
    icon_springs: &mut [Spring],
) -> bool {
    let slot = effective_rest_slot(base_slot);
    let apps_end = apps_start + icon_springs.len() as f32 * slot;
    update_app_fisheye_springs_with_band(
        pos,
        dock_rect,
        apps_start,
        apps_start,
        apps_end,
        slot,
        fisheye_sigma,
        mouse_pos,
        is_hidden,
        dragging,
        cfg,
        dt,
        icon_springs,
    )
}

fn hovered_running_app_from_hits(
    hits: &[HitZone],
    mouse_pos: Option<(f32, f32)>,
    dragging: bool,
    items: &[DockAppItem],
) -> Option<HoveredAppAnchor> {
    if dragging {
        return None;
    }
    let (mx, my) = mouse_pos?;
    for z in hits {
        if let DockAction::ActivateApp(idx) = z.action {
            if point_in_rect(mx, my, z.rect)
                && items
                    .get(idx)
                    .is_some_and(|it| it.is_running && !it.hwnds.is_empty())
            {
                return Some(HoveredAppAnchor {
                    item_idx: idx,
                    rect: z.visual_rect,
                });
            }
        }
    }
    None
}

fn stack_anchor_rect_from_hits(hits: &[HitZone], stack_idx: usize) -> Option<D2D_RECT_F> {
    hits.iter()
        .find(|z| z.action == DockAction::ToggleStack(stack_idx))
        .map(|z| z.visual_rect)
}

const HORIZ_STACK_SLOT: f32 = 36.0;
const VERT_STACK_SLOT: f32 = 34.0;
const STACK_STRIP_GAP: f32 = 4.0;
const HORIZ_UPDATE_SLOT: f32 = 32.0;
const VERT_UPDATE_SLOT: f32 = 28.0;
const HORIZ_STATS_W: f32 = 113.0;
const HORIZ_MEDIA_WIDGET_W: f32 = 176.0;
const HORIZ_MEDIA_WIDGET_SLOT: f32 = HORIZ_MEDIA_WIDGET_W + 8.0;
const HORIZ_WEATHER_WIDGET_W: f32 = 74.0;
const HORIZ_WEATHER_WIDGET_SLOT: f32 = HORIZ_WEATHER_WIDGET_W + 8.0;
const HORIZ_STOCK_WIDGET_W: f32 = 96.0;
const HORIZ_STOCK_WIDGET_SLOT: f32 = HORIZ_STOCK_WIDGET_W + 8.0;
const HORIZ_AI_WIDGET_W: f32 = 86.0;
const HORIZ_AI_WIDGET_SLOT: f32 = HORIZ_AI_WIDGET_W + 8.0;
const HORIZ_TIMER_WIDGET_W: f32 = 84.0;
const HORIZ_TIMER_WIDGET_SLOT: f32 = HORIZ_TIMER_WIDGET_W + 8.0;
const HORIZ_SHELF_WIDGET_W: f32 = 68.0;
const HORIZ_SHELF_WIDGET_SLOT: f32 = HORIZ_SHELF_WIDGET_W + 8.0;
const HORIZ_AWAKE_WIDGET_W: f32 = 62.0;
const HORIZ_AWAKE_WIDGET_SLOT: f32 = HORIZ_AWAKE_WIDGET_W + 8.0;
const HORIZ_BATTERY_WIDGET_W: f32 = 66.0;
const HORIZ_BATTERY_WIDGET_SLOT: f32 = HORIZ_BATTERY_WIDGET_W + 8.0;
const HORIZ_TOOLS_WIDGET_W: f32 = 70.0;
const HORIZ_TOOLS_WIDGET_SLOT: f32 = HORIZ_TOOLS_WIDGET_W + 8.0;
const HORIZ_DND_WIDGET_W: f32 = 34.0;
const HORIZ_DND_WIDGET_SLOT: f32 = HORIZ_DND_WIDGET_W + 8.0;

const VERT_STATS_H: f32 = 48.0;
const VERT_MEDIA_SLOT: f32 = 36.0;
const VERT_WEATHER_SLOT: f32 = 36.0;
const VERT_STOCK_SLOT: f32 = 32.0;
const VERT_DND_SLOT: f32 = 30.0;
const VERT_AWAKE_SLOT: f32 = 32.0;
const VERT_BATTERY_SLOT: f32 = 32.0;
const VERT_AI_SLOT: f32 = 32.0;
const VERT_TIMER_SLOT: f32 = 32.0;
const VERT_SHELF_SLOT: f32 = 32.0;
const VERT_TOOLS_SLOT: f32 = 64.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct DockWidgetFlags {
    has_update: bool,
    want_dnd: bool,
    want_awake: bool,
    want_battery: bool,
    want_weather: bool,
    want_stock: bool,
    want_ai: bool,
    want_timer: bool,
    want_shelf: bool,
    want_tools: bool,
    want_media: bool,
}

impl DockWidgetFlags {
    fn from_cfg(cfg: &AppConfig, has_update: bool) -> Self {
        Self {
            has_update,
            want_dnd: cfg.dock_dnd_enabled,
            want_awake: cfg.widget_awake.on_dock(),
            want_battery: cfg.dock_battery_enabled,
            want_weather: cfg.widget_weather.on_dock(),
            want_stock: cfg.widget_stock.on_dock(),
            want_ai: cfg.widget_ai.on_dock(),
            want_timer: cfg.widget_timer.on_dock(),
            want_shelf: cfg.widget_shelf.on_dock(),
            want_tools: cfg.dock_quick_tools_enabled,
            want_media: cfg.widget_media.on_dock(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DockCoreElements {
    show_start: bool,
    show_search: bool,
    show_audio: bool,
    show_clock: bool,
    show_tray: bool,
    show_recycle_bin: bool,
}

impl Default for DockCoreElements {
    fn default() -> Self {
        Self {
            show_start: true,
            show_search: true,
            show_audio: true,
            show_clock: true,
            show_tray: true,
            show_recycle_bin: true,
        }
    }
}

impl DockCoreElements {
    fn from_cfg(cfg: &AppConfig) -> Self {
        Self {
            show_start: cfg.dock_start_enabled,
            show_search: cfg.dock_search_enabled,
            show_audio: cfg.dock_audio_enabled,
            show_clock: cfg.dock_clock_enabled,
            show_tray: cfg.dock_tray_enabled,
            show_recycle_bin: cfg.dock_recycle_bin_enabled,
        }
    }

    fn has_left_controls(self) -> bool {
        self.show_start || self.show_search
    }

    fn has_right_section(self, update_available: bool, stack_count: usize) -> bool {
        self.show_tray || update_available || stack_count > 0 || self.show_recycle_bin
    }

    fn divider_layout(
        self,
        has_apps: bool,
        has_middle: bool,
        update_available: bool,
        stack_count: usize,
    ) -> DockDividerLayout {
        let has_left = self.has_left_controls();
        let has_right = self.has_right_section(update_available, stack_count);
        DockDividerLayout {
            show_left_divider: has_left && (has_apps || has_middle || has_right),
            show_post_apps_gap: has_apps && (has_middle || has_right),
            show_right_divider: has_right && (has_apps || has_middle),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct DockDividerLayout {
    show_left_divider: bool,
    show_post_apps_gap: bool,
    show_right_divider: bool,
}

impl DockWidgetFlags {
    fn any_inline_widget(self) -> bool {
        self.want_dnd
            || self.want_awake
            || self.want_battery
            || self.want_weather
            || self.want_stock
            || self.want_ai
            || self.want_timer
            || self.want_shelf
            || self.want_tools
            || self.want_media
    }
}

fn compute_horizontal_fixed_non_item_w_for_selection(
    app_count: usize,
    stack_count: usize,
    stats_enabled: bool,
    selected: DockWidgetFlags,
    core: DockCoreElements,
) -> (f32, DockDividerLayout) {
    let has_apps = app_count > 0;
    let has_middle =
        core.show_audio || stats_enabled || selected.any_inline_widget() || core.show_clock;
    let dividers = core.divider_layout(has_apps, has_middle, selected.has_update, stack_count);

    let left_controls_w = (if core.show_start { 38.0 } else { 0.0 })
        + (if core.show_search { 38.0 } else { 0.0 })
        + (if dividers.show_left_divider { 12.0 } else { 0.0 });
    let post_apps_gap = if dividers.show_post_apps_gap { 8.0 } else { 0.0 };
    let audio_w = if core.show_audio { 44.0 } else { 0.0 };
    let stats_w = if stats_enabled { HORIZ_STATS_W } else { 0.0 };
    let widgets_w = (if selected.want_dnd { HORIZ_DND_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_awake { HORIZ_AWAKE_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_battery { HORIZ_BATTERY_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_weather { HORIZ_WEATHER_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_stock { HORIZ_STOCK_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_ai { HORIZ_AI_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_timer { HORIZ_TIMER_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_shelf { HORIZ_SHELF_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_tools { HORIZ_TOOLS_WIDGET_SLOT } else { 0.0 })
        + (if selected.want_media { HORIZ_MEDIA_WIDGET_SLOT } else { 0.0 });
    let clock_w = if core.show_clock { 96.0 } else { 0.0 };
    let right_controls_w = (if dividers.show_right_divider { 10.0 } else { 0.0 })
        + (if core.show_tray { 32.0 } else { 0.0 })
        + (if selected.has_update { HORIZ_UPDATE_SLOT } else { 0.0 })
        + (if core.show_recycle_bin { 36.0 } else { 0.0 });
    let pad_x = 12.0f32;
    let total = pad_x * 2.0
        + left_controls_w
        + post_apps_gap
        + audio_w
        + stats_w
        + widgets_w
        + clock_w
        + right_controls_w;
    (total, dividers)
}

fn compute_horizontal_fixed_w_for_selection(
    app_count: usize,
    stack_count: usize,
    stats_enabled: bool,
    selected: DockWidgetFlags,
    core: DockCoreElements,
) -> (f32, DockDividerLayout) {
    let (non_item_w, dividers) = compute_horizontal_fixed_non_item_w_for_selection(
        app_count,
        stack_count,
        stats_enabled,
        selected,
        core,
    );
    let stacks_w = compute_stack_strip_len(stack_count, false);
    (non_item_w + stacks_w, dividers)
}

#[cfg_attr(not(test), allow(dead_code))]
fn compute_horizontal_fixed_w_with_core(
    stack_count: usize,
    update_available: bool,
    stats_enabled: bool,
    core: DockCoreElements,
) -> f32 {
    compute_horizontal_fixed_w_for_selection(
        1,
        stack_count,
        stats_enabled,
        DockWidgetFlags {
            has_update: update_available,
            ..DockWidgetFlags::default()
        },
        core,
    )
    .0
}

fn compute_horizontal_fixed_w_with_stats(
    stack_count: usize,
    update_available: bool,
    stats_enabled: bool,
) -> f32 {
    compute_horizontal_fixed_w_with_core(
        stack_count,
        update_available,
        stats_enabled,
        DockCoreElements::default(),
    )
}

#[allow(dead_code)]
fn compute_horizontal_fixed_w(stack_count: usize, update_available: bool) -> f32 {
    compute_horizontal_fixed_w_with_stats(stack_count, update_available, true)
}

#[allow(dead_code)]
fn should_show_horizontal_update_button(
    has_update: bool,
    base_fixed_without_update: f32,
    app_count: usize,
    max_w: f32,
) -> bool {
    has_update && base_fixed_without_update + HORIZ_UPDATE_SLOT + (app_count as f32) * 22.0 <= max_w
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct HorizontalDockWidgetsBudget {
    show_stats: bool,
    show_update_btn: bool,
    show_dnd: bool,
    show_awake: bool,
    show_battery: bool,
    show_weather: bool,
    show_stock: bool,
    show_ai: bool,
    show_timer: bool,
    show_shelf: bool,
    show_tools: bool,
    show_media: bool,
    dividers: DockDividerLayout,
    fixed_non_item_w: f32,
    fixed_w: f32,
    app_slot: f32,
    app_icon_base: f32,
    mag_gain: f32,
    stack_slot: f32,
    stack_gap: f32,
    stack_icon_base: f32,
    stacks_total_w: f32,
    avail_apps_w: f32,
}

fn compute_horizontal_items_metrics(
    app_count: usize,
    stack_count: usize,
    avail_items_w: f32,
    dock_h: f32,
) -> (f32, f32, f32, f32, f32, f32, f32, f32) {
    let n_apps = app_count as f32;
    let n_stacks = stack_count.min(MAX_DOCK_STACKS) as f32;
    let ideal_app = 40.0_f32;
    let ideal_stack = HORIZ_STACK_SLOT;
    let ideal_gap = if n_stacks > 0.0 { STACK_STRIP_GAP } else { 0.0 };
    let ideal_total = n_apps * ideal_app + ideal_gap + n_stacks * ideal_stack;

    let avail = avail_items_w.max(0.0);
    let (app_slot, stack_slot, stack_gap) = if ideal_total <= avail || ideal_total <= 0.0 {
        (ideal_app, ideal_stack, ideal_gap)
    } else {
        let ratio = (avail / ideal_total).clamp(0.0, 1.0);
        let gap = ideal_gap * ratio;
        let remaining = (avail - gap).max(0.0);
        let weighted = n_apps * ideal_app + n_stacks * ideal_stack;
        let slot_ratio = if weighted > 0.0 {
            (remaining / weighted).clamp(0.0, 1.0)
        } else {
            1.0
        };
        (
            (ideal_app * slot_ratio).max(1.0),
            (ideal_stack * slot_ratio).max(1.0),
            gap,
        )
    };

    let app_icon_base = (app_slot - 8.0).clamp(12.0, 32.0).min(app_slot);
    let max_stack_icon = (dock_h - 14.0).clamp(14.0, 29.0);
    let stack_icon_base = (stack_slot - 6.0)
        .clamp(12.0, max_stack_icon)
        .min(stack_slot);
    let shrink_ratio = (app_slot / ideal_app).clamp(0.0, 1.0);
    let mag_gain = 26.0 * shrink_ratio;
    let stacks_total_w = if n_stacks > 0.0 {
        stack_gap + n_stacks * stack_slot
    } else {
        0.0
    };
    let avail_apps_w = (avail - stacks_total_w).max(0.0);
    (
        app_slot,
        app_icon_base,
        mag_gain,
        stack_slot,
        stack_gap,
        stack_icon_base,
        stacks_total_w,
        avail_apps_w,
    )
}

#[allow(dead_code)]
fn compute_horizontal_dock_widgets_budget(
    stack_count: usize,
    app_count: usize,
    max_dock_w: f32,
    stats_enabled: bool,
    flags: DockWidgetFlags,
) -> HorizontalDockWidgetsBudget {
    compute_horizontal_dock_widgets_budget_with_core(
        stack_count,
        app_count,
        max_dock_w,
        48.0,
        stats_enabled,
        flags,
        DockCoreElements::default(),
    )
}

fn compute_horizontal_dock_widgets_budget_with_core(
    stack_count: usize,
    app_count: usize,
    max_dock_w: f32,
    dock_h: f32,
    stats_enabled: bool,
    flags: DockWidgetFlags,
    core: DockCoreElements,
) -> HorizontalDockWidgetsBudget {
    let min_apps_w = (app_count as f32) * 22.0;
    let mut show_stats = false;
    let mut selected = DockWidgetFlags::default();

    if stats_enabled {
        let (cand_w, _) = compute_horizontal_fixed_w_for_selection(
            app_count,
            stack_count,
            true,
            selected,
            core,
        );
        if cand_w + min_apps_w <= max_dock_w {
            show_stats = true;
        }
    }

    macro_rules! try_horiz {
        ($field:ident) => {
            if flags.$field {
                let mut candidate = selected;
                candidate.$field = true;
                let (cand_w, _) = compute_horizontal_fixed_w_for_selection(
                    app_count,
                    stack_count,
                    show_stats,
                    candidate,
                    core,
                );
                if cand_w + min_apps_w <= max_dock_w {
                    selected.$field = true;
                }
            }
        };
    }

    try_horiz!(has_update);
    try_horiz!(want_dnd);
    try_horiz!(want_awake);
    try_horiz!(want_battery);
    try_horiz!(want_weather);
    try_horiz!(want_stock);
    try_horiz!(want_ai);
    try_horiz!(want_timer);
    try_horiz!(want_shelf);
    try_horiz!(want_tools);
    try_horiz!(want_media);

    let (fixed_non_item_w, dividers) = compute_horizontal_fixed_non_item_w_for_selection(
        app_count,
        stack_count,
        show_stats,
        selected,
        core,
    );
    let avail_items_w = (max_dock_w - fixed_non_item_w).max(0.0);
    let (
        app_slot,
        app_icon_base,
        mag_gain,
        stack_slot,
        stack_gap,
        stack_icon_base,
        stacks_total_w,
        avail_apps_w,
    ) = compute_horizontal_items_metrics(app_count, stack_count, avail_items_w, dock_h);
    let fixed_w = fixed_non_item_w + stacks_total_w;

    HorizontalDockWidgetsBudget {
        show_stats,
        show_update_btn: selected.has_update,
        show_dnd: selected.want_dnd,
        show_awake: selected.want_awake,
        show_battery: selected.want_battery,
        show_weather: selected.want_weather,
        show_stock: selected.want_stock,
        show_ai: selected.want_ai,
        show_timer: selected.want_timer,
        show_shelf: selected.want_shelf,
        show_tools: selected.want_tools,
        show_media: selected.want_media,
        dividers,
        fixed_non_item_w,
        fixed_w,
        app_slot,
        app_icon_base,
        mag_gain,
        stack_slot,
        stack_gap,
        stack_icon_base,
        stacks_total_w,
        avail_apps_w,
    }
}

fn compute_vertical_fixed_non_item_h_for_selection(
    item_count: usize,
    stats_enabled: bool,
    selected: DockWidgetFlags,
    stack_count: usize,
    core: DockCoreElements,
) -> (f32, DockDividerLayout) {
    let has_apps = item_count > 0;
    let has_middle =
        core.show_audio || stats_enabled || selected.any_inline_widget() || core.show_clock;
    let dividers = core.divider_layout(has_apps, has_middle, selected.has_update, stack_count);

    let pad_y = 10.0f32;
    let top_controls_h = (if core.show_start { 34.0 } else { 0.0 })
        + (if core.show_search { 34.0 } else { 0.0 })
        + (if dividers.show_left_divider { 10.0 } else { 0.0 });
    let post_apps_gap = if dividers.show_post_apps_gap { 6.0 } else { 0.0 };
    let audio_h = if core.show_audio { 36.0 } else { 0.0 };
    let stats_h = if stats_enabled { VERT_STATS_H } else { 0.0 };
    let widgets_h = (if selected.want_media { VERT_MEDIA_SLOT } else { 0.0 })
        + (if selected.want_weather { VERT_WEATHER_SLOT } else { 0.0 })
        + (if selected.want_stock { VERT_STOCK_SLOT } else { 0.0 })
        + (if selected.want_ai { VERT_AI_SLOT } else { 0.0 })
        + (if selected.want_timer { VERT_TIMER_SLOT } else { 0.0 })
        + (if selected.want_shelf { VERT_SHELF_SLOT } else { 0.0 })
        + (if selected.want_awake { VERT_AWAKE_SLOT } else { 0.0 })
        + (if selected.want_battery { VERT_BATTERY_SLOT } else { 0.0 })
        + (if selected.want_tools { VERT_TOOLS_SLOT } else { 0.0 })
        + (if selected.want_dnd { VERT_DND_SLOT } else { 0.0 });
    let clock_h = if core.show_clock { 36.0 } else { 0.0 };
    let bottom_controls_h = (if dividers.show_right_divider { 10.0 } else { 0.0 })
        + (if core.show_tray { 28.0 } else { 0.0 })
        + (if selected.has_update { VERT_UPDATE_SLOT } else { 0.0 })
        + (if core.show_recycle_bin { 34.0 } else { 0.0 });
    let total = pad_y * 2.0
        + top_controls_h
        + post_apps_gap
        + audio_h
        + stats_h
        + widgets_h
        + clock_h
        + bottom_controls_h;
    (total, dividers)
}

fn compute_vertical_fixed_non_item_h_with_core(
    stats_enabled: bool,
    selected: DockWidgetFlags,
    stack_count: usize,
    core: DockCoreElements,
) -> f32 {
    compute_vertical_fixed_non_item_h_for_selection(1, stats_enabled, selected, stack_count, core).0
}

#[allow(dead_code)]
fn compute_vertical_fixed_non_item_h_with_options(
    stats_enabled: bool,
    selected: DockWidgetFlags,
) -> f32 {
    compute_vertical_fixed_non_item_h_with_core(
        stats_enabled,
        selected,
        0,
        DockCoreElements::default(),
    )
}

#[cfg(test)]
fn compute_vertical_fixed_non_item_h(update_available: bool) -> f32 {
    compute_vertical_fixed_non_item_h_with_options(
        true,
        DockWidgetFlags {
            has_update: update_available,
            ..Default::default()
        },
    )
}

fn compute_stack_strip_len(stack_count: usize, vertical: bool) -> f32 {
    let n = stack_count.min(MAX_DOCK_STACKS);
    if n == 0 {
        return 0.0;
    }
    let slot = if vertical {
        VERT_STACK_SLOT
    } else {
        HORIZ_STACK_SLOT
    };
    STACK_STRIP_GAP + n as f32 * slot
}

#[allow(clippy::too_many_arguments)]
fn build_stack_hit_zones(
    stacks: &[DockStackConfig],
    vertical: bool,
    strip_start: f32,
    cross_center: f32,
    util_max_cross: f32,
    hit_cross_start: f32,
    hit_cross_span: f32,
    slot_step: f32,
) -> Vec<HitZone> {
    let mut out = Vec::with_capacity(stacks.len().min(MAX_DOCK_STACKS));
    let mut cursor = strip_start;
    let step = slot_step.max(1.0);
    for (idx, stack) in stacks.iter().take(MAX_DOCK_STACKS).enumerate() {
        let tip = if stack.name.trim().is_empty() {
            "Folder".to_string()
        } else {
            stack.name.clone()
        };
        let resolved_icon = stack.icon.resolve_for_folder(&stack.name, &stack.path);
        let accent = stack.color.accent_rgb(resolved_icon);
        if vertical {
            let w = util_max_cross.min(34.0);
            let visual_h = (step - 2.0).max(1.0).min(step);
            let visual_rect = rect_f(
                cross_center - w * 0.5,
                cursor + (step - visual_h) * 0.5,
                w,
                visual_h,
            );
            let hit = rect_f(hit_cross_start, cursor, hit_cross_span, step);
            out.push(HitZone {
                rect: hit,
                visual_rect,
                action: DockAction::ToggleStack(idx),
                accent,
                tooltip: Some(tip),
            });
            cursor += step;
        } else {
            let h = util_max_cross.min(34.0);
            let visual_w = (step - 2.0).max(1.0).min(step);
            let visual_rect = rect_f(
                cursor + (step - visual_w) * 0.5,
                cross_center - h * 0.5,
                visual_w,
                h,
            );
            let hit = rect_f(cursor, hit_cross_start, step, hit_cross_span);
            out.push(HitZone {
                rect: hit,
                visual_rect,
                action: DockAction::ToggleStack(idx),
                accent,
                tooltip: Some(tip),
            });
            cursor += step;
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
struct VerticalDockBudget {
    app_slot: f32,
    app_icon_base: f32,
    mag_gain: f32,
    stack_slot: f32,
    stack_gap: f32,
    stack_icon_base: f32,
    stacks_total_h: f32,
    avail_apps_h: f32,
    fixed_non_item_h: f32,
    show_stats: bool,
    show_update_btn: bool,
    show_dnd: bool,
    show_awake: bool,
    show_battery: bool,
    show_weather: bool,
    show_stock: bool,
    show_ai: bool,
    show_timer: bool,
    show_shelf: bool,
    show_tools: bool,
    show_media: bool,
    dividers: DockDividerLayout,
}

#[allow(clippy::too_many_arguments)]
fn compute_vertical_dock_budget_for_avail(
    item_count: usize,
    stack_count: usize,
    avail_items_h: f32,
    dock_w: f32,
    fixed_non_item_h: f32,
    show_stats: bool,
    selected: DockWidgetFlags,
    dividers: DockDividerLayout,
) -> VerticalDockBudget {
    let n_apps = item_count as f32;
    let n_stacks = stack_count.min(MAX_DOCK_STACKS) as f32;
    let ideal_app = 40.0_f32;
    let ideal_stack = VERT_STACK_SLOT;
    let ideal_gap = if n_stacks > 0.0 { STACK_STRIP_GAP } else { 0.0 };
    let ideal_total = n_apps * ideal_app + ideal_gap + n_stacks * ideal_stack;

    let avail = avail_items_h.max(0.0);
    let (app_slot, stack_slot, stack_gap) = if ideal_total <= avail || ideal_total <= 0.0 {
        (ideal_app, ideal_stack, ideal_gap)
    } else {
        let ratio = (avail / ideal_total).clamp(0.0, 1.0);
        let gap = ideal_gap * ratio;
        let remaining = (avail - gap).max(0.0);
        let weighted = n_apps * ideal_app + n_stacks * ideal_stack;
        let slot_ratio = if weighted > 0.0 {
            (remaining / weighted).clamp(0.0, 1.0)
        } else {
            1.0
        };
        (
            (ideal_app * slot_ratio).max(1.0),
            (ideal_stack * slot_ratio).max(1.0),
            gap,
        )
    };

    let max_app_icon = (dock_w - 10.0).clamp(16.0, 32.0);
    let app_icon_base = (app_slot - 8.0).clamp(12.0, max_app_icon).min(app_slot);
    let max_stack_icon = (dock_w - 14.0).clamp(14.0, 28.0);
    let stack_icon_base = (stack_slot - 6.0).clamp(12.0, max_stack_icon).min(stack_slot);
    let shrink_ratio = (app_slot / ideal_app).clamp(0.0, 1.0);
    let mag_gain = 26.0 * shrink_ratio;
    let stacks_total_h = if n_stacks > 0.0 {
        stack_gap + n_stacks * stack_slot
    } else {
        0.0
    };
    let avail_apps_h = (avail - stacks_total_h).max(0.0);

    VerticalDockBudget {
        app_slot,
        app_icon_base,
        mag_gain,
        stack_slot,
        stack_gap,
        stack_icon_base,
        stacks_total_h,
        avail_apps_h,
        fixed_non_item_h,
        show_stats,
        show_update_btn: selected.has_update,
        show_dnd: selected.want_dnd,
        show_awake: selected.want_awake,
        show_battery: selected.want_battery,
        show_weather: selected.want_weather,
        show_stock: selected.want_stock,
        show_ai: selected.want_ai,
        show_timer: selected.want_timer,
        show_shelf: selected.want_shelf,
        show_tools: selected.want_tools,
        show_media: selected.want_media,
        dividers,
    }
}

fn vertical_budget_fits_with_core(
    item_count: usize,
    stack_count: usize,
    max_dock_h: f32,
    dock_w: f32,
    stats_enabled: bool,
    selected: DockWidgetFlags,
    core: DockCoreElements,
) -> Option<VerticalDockBudget> {
    let (fixed, dividers) = compute_vertical_fixed_non_item_h_for_selection(
        item_count,
        stats_enabled,
        selected,
        stack_count,
        core,
    );
    if max_dock_h < fixed {
        return None;
    }
    let avail = (max_dock_h - fixed).max(0.0);
    let b = compute_vertical_dock_budget_for_avail(
        item_count,
        stack_count,
        avail,
        dock_w,
        fixed,
        stats_enabled,
        selected,
        dividers,
    );
    let stacks_ok = stack_count == 0 || b.stack_slot >= 12.0;
    let total_h = fixed + b.stacks_total_h + (item_count as f32) * b.app_slot;
    if stacks_ok && total_h <= max_dock_h + 0.5 {
        Some(b)
    } else {
        None
    }
}

/// Budgets vertical dock app slots and pinned folder stack slots proportionally together
/// against the available vertical space (`max_dock_h - fixed_non_item_h`) so utility controls
/// (Start, Search, Control Center, Stats, Clock, Tray, Recycle Bin) never clip on short/scaled displays.
/// Optional slots are included greedily in priority order only when `stack_slot >= 12.0`
/// (if stacks exist) and total capsule height `<= max_dock_h`.
#[allow(dead_code)]
fn compute_vertical_dock_budget_with_widgets(
    item_count: usize,
    stack_count: usize,
    max_dock_h: f32,
    dock_w: f32,
    stats_enabled: bool,
    want: DockWidgetFlags,
) -> VerticalDockBudget {
    compute_vertical_dock_budget_with_core(
        item_count,
        stack_count,
        max_dock_h,
        dock_w,
        stats_enabled,
        want,
        DockCoreElements::default(),
    )
}

fn compute_vertical_dock_budget_with_core(
    item_count: usize,
    stack_count: usize,
    max_dock_h: f32,
    dock_w: f32,
    stats_enabled: bool,
    want: DockWidgetFlags,
    core: DockCoreElements,
) -> VerticalDockBudget {
    let mut selected = DockWidgetFlags::default();
    let show_stats = stats_enabled
        && vertical_budget_fits_with_core(
            item_count,
            stack_count,
            max_dock_h,
            dock_w,
            true,
            selected,
            core,
        )
        .is_some();

    macro_rules! try_vert {
        ($field:ident) => {
            if want.$field {
                let mut candidate = selected;
                candidate.$field = true;
                if vertical_budget_fits_with_core(
                    item_count,
                    stack_count,
                    max_dock_h,
                    dock_w,
                    show_stats,
                    candidate,
                    core,
                )
                .is_some()
                {
                    selected.$field = true;
                }
            }
        };
    }

    try_vert!(has_update);
    try_vert!(want_dnd);
    try_vert!(want_awake);
    try_vert!(want_battery);
    try_vert!(want_weather);
    try_vert!(want_ai);
    try_vert!(want_timer);
    try_vert!(want_shelf);
    try_vert!(want_tools);
    try_vert!(want_media);

    let (fixed, dividers) = compute_vertical_fixed_non_item_h_for_selection(
        item_count,
        show_stats,
        selected,
        stack_count,
        core,
    );
    let avail = (max_dock_h - fixed).max(0.0);
    compute_vertical_dock_budget_for_avail(
        item_count,
        stack_count,
        avail,
        dock_w,
        fixed,
        show_stats,
        selected,
        dividers,
    )
}

#[allow(dead_code)]
fn compute_vertical_dock_budget(
    item_count: usize,
    stack_count: usize,
    max_dock_h: f32,
    dock_w: f32,
    has_update: bool,
) -> VerticalDockBudget {
    compute_vertical_dock_budget_with_widgets(
        item_count,
        stack_count,
        max_dock_h,
        dock_w,
        true,
        DockWidgetFlags {
            has_update,
            ..Default::default()
        },
    )
}

struct HitZone {
    rect: D2D_RECT_F,
    visual_rect: D2D_RECT_F,
    action: DockAction,
    accent: (f32, f32, f32),
    #[allow(dead_code)]
    tooltip: Option<String>,
}

struct DragState {
    id: String,
    press_x: f32,
    press_y: f32,
    grab_offset: f32,
    drag_pos: f32,
    vertical: bool,
    pinned_index: usize,
    active: bool,
}

#[derive(Default)]
struct DockPointerState {
    press_active: bool,
    drag: Option<DragState>,
}

impl DockPointerState {
    fn is_dragging(&self) -> bool {
        self.drag.as_ref().map(|d| d.active).unwrap_or(false)
    }

    fn cancel_drag(&mut self) {
        self.press_active = false;
        self.drag = None;
    }

    fn on_mouse_down(
        &mut self,
        x: f32,
        y: f32,
        vertical: bool,
        hits: &[HitZone],
        items: &[DockAppItem],
    ) -> bool {
        self.drag = None;
        self.press_active = false;
        for z in hits {
            if point_in_rect(x, y, z.rect) {
                self.press_active = true;
                if let DockAction::ActivateApp(idx) = z.action {
                    if let Some(item) = items.get(idx) {
                        if item.is_pinned {
                            let center = if vertical {
                                (z.rect.top + z.rect.bottom) * 0.5
                            } else {
                                (z.rect.left + z.rect.right) * 0.5
                            };
                            let coord = if vertical { y } else { x };
                            let pinned_idx = items
                                .iter()
                                .take(idx)
                                .filter(|it| it.is_pinned)
                                .count();
                            self.drag = Some(DragState {
                                id: item.id.clone(),
                                press_x: x,
                                press_y: y,
                                grab_offset: coord - center,
                                drag_pos: center,
                                vertical,
                                pinned_index: pinned_idx,
                                active: false,
                            });
                            return true;
                        }
                    }
                }
                return false;
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn on_mouse_move(
        &mut self,
        x: f32,
        y: f32,
        left_down: bool,
        items: &[DockAppItem],
        pinned_slot_centers: &[(String, f32)],
        strip_start: f32,
        base_slot: f32,
    ) -> (bool, Option<(String, usize)>) {
        if (self.press_active || self.drag.is_some()) && !left_down {
            self.cancel_drag();
            return (false, None);
        }

        let pinned_count = items.iter().filter(|it| it.is_pinned).count();
        let slot_step = effective_rest_slot(base_slot);
        let Some(drag) = self.drag.as_mut() else {
            return (false, None);
        };

        let coord = if drag.vertical { y } else { x };
        let press_coord = if drag.vertical {
            drag.press_y
        } else {
            drag.press_x
        };

        let mut became_active = false;
        if !drag.active {
            if (coord - press_coord).abs() < 6.0 {
                return (false, None);
            }
            drag.active = true;
            became_active = true;
        }

        let use_rendered_slots = pinned_slot_centers.len() == pinned_count && pinned_count > 0;
        let (min_pos, max_pos) = if use_rendered_slots {
            (
                pinned_slot_centers
                    .first()
                    .map(|(_, c)| *c)
                    .unwrap_or(strip_start + slot_step * 0.5),
                pinned_slot_centers
                    .last()
                    .map(|(_, c)| *c)
                    .unwrap_or(strip_start + slot_step * 0.5),
            )
        } else {
            (
                strip_start + slot_step * 0.5,
                strip_start + (pinned_count.saturating_sub(1) as f32 + 0.5) * slot_step,
            )
        };

        let raw_pos = coord - drag.grab_offset;
        drag.drag_pos = if pinned_count <= 1 || raw_pos < min_pos {
            min_pos + rubberband(raw_pos - min_pos, slot_step)
        } else if raw_pos > max_pos {
            max_pos + rubberband(raw_pos - max_pos, slot_step)
        } else {
            raw_pos
        };

        if pinned_count <= 1 {
            return (became_active, None);
        }

        let cur_idx = items
            .iter()
            .filter(|it| it.is_pinned)
            .position(|it| it.id == drag.id)
            .unwrap_or(drag.pinned_index);
        let target_idx = if use_rendered_slots {
            compute_drag_target_index(drag.drag_pos, pinned_slot_centers).unwrap_or(cur_idx)
        } else {
            let rel = ((drag.drag_pos - strip_start) / slot_step).floor() as isize;
            rel.clamp(0, (pinned_count - 1) as isize) as usize
        };

        if target_idx != cur_idx {
            drag.pinned_index = target_idx;
            return (became_active, Some((drag.id.clone(), target_idx)));
        }

        (became_active, None)
    }

    fn on_mouse_up(&mut self, click_hit: Option<DockAction>) -> (bool, Option<DockAction>) {
        let had_press = std::mem::replace(&mut self.press_active, false);
        if let Some(drag) = self.drag.take() {
            if drag.active {
                return (true, None);
            }
        }
        if had_press {
            (false, click_hit)
        } else {
            (false, None)
        }
    }
}

fn rubberband(overshoot: f32, dimension: f32) -> f32 {
    let c = 0.28;
    (overshoot * dimension * c) / (dimension + c * overshoot.abs())
}

/// Computes the target pinned index by matching `drag_pos` against the actual rendered
/// slot centers (handling magnified widths/heights cleanly without jumping on drag activation).
fn compute_drag_target_index(drag_pos: f32, pinned_slots: &[(String, f32)]) -> Option<usize> {
    if pinned_slots.is_empty() {
        return None;
    }
    pinned_slots
        .iter()
        .enumerate()
        .min_by(|(_, (_, a)), (_, (_, b))| (drag_pos - a).abs().total_cmp(&(drag_pos - b).abs()))
        .map(|(i, _)| i)
}

/// Computes adaptive `(base_slot, icon_base, mag_slot_gain)` along the Dock's primary axis,
/// smoothly shrinking slot spacing when many apps are pinned on shorter screens so nothing clips.
#[cfg_attr(not(test), allow(dead_code))]
fn compute_app_slot_metrics(
    item_count: usize,
    avail_apps_len: f32,
    dock_thickness: f32,
    vertical: bool,
) -> (f32, f32, f32) {
    let ideal_slot = 40.0_f32;
    let avail = avail_apps_len.max(0.0);
    let base_slot = if item_count > 0 && (item_count as f32 * ideal_slot) > avail {
        (avail / item_count as f32).clamp(1.0, ideal_slot)
    } else {
        ideal_slot
    };
    let max_icon = if vertical {
        (dock_thickness - 10.0).clamp(16.0, 32.0)
    } else {
        32.0
    };
    let icon_base = (base_slot - 8.0).clamp(12.0, max_icon).min(base_slot);
    let shrink_ratio = (base_slot / ideal_slot).clamp(0.0, 1.0);
    let mag_slot_gain = 26.0 * shrink_ratio;
    (base_slot, icon_base, mag_slot_gain)
}

/// Computes the Dock glass capsule rect inside the host window for any of the 4 screen edges.
fn compute_dock_capsule_rect(
    pos: DockPosition,
    host_w: f32,
    host_h: f32,
    dock_len: f32,
    dock_thickness: f32,
    gap: f32,
    hide_progress: f32,
) -> D2D_RECT_F {
    let slide = hide_progress * (dock_thickness + gap + 20.0);
    match pos {
        DockPosition::Bottom => {
            let x0 = ((host_w - dock_len) * 0.5).max(8.0);
            let y0 = host_h - dock_thickness - gap + slide;
            rect_f(x0, y0, dock_len, dock_thickness)
        }
        DockPosition::Top => {
            let x0 = ((host_w - dock_len) * 0.5).max(8.0);
            let y0 = gap - slide;
            rect_f(x0, y0, dock_len, dock_thickness)
        }
        DockPosition::Left => {
            let x0 = gap - slide;
            let y0 = ((host_h - dock_len) * 0.5).max(8.0);
            rect_f(x0, y0, dock_thickness, dock_len)
        }
        DockPosition::Right => {
            let x0 = host_w - dock_thickness - gap + slide;
            let y0 = ((host_h - dock_len) * 0.5).max(8.0);
            rect_f(x0, y0, dock_thickness, dock_len)
        }
    }
}

/// Computes inward icon lift `(dx, dy)` pointing away from the active screen edge.
fn inward_lift_offset(pos: DockPosition, lift: f32) -> (f32, f32) {
    match pos {
        DockPosition::Bottom => (0.0, -lift),
        DockPosition::Top => (0.0, lift),
        DockPosition::Left => (lift, 0.0),
        DockPosition::Right => (-lift, 0.0),
    }
}

/// Splits a clock string like `"12:34 AM"` into `("12:34", Some("AM"))` for crisp 2-line side docks.
fn split_clock_lines(clock_text: &str) -> (&str, Option<&str>) {
    let trimmed = clock_text.trim();
    if let Some((time, suffix)) = trimmed.split_once(' ') {
        (time, Some(suffix.trim()).filter(|s| !s.is_empty()))
    } else {
        (trimmed, None)
    }
}

pub struct DockView {
    pub surface: CompositionSurface,
    pub host_width: f32,
    pub host_height: f32,
    pub dock_rect: D2D_RECT_F,
    pub is_hidden: bool,
    update_tag: Option<String>,
    app_badges: HashMap<String, u32>,
    hide_spring: Spring,
    last_overlap_check: Instant,
    has_overlap: bool,
    mouse_pos: Option<(f32, f32)>,
    hover_leave_at: Option<Instant>,
    icon_springs: Vec<Spring>,
    launch_anims: HashMap<String, LaunchAnim>,
    droplet_x: Spring,
    droplet_y: Spring,
    droplet_w: Spring,
    droplet_h: Spring,
    droplet_alpha: Spring,
    droplet_press: Spring,
    droplet_color: [Spring; 3],
    droplet_initialized: bool,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
    icon_accents: HashMap<String, (f32, f32, f32)>,
    stack_custom_icons: CustomIconCache<ID2D1Bitmap1>,
    ai_logos: HashMap<AiProvider, ID2D1Bitmap1>,
    weather_icons: HashMap<WeatherKind, ID2D1Bitmap1>,
    media_art_key: String,
    media_art_bmp: Option<ID2D1Bitmap1>,
    recycle_bmp: Option<ID2D1Bitmap1>,
    recycle_accent: (f32, f32, f32),
    hits: Vec<HitZone>,
    hovered_tooltip: Option<(String, f32, f32, f32)>,
    pub tooltip_rect: Option<D2D_RECT_F>,
    apps_start_axis: Option<f32>,
    rest_apps_start_axis: Option<f32>,
    apps_end_axis: Option<f32>,
    current_base_slot: f32,
    last_vertical: bool,
    pinned_slot_centers: Vec<(String, f32)>,
    pointer: DockPointerState,
    fmt_label: IDWriteTextFormat,
    fmt_value: IDWriteTextFormat,
    fmt_clock: IDWriteTextFormat,
    fmt_side_stat: IDWriteTextFormat,
    fmt_side_clock_top: IDWriteTextFormat,
    fmt_side_clock_sub: IDWriteTextFormat,
    fmt_media_title: IDWriteTextFormat,
    fmt_media_artist: IDWriteTextFormat,
    fmt_weather_temp: IDWriteTextFormat,
    fmt_weather_hilo: IDWriteTextFormat,
    fmt_side_weather_temp: IDWriteTextFormat,
    fmt_widget_val: IDWriteTextFormat,
    fmt_side_widget: IDWriteTextFormat,
    fmt_stock_name: IDWriteTextFormat,
    fmt_stock_pct: IDWriteTextFormat,
    fmt_tip: IDWriteTextFormat,
    fmt_badge: IDWriteTextFormat,
}

fn apply_update_tag(state: &mut Option<String>, tag: Option<String>) -> bool {
    if *state == tag {
        false
    } else {
        *state = tag;
        true
    }
}

/// Normalizes an application display name, executable name, or AUMID fragment into a
/// canonical lowercase key for matching Windows toast notifications to Dock icons.
pub fn normalize_badge_app_key(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return String::new();
    }
    if let Some(stripped) = s.strip_suffix(".exe") {
        s = stripped.to_string();
    }
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c
            } else {
                ' '
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    match collapsed.as_str() {
        "google chrome" | "chrome" => "chrome".to_string(),
        "microsoft edge" | "msedge" | "edge" => "edge".to_string(),
        "ms teams" | "msteams" | "microsoft teams" | "teams" => "teams".to_string(),
        "visual studio code" | "vscode" | "code" => "code".to_string(),
        "mozilla firefox" | "firefox" => "firefox".to_string(),
        "mozilla thunderbird" | "thunderbird" => "thunderbird".to_string(),
        "telegram desktop" | "telegram" => "telegram".to_string(),
        "outlook new" | "olk" | "microsoft outlook" | "outlook" => "outlook".to_string(),
        "whatsapp root" | "whatsapp" => "whatsapp".to_string(),
        _ => collapsed,
    }
}

pub fn badge_keys_for_app_item(item: &DockAppItem) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::with_capacity(4);
    let mut push_candidate = |k: String| {
        if !k.is_empty() && !candidates.contains(&k) {
            candidates.push(k);
        }
    };
    let name_key = normalize_badge_app_key(&item.name);
    push_candidate(name_key.clone());
    if let Some(last_tok) = name_key.split_whitespace().last() {
        push_candidate(last_tok.to_string());
    }
    let path_hint = if !item.exe_path.is_empty() {
        item.exe_path.as_str()
    } else {
        item.launch_target.as_str()
    };
    if !path_hint.is_empty() {
        if let Some(stem) = Path::new(path_hint).file_stem().and_then(|s| s.to_str()) {
            let stem_key = normalize_badge_app_key(stem);
            push_candidate(stem_key.clone());
            if let Some(last_tok) = stem_key.split_whitespace().last() {
                push_candidate(last_tok.to_string());
            }
        }
    }
    candidates
}

fn badge_count_for_item(item: &DockAppItem, badges: &HashMap<String, u32>) -> u32 {
    if badges.is_empty() {
        return 0;
    }
    let candidates = badge_keys_for_app_item(item);

    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut total: u32 = 0;
    for (raw_k, &count) in badges {
        if count == 0 {
            continue;
        }
        let norm_k = normalize_badge_app_key(raw_k);
        if norm_k.is_empty() || seen_keys.contains(&norm_k) {
            continue;
        }
        if candidates.iter().any(|c| c == &norm_k) {
            seen_keys.insert(norm_k);
            total = total.saturating_add(count);
        }
    }
    total
}

fn format_badge_count(count: u32) -> Option<String> {
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".to_string()),
    }
}

fn badge_pill_rect(
    icon_rect: D2D_RECT_F,
    text: &str,
    host_width: f32,
    host_height: f32,
) -> D2D_RECT_F {
    let icon_size = (icon_rect.right - icon_rect.left).max(16.0);
    let h = (15.5 + ((icon_size - 36.0) / 28.0).clamp(0.0, 1.0) * 1.0).clamp(15.5, 16.5);
    let w = match text.len() {
        0 | 1 => h,
        2 => (h + 5.0).clamp(20.5, 22.0),
        _ => (h + 8.0).clamp(23.5, 24.5),
    };
    let raw_x = icon_rect.right - w * 0.78;
    let raw_y = icon_rect.top - h * 0.18;
    let margin = 2.0;
    let max_x = (host_width - w - margin).max(margin);
    let max_y = (host_height - h - margin).max(margin);
    rect_f(raw_x.clamp(margin, max_x), raw_y.clamp(margin, max_y), w, h)
}

impl DockView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        host_width: u32,
        host_height: u32,
        dpi_scale: f32,
    ) -> windows::core::Result<Self> {
        let surface = CompositionSurface::new(gfx, hwnd, host_width, host_height, dpi_scale)?;
        let recycle_raw = extract_icon(RECYCLE_BIN_SHELL, 64);
        let recycle_accent = recycle_raw
            .as_ref()
            .map(extract_dominant_accent)
            .unwrap_or(DEFAULT_PLATINUM_ACCENT);
        let recycle_bmp = recycle_raw.and_then(|raw| {
            gfx.load_bitmap_from_bgra(&surface.dc, raw.width, raw.height, &raw.bgra)
                .ok()
        });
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

        Ok(Self {
            fmt_label: gfx.create_text_format(9.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_value: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_clock: gfx.create_text_format(
                13.0,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_side_stat: gfx.create_text_format(
                9.2,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_side_clock_top: gfx.create_text_format(
                11.0,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_side_clock_sub: gfx.create_text_format(
                8.5,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_media_title: gfx.create_text_format(
                10.5,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_media_artist: gfx.create_text_format(
                9.0,
                FontWeight::Normal,
                TextAlign::Left,
                false,
            )?,
            fmt_weather_temp: gfx.create_text_format(
                11.5,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_weather_hilo: gfx.create_text_format(
                8.5,
                FontWeight::Normal,
                TextAlign::Left,
                false,
            )?,
            fmt_side_weather_temp: gfx.create_text_format(
                9.5,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_widget_val: gfx.create_text_format(
                11.0,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_side_widget: gfx.create_text_format(
                8.5,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_stock_name: gfx.create_text_format(
                8.5,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_stock_pct: gfx.create_text_format(
                10.0,
                FontWeight::SemiBold,
                TextAlign::Right,
                false,
            )?,
            fmt_tip: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_badge: gfx.create_text_format(9.5, FontWeight::Bold, TextAlign::Center, false)?,
            surface,
            host_width: host_width as f32 / dpi_scale,
            host_height: host_height as f32 / dpi_scale,
            dock_rect: rect_f(0.0, 0.0, 0.0, 0.0),
            is_hidden: false,
            update_tag: None,
            app_badges: HashMap::new(),
            hide_spring: Spring::smooth(0.0),
            last_overlap_check: Instant::now(),
            has_overlap: false,
            mouse_pos: None,
            hover_leave_at: None,
            icon_springs: Vec::new(),
            launch_anims: HashMap::new(),
            droplet_x: Spring::liquid_droplet(0.0),
            droplet_y: Spring::liquid_droplet(0.0),
            droplet_w: Spring::liquid_droplet(36.0),
            droplet_h: Spring::liquid_droplet(36.0),
            droplet_alpha: Spring::liquid_morph(0.0),
            droplet_press: Spring::liquid_thumb(0.0),
            droplet_color: [
                Spring::liquid_morph(DEFAULT_PLATINUM_ACCENT.0),
                Spring::liquid_morph(DEFAULT_PLATINUM_ACCENT.1),
                Spring::liquid_morph(DEFAULT_PLATINUM_ACCENT.2),
            ],
            droplet_initialized: false,
            gpu_icons: HashMap::new(),
            icon_accents: HashMap::new(),
            stack_custom_icons: CustomIconCache::default(),
            ai_logos,
            weather_icons,
            media_art_key: String::new(),
            media_art_bmp: None,
            recycle_bmp,
            recycle_accent,
            hits: Vec::new(),
            hovered_tooltip: None,
            tooltip_rect: None,
            apps_start_axis: None,
            rest_apps_start_axis: None,
            apps_end_axis: None,
            current_base_slot: 40.0,
            last_vertical: false,
            pinned_slot_centers: Vec::new(),
            pointer: DockPointerState::default(),
        })
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        if pos.is_some() {
            self.hover_leave_at = None;
        } else if self.mouse_pos.is_some() {
            self.hover_leave_at = Some(Instant::now());
        }
        self.mouse_pos = pos;
    }

    pub fn set_update_available(&mut self, tag: Option<String>) -> bool {
        apply_update_tag(&mut self.update_tag, tag)
    }

    pub fn set_app_badges(&mut self, badges: HashMap<String, u32>) -> bool {
        if self.app_badges == badges {
            false
        } else {
            self.app_badges = badges;
            true
        }
    }

    /// Resets transient hover, drag, and droplet spring state when the Dock moves to a new edge
    /// so the droplet and magnification snap cleanly to the new orientation axis.
    pub fn reset_for_edge_change(&mut self) {
        self.mouse_pos = None;
        self.hover_leave_at = None;
        self.droplet_initialized = false;
        self.droplet_alpha.snap(0.0);
        self.droplet_press.snap(0.0);
        self.pointer.cancel_drag();
        self.hovered_tooltip = None;
        self.tooltip_rect = None;
        self.hits.clear();
        self.pinned_slot_centers.clear();
        self.apps_start_axis = None;
        self.rest_apps_start_axis = None;
        self.apps_end_axis = None;
        self.current_base_slot = 40.0;
        for sp in &mut self.icon_springs {
            sp.snap(1.0);
        }
        self.launch_anims.clear();
    }

    pub fn trigger_launch_anim(
        &mut self,
        item_idx: usize,
        items: &[DockAppItem],
        cfg: &AppConfig,
    ) {
        trigger_launch_anim_in(
            &mut self.launch_anims,
            item_idx,
            items,
            &self.icon_accents,
            cfg,
        );
    }

    pub fn is_animating(&self) -> bool {
        if !self.launch_anims.is_empty() || self.is_dragging() {
            return true;
        }
        if !self.hide_spring.is_settled()
            || !self.droplet_alpha.is_settled()
            || !self.droplet_press.is_settled()
        {
            return true;
        }
        if self.droplet_alpha.value > 0.004
            && (!self.droplet_x.is_settled()
                || !self.droplet_y.is_settled()
                || !self.droplet_w.is_settled()
                || !self.droplet_h.is_settled()
                || self.droplet_color.iter().any(|c| !c.is_settled()))
        {
            return true;
        }
        self.icon_springs.iter().any(|s| !s.is_settled())
    }

    pub fn hovered_running_app(&self, items: &[DockAppItem]) -> Option<HoveredAppAnchor> {
        if self.is_hidden {
            return None;
        }
        hovered_running_app_from_hits(&self.hits, self.mouse_pos, self.is_dragging(), items)
    }

    pub fn stack_anchor_rect(&self, stack_idx: usize) -> Option<D2D_RECT_F> {
        stack_anchor_rect_from_hits(&self.hits, stack_idx)
    }

    pub fn is_dragging(&self) -> bool {
        self.pointer.is_dragging()
    }

    pub fn on_mouse_down(
        &mut self,
        x: f32,
        y: f32,
        vertical: bool,
        items: &[DockAppItem],
    ) -> bool {
        if self.hits.iter().any(|z| point_in_rect(x, y, z.rect)) {
            self.droplet_press.target = 1.0;
        }
        self.pointer.on_mouse_down(x, y, vertical, &self.hits, items)
    }

    pub fn on_mouse_move(
        &mut self,
        x: f32,
        y: f32,
        left_down: bool,
        items: &[DockAppItem],
    ) -> Option<(String, usize)> {
        self.set_mouse(Some((x, y)));
        let vertical = self
            .pointer
            .drag
            .as_ref()
            .map(|d| d.vertical)
            .unwrap_or(self.last_vertical);
        let strip_start = self
            .apps_start_axis
            .filter(|v| v.is_finite())
            .unwrap_or(if vertical {
                self.dock_rect.top + 88.0
            } else {
                self.dock_rect.left + 100.0
            });
        let (became_active, reorder) = self.pointer.on_mouse_move(
            x,
            y,
            left_down,
            items,
            &self.pinned_slot_centers,
            strip_start,
            effective_rest_slot(self.current_base_slot),
        );
        if became_active {
            self.hovered_tooltip = None;
            self.tooltip_rect = None;
        }
        reorder
    }

    pub fn cancel_drag(&mut self) {
        self.droplet_press.target = 0.0;
        self.pointer.cancel_drag();
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32) -> (bool, Option<DockAction>) {
        self.droplet_press.target = 0.0;
        let click_hit = self.click(x, y);
        self.pointer.on_mouse_up(click_hit)
    }

    pub fn trigger_droplet_pulse(&mut self, cfg: &AppConfig) {
        if cfg.liquid_lens_enabled {
            self.droplet_press.velocity -= 4.5;
        }
    }

    pub fn reveal_temporarily(&mut self) {
        self.is_hidden = false;
        self.hide_spring.target = 0.0;
        self.hover_leave_at = Some(Instant::now());
    }

    pub fn is_fully_hidden(&self) -> bool {
        self.is_hidden && self.hide_spring.value >= 0.98
    }

    pub fn resize_host(&mut self, width: u32, height: u32, dpi_scale: f32) {
        if self.surface.resize(width, height, dpi_scale).is_ok() {
            self.host_width = width as f32 / dpi_scale;
            self.host_height = height as f32 / dpi_scale;
        }
    }

    pub fn click(&self, x: f32, y: f32) -> Option<DockAction> {
        for z in &self.hits {
            if point_in_rect(x, y, z.rect) {
                return Some(z.action);
            }
        }
        None
    }

    pub fn hit_center(&self, target: DockAction) -> Option<(f32, f32)> {
        self.hits.iter().find(|z| z.action == target).map(|z| {
            (
                (z.visual_rect.left + z.visual_rect.right) * 0.5,
                (z.visual_rect.top + z.visual_rect.bottom) * 0.5,
            )
        })
    }

    pub fn wheel(&self, x: f32, y: f32, delta: i32) -> Option<DockAction> {
        for z in &self.hits {
            if matches!(z.action, DockAction::ToggleAudioPopup)
                && point_in_rect(x, y, z.rect)
            {
                return Some(DockAction::AdjustVolume(if delta > 0 { 4 } else { -4 }));
            }
        }
        None
    }

    fn ensure_gpu_icon(&mut self, gfx: &GfxContext, id: &str, raw: Option<&RawIcon>) {
        if !self.icon_accents.contains_key(id) {
            if let Some(r) = raw {
                self.icon_accents
                    .insert(id.to_string(), extract_dominant_accent(r));
            }
        }
        if self.gpu_icons.contains_key(id) {
            return;
        }
        if let Some(r) = raw {
            if let Ok(bmp) = gfx.load_bitmap_from_bgra(&self.surface.dc, r.width, r.height, &r.bgra)
            {
                self.gpu_icons.insert(id.to_string(), bmp);
            }
        }
    }

    /// Uploads pre-decoded custom stack icon pixels onto the GPU without performing any disk or Shell I/O.
    /// Passing `None` (or invalid pixels) removes any cached bitmap for `path` instead of caching a sticky `None`.
    pub fn set_stack_custom_icon_pixels(
        &mut self,
        gfx: &GfxContext,
        path: &str,
        icon: Option<RawIcon>,
    ) {
        let key = path.trim();
        if key.is_empty() {
            return;
        }
        let bmp = icon.and_then(|raw| {
            if !is_valid_raw_icon(&raw, MAX_CUSTOM_ICO_DIM) {
                return None;
            }
            gfx.load_bitmap_from_bgra(&self.surface.dc, raw.width, raw.height, &raw.bgra)
                .ok()
        });
        self.stack_custom_icons.set(key, bmp);
    }

    /// Explicitly removes any cached GPU bitmap for `path` so reselected or replaced files refresh immediately.
    pub fn invalidate_stack_custom_icon(&mut self, path: &str) {
        self.stack_custom_icons.invalidate(path);
    }

    /// Clears all cached custom stack icon bitmaps (e.g. on ResetDefaults).
    pub fn clear_stack_custom_icons(&mut self) {
        self.stack_custom_icons.clear();
    }

    /// Returns whether a GPU bitmap is already cached for `path`.
    pub fn has_stack_custom_icon(&self, path: &str) -> bool {
        self.stack_custom_icons.contains(path)
    }

    fn prune_stack_custom_icons(&mut self, stacks: &[DockStackConfig]) {
        if self.stack_custom_icons.len() > 16 {
            let active_paths: HashSet<&str> = stacks
                .iter()
                .take(MAX_DOCK_STACKS)
                .filter_map(|s| s.custom_icon_path.as_deref())
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect();
            self.stack_custom_icons.retain_active(&active_paths);
        }
    }

    /// Advances springs & auto-hide state; returns true if another frame should render.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        dt: f32,
        cfg: &AppConfig,
        items: &[DockAppItem],
        cursor_at_dock_edge: bool,
        popup_open: bool,
        suppressed_fullscreen: bool,
        active_mon_bounds: RECT,
    ) -> bool {
        let mut animating = false;
        let pos = cfg.dock_position;
        let vertical = pos.is_vertical();
        self.last_vertical = vertical;

        if self.icon_springs.len() != items.len() {
            self.icon_springs
                .resize(items.len(), Spring::dock_fisheye(1.0));
        }

        // Smart Auto-Hide check every 250ms — hide ONLY when an app on the active Dock monitor is maximized
        if cfg.smart_auto_hide && self.last_overlap_check.elapsed().as_millis() >= 250 {
            self.last_overlap_check = Instant::now();
            self.has_overlap = any_maximized_app_on_monitor(items, active_mon_bounds);
        } else if !cfg.smart_auto_hide {
            self.has_overlap = false;
        }

        let dragging = self.is_dragging();
        if dragging {
            animating = true;
        }

        let want_hide = !dragging
            && (suppressed_fullscreen
                || (cfg.smart_auto_hide
                    && self.has_overlap
                    && !popup_open
                    && self.mouse_pos.is_none()
                    && !cursor_at_dock_edge
                    && self
                        .hover_leave_at
                        .map(|t| t.elapsed().as_millis() >= 380)
                        .unwrap_or(true)));

        self.is_hidden = want_hide;
        self.hide_spring.target = if want_hide { 1.0 } else { 0.0 };
        if self.hide_spring.step(dt) {
            animating = true;
        }

        // Compute fisheye spring targets from rest centers (immune to edge wobble) along X or Y
        let (rest_apps_start, band_start, band_end, base_slot, fisheye_sigma) =
            resolve_dock_fisheye_params(
                pos,
                self.dock_rect,
                self.rest_apps_start_axis,
                self.apps_start_axis,
                self.apps_end_axis,
                self.current_base_slot,
                items.len(),
                cfg.dock_stacks.len(),
                self.update_tag.is_some(),
                cfg,
            );

        if update_app_fisheye_springs_with_band(
            pos,
            self.dock_rect,
            rest_apps_start,
            band_start,
            band_end,
            base_slot,
            fisheye_sigma,
            self.mouse_pos,
            self.is_hidden,
            dragging,
            cfg,
            dt,
            &mut self.icon_springs,
        ) {
            animating = true;
        }

        // Liquid Lift & Pulse app-opening animations (auto-removes settled entries for 0% idle GPU)
        if !cfg.launch_animation_enabled {
            self.launch_anims.clear();
        } else if step_launch_anims(&mut self.launch_anims, dt, items) {
            animating = true;
        }

        // Liquid Glass Hover Droplet spring physics (glides along X on Bottom/Top or Y on Left/Right)
        let hovered_target = if cfg.liquid_lens_enabled && !dragging && !self.is_hidden {
            self.mouse_pos.and_then(|(mx, my)| {
                self.hits.iter().find_map(|z| {
                    if point_in_rect(mx, my, z.rect) {
                        Some(droplet_target_for_zone(z, cfg.dock_height, vertical))
                    } else {
                        None
                    }
                })
            })
        } else {
            None
        };

        if let Some((tx, ty, tw, th, (ar, ag, ab))) = hovered_target {
            if !self.droplet_initialized {
                self.droplet_x.snap(tx);
                self.droplet_y.snap(ty);
                self.droplet_w.snap(tw);
                self.droplet_h.snap(th);
                self.droplet_color[0].snap(ar);
                self.droplet_color[1].snap(ag);
                self.droplet_color[2].snap(ab);
                self.droplet_initialized = true;
            } else {
                self.droplet_x.target = tx;
                self.droplet_y.target = ty;
                self.droplet_w.target = tw;
                self.droplet_h.target = th;
                self.droplet_color[0].target = ar;
                self.droplet_color[1].target = ag;
                self.droplet_color[2].target = ab;
            }
            self.droplet_alpha.target = 1.0;
        } else {
            self.droplet_alpha.target = 0.0;
            self.droplet_press.target = 0.0;
        }

        if self.droplet_alpha.step(dt) {
            animating = true;
        }
        if self.droplet_press.step(dt) {
            animating = true;
        }
        if self.droplet_alpha.value > 0.004 || self.droplet_alpha.target > 0.004 {
            if self.droplet_x.step(dt) {
                animating = true;
            }
            if self.droplet_y.step(dt) {
                animating = true;
            }
            if self.droplet_w.step(dt) {
                animating = true;
            }
            if self.droplet_h.step(dt) {
                animating = true;
            }
            for c in &mut self.droplet_color {
                if c.step(dt) {
                    animating = true;
                }
            }
        } else if self.droplet_alpha.target <= 0.0 {
            self.droplet_initialized = false;
        }

        animating
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        items: &[DockAppItem],
        audio: AudioState,
        stats: &SystemSnapshot,
        widgets: &DockWidgetsData<'_>,
        popup_open: bool,
    ) {
        for item in items {
            self.ensure_gpu_icon(gfx, &item.id, item.icon.as_ref());
        }
        self.prune_stack_custom_icons(&cfg.dock_stacks);

        if !cfg.widget_media.on_dock() || !widgets.media.has_session {
            self.media_art_key.clear();
            self.media_art_bmp = None;
        } else if widgets.media.art_key != self.media_art_key {
            self.media_art_key = widgets.media.art_key.clone();
            self.media_art_bmp = widgets
                .media
                .art_bytes
                .as_deref()
                .map(|v| v.as_slice())
                .and_then(|b| gfx.load_bitmap_from_bytes(&self.surface.dc, b).ok());
        }

        if cfg.dock_position.is_vertical() {
            self.render_vertical(cfg, items, audio, stats, widgets, popup_open);
        } else {
            self.render_horizontal(cfg, items, audio, stats, widgets, popup_open);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_horizontal(
        &mut self,
        cfg: &AppConfig,
        items: &[DockAppItem],
        audio: AudioState,
        stats: &SystemSnapshot,
        widgets: &DockWidgetsData<'_>,
        popup_open: bool,
    ) {
        let media = widgets.media;
        let weather = widgets.weather;
        let pos = cfg.dock_position;
        let dock_h = cfg.dock_height;
        let audio_w = 44.0f32;
        let stats_w = HORIZ_STATS_W;
        let clock_w = 96.0f32;
        let pad_x = 12.0f32;
        let max_dock_w = (self.host_width - 16.0).max(0.0);
        let core = DockCoreElements::from_cfg(cfg);
        let budget = compute_horizontal_dock_widgets_budget_with_core(
            cfg.dock_stacks.len(),
            items.len(),
            max_dock_w,
            dock_h,
            cfg.dock_stats_enabled,
            DockWidgetFlags::from_cfg(cfg, self.update_tag.is_some()),
            core,
        );
        let show_update_btn = budget.show_update_btn;
        let fixed_w = budget.fixed_w;
        let avail_apps_w = budget.avail_apps_w;
        let base_slot = budget.app_slot;
        let icon_base = budget.app_icon_base;
        let mag_gain = budget.mag_gain;
        self.current_base_slot = base_slot;
        self.last_vertical = false;

        // Calculate live slot widths (so dock sides glide smoothly in exact lockstep with icons!)
        let (slot_widths, apps_total_w) = compute_active_app_slots(
            items.len(),
            base_slot,
            mag_gain,
            avail_apps_w,
            &self.icon_springs,
        );

        let total_w = fixed_w + apps_total_w;
        self.dock_rect = compute_dock_capsule_rect(
            pos,
            self.host_width,
            self.host_height,
            total_w,
            dock_h,
            cfg.dock_bottom_gap,
            self.hide_spring.value,
        );
        let rest_dock_rect = compute_dock_capsule_rect(
            pos,
            self.host_width,
            self.host_height,
            fixed_w + items.len() as f32 * base_slot,
            dock_h,
            cfg.dock_bottom_gap,
            self.hide_spring.value,
        );
        let leading_offset = compute_app_strip_leading_offset(false, core, budget.dividers);
        self.apps_start_axis = Some(self.dock_rect.left + leading_offset);
        self.rest_apps_start_axis = Some(rest_dock_rect.left + leading_offset);
        self.apps_end_axis = Some(self.dock_rect.left + leading_offset + apps_total_w);
        let x0 = self.dock_rect.left;
        let y0 = self.dock_rect.top;

        self.hits.clear();
        self.hovered_tooltip = None;
        self.tooltip_rect = None;

        self.surface.begin_draw();

        if self.hide_spring.value < 0.99 {
            let tokens = ThemeTokens::from_config(cfg);
            let is_liquid = cfg.is_liquid_glass();
            self.draw_capsule_and_droplet(cfg, false);

            let mut cx = x0 + pad_x;
            let mid_y = y0 + dock_h * 0.5;
            let util_max_h = (dock_h - 10.0).clamp(28.0, 36.0);
            let is_top = pos.is_top();
            let hit_y_top = if is_top { 0.0 } else { y0 };
            let hit_y_h = if is_top {
                y0 + dock_h
            } else {
                self.host_height - y0
            };

            let glyph_col = if is_liquid {
                (1.0, 1.0, 1.0, 0.96)
            } else {
                (0.94, 0.95, 0.97, 0.92)
            };
            let div_col = if is_liquid {
                (1.0, 1.0, 1.0, 0.28)
            } else {
                (1.0, 1.0, 1.0, 0.18)
            };

            // 1. Windows Start button
            if core.show_start {
                let start_h = util_max_h.min(36.0);
                let start_rect = rect_f(cx, mid_y - start_h * 0.5, 36.0, start_h);
                let start_hit = rect_f(cx - 4.0, hit_y_top, 42.0, hit_y_h);
                if self.is_hovered(start_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, start_rect, 9.0);
                    }
                    self.hovered_tooltip =
                        Some(("Start".into(), start_rect.left + 18.0, mid_y, 0.0));
                }
                self.draw_start_glyph(start_rect.left + 18.0, mid_y);
                self.hits.push(HitZone {
                    rect: start_hit,
                    visual_rect: start_rect,
                    action: DockAction::ToggleStartMenu,
                    accent: (0.18, 0.62, 1.0),
                    tooltip: Some("Start".into()),
                });
                cx += 38.0;
            }

            // 2. Search button
            if core.show_search {
                let search_h = util_max_h.min(34.0);
                let search_rect = rect_f(cx, mid_y - search_h * 0.5, 34.0, search_h);
                let search_hit = rect_f(cx, hit_y_top, 38.0, hit_y_h);
                if self.is_hovered(search_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, search_rect, 9.0);
                    }
                    self.hovered_tooltip = Some((
                        "Search (Alt+Space)".into(),
                        search_rect.left + 17.0,
                        mid_y,
                        0.0,
                    ));
                }
                self.draw_search_glyph(search_rect.left + 17.0, mid_y, glyph_col);
                self.hits.push(HitZone {
                    rect: search_hit,
                    visual_rect: search_rect,
                    action: DockAction::ToggleSpotlight,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("Search".into()),
                });
                cx += 38.0;
            }

            // Hairline divider
            if budget.dividers.show_left_divider {
                self.surface
                    .draw_line(cx + 4.0, y0 + 13.0, cx + 4.0, y0 + dock_h - 13.0, 1.0, div_col);
                cx += 12.0;
            }

            self.apps_start_axis = Some(cx);
            self.pinned_slot_centers.clear();
            let active_drag: Option<(String, f32)> = self
                .pointer
                .drag
                .as_ref()
                .filter(|d| d.active && !d.vertical)
                .map(|d| (d.id.clone(), d.drag_pos));

            // 3. Pinned + Running Apps with smooth fisheye magnification & inward lift
            for (i, item) in items.iter().enumerate() {
                let sw = slot_widths[i];
                if item.is_pinned {
                    self.pinned_slot_centers.push((item.id.clone(), cx + sw * 0.5));
                }
                let sc = self.icon_springs.get(i).map(|s| s.value).unwrap_or(1.0);
                let launch = self.launch_anims.get(&item.id);
                let launch_scale = launch.map(|a| a.scale_factor()).unwrap_or(1.0);
                let launch_lift = launch.map(|a| a.lift.value).unwrap_or(0.0);
                let geom = compute_app_icon_geometry(
                    pos,
                    self.dock_rect,
                    cx,
                    sw,
                    mid_y,
                    icon_base,
                    sc,
                    launch_scale,
                    launch_lift,
                );
                let base_bias_y = if is_top { 1.0 } else { -1.0 };

                let hit = if is_top {
                    rect_f(cx, 0.0, sw, y0 + dock_h + 14.0)
                } else {
                    rect_f(cx, y0 - 14.0, sw, self.host_height - (y0 - 14.0))
                };
                let is_dragged_slot = active_drag
                    .as_ref()
                    .map(|(did, _)| did == &item.id)
                    .unwrap_or(false);

                if is_dragged_slot {
                    let slot_r = rect_f(
                        cx + (sw - icon_base) * 0.5,
                        mid_y - icon_base * 0.5 + base_bias_y,
                        icon_base,
                        icon_base,
                    );
                    self.surface
                        .fill_rounded_rect(slot_r, 9.0, (1.0, 1.0, 1.0, 0.06));
                    self.surface
                        .stroke_rounded_rect(slot_r, 9.0, 1.0, (1.0, 1.0, 1.0, 0.18));
                } else {
                    if self.is_hovered(hit) {
                        self.hovered_tooltip =
                            Some((item.name.clone(), cx + sw * 0.5, mid_y, geom.tooltip_protrusion));
                    }

                    if let Some(anim) = launch {
                        self.draw_launch_fx(
                            geom.slot_cx,
                            geom.slot_cy,
                            pos,
                            icon_base,
                            anim,
                            is_liquid,
                        );
                    }

                    if let Some(bmp) = self.gpu_icons.get(&item.id) {
                        self.surface.draw_bitmap(bmp, geom.bitmap_rect, 1.0);
                    } else {
                        let fb = geom.fallback_rect.right - geom.fallback_rect.left;
                        self.surface.fill_rounded_rect(
                            geom.fallback_rect,
                            8.0f32.min(fb * 0.5),
                            (0.24, 0.26, 0.30, 0.9),
                        );
                    }

                    if item.is_running {
                        let dot_a = if is_liquid {
                            if item.is_active { 1.0 } else { 0.72 }
                        } else if item.is_active {
                            0.96
                        } else {
                            0.54
                        };
                        let dot_y = if is_top {
                            y0 + 2.3
                        } else {
                            y0 + dock_h - 5.5
                        };
                        let max_dot_span = (sw - 2.0).max(2.0);
                        if item.hwnds.len() > 1 {
                            let gap = 2.6f32.min(max_dot_span * 0.25);
                            let pw = (if item.is_active { 6.5_f32 } else { 4.2_f32 })
                                .min(((max_dot_span - gap) * 0.5).max(1.5));
                            let total = pw * 2.0 + gap;
                            let sx = cx + (sw - total) * 0.5;
                            self.surface.fill_rounded_rect(
                                rect_f(sx, dot_y, pw, 3.2),
                                1.6,
                                (1.0, 1.0, 1.0, dot_a),
                            );
                            self.surface.fill_rounded_rect(
                                rect_f(sx + pw + gap, dot_y, pw, 3.2),
                                1.6,
                                (1.0, 1.0, 1.0, dot_a * 0.82),
                            );
                        } else {
                            let dot_w = (if item.is_active { 10.0_f32 } else { 4.5_f32 })
                                .min(max_dot_span);
                            self.surface.fill_rounded_rect(
                                rect_f(cx + (sw - dot_w) * 0.5, dot_y, dot_w, 3.2),
                                1.6,
                                (1.0, 1.0, 1.0, dot_a),
                            );
                        }
                    }

                    self.draw_app_badge(item, geom.bitmap_rect);
                }

                let drop_w = app_visual_slot_extent(sw, icon_base);
                let drop_h = (dock_h - 6.0).max(32.0);
                let app_visual_rect = rect_f(
                    cx + (sw - drop_w) * 0.5,
                    mid_y - drop_h * 0.5,
                    drop_w,
                    drop_h,
                );
                let app_accent = self
                    .icon_accents
                    .get(&item.id)
                    .copied()
                    .unwrap_or(DEFAULT_PLATINUM_ACCENT);
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: app_visual_rect,
                    action: DockAction::ActivateApp(i),
                    accent: app_accent,
                    tooltip: Some(item.name.clone()),
                });
                cx += sw;
            }

            if budget.dividers.show_post_apps_gap {
                cx += 8.0;
            }

            // 4. Icon-only Control Center button
            if core.show_audio {
                let audio_h = util_max_h.min(34.0);
                let audio_rect = rect_f(cx - 1.0, mid_y - audio_h * 0.5, 34.0, audio_h);
                let audio_hit = rect_f(cx - 2.0, hit_y_top, 38.0, hit_y_h);
                let vol_pct = (audio.volume * 100.0).round() as i32;
                if self.is_hovered(audio_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, audio_rect, 9.0);
                    }
                    let tip = if audio.muted {
                        "Control Center · Muted".to_string()
                    } else {
                        format!("Control Center · {vol_pct}%")
                    };
                    self.hovered_tooltip = Some((tip, audio_rect.left + 17.0, mid_y, 0.0));
                }
                self.draw_control_center_glyph(
                    audio_rect.left + 17.0,
                    mid_y,
                    audio.muted,
                    is_liquid,
                );
                self.hits.push(HitZone {
                    rect: audio_hit,
                    visual_rect: audio_rect,
                    action: DockAction::ToggleAudioPopup,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("Control Center".into()),
                });
                cx += audio_w;
            }

            // 5. System Stats (CPU / RAM / GPU)
            if budget.show_stats {
                let stats_rect = rect_f(cx - 6.0, y0 + 5.0, stats_w + 1.0, dock_h - 10.0);
                let stats_hit = rect_f(cx - 6.0, hit_y_top, stats_w + 1.0, hit_y_h);
                if self.is_hovered(stats_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, stats_rect, 9.0);
                    }
                    self.hovered_tooltip = Some((
                        "System Monitor".into(),
                        (stats_rect.left + stats_rect.right) * 0.5,
                        mid_y,
                        0.0,
                    ));
                }
                let cols = [
                    ("CPU", stats.cpu_pct),
                    ("RAM", stats.ram_pct),
                    ("GPU", stats.gpu_pct),
                ];
                let lbl_col = if is_liquid {
                    tokens.text_secondary
                } else {
                    (0.65, 0.68, 0.73, 0.85)
                };
                for (lbl, pct) in cols {
                    let val_col = stat_value_color(pct, is_liquid);
                    self.surface.draw_text_themed(
                        cfg,
                        lbl,
                        &self.fmt_label,
                        rect_f(cx, y0 + 7.0, 36.0, 13.0),
                        lbl_col,
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &format!("{pct}%"),
                        &self.fmt_value,
                        rect_f(cx, y0 + 21.0, 36.0, 18.0),
                        val_col,
                    );
                    cx += 37.0;
                }
                self.hits.push(HitZone {
                    rect: stats_hit,
                    visual_rect: stats_rect,
                    action: DockAction::ToggleStatsPopup,
                    accent: (0.84, 0.90, 1.0),
                    tooltip: Some("System Monitor".into()),
                });
                cx += 2.0;
            }

            // 5a. Inline Media Widget Pill
            if budget.show_media {
                let pill_h = (dock_h - 10.0).max(30.0);
                let pill_rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_MEDIA_WIDGET_W, pill_h);
                let media_tint = if media.has_session && media.is_playing {
                    Some(media.accent_rgb)
                } else {
                    None
                };
                self.draw_inline_sub_pill_tinted(cfg, pill_rect, 10.0, media_tint, 0.12);

                let art_rect = rect_f(pill_rect.left + 6.0, mid_y - 12.0, 24.0, 24.0);
                let info_w = 117.0;
                let info_rect = rect_f(pill_rect.left, pill_rect.top, info_w, pill_h);
                let info_hit = rect_f(pill_rect.left, hit_y_top, info_w, hit_y_h);
                let title = if media.has_session && !media.title.trim().is_empty() {
                    media.title.as_str()
                } else {
                    "Not Playing"
                };
                let artist = if media.has_session && !media.artist.trim().is_empty() {
                    media.artist.as_str()
                } else {
                    "Media"
                };
                let media_tip = if media.has_session && !media.title.trim().is_empty() {
                    if media.artist.trim().is_empty() {
                        media.title.clone()
                    } else {
                        format!("{} — {}", media.title, media.artist)
                    }
                } else {
                    "Open Media".to_string()
                };
                if self.is_hovered(info_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, info_rect, 9.0);
                    }
                    self.hovered_tooltip = Some((
                        media_tip.clone(),
                        info_rect.left + info_w * 0.5,
                        mid_y,
                        0.0,
                    ));
                }

                if media.has_session {
                    if let Some(bmp) = &self.media_art_bmp {
                        self.surface.draw_bitmap_rounded(bmp, art_rect, 6.0, 1.0);
                    } else {
                        self.draw_music_note_squircle(art_rect, 6.0, is_liquid);
                    }
                } else {
                    self.draw_music_note_squircle(art_rect, 6.0, is_liquid);
                }

                let text_x = art_rect.right + 7.0;
                let text_w = 80.0;
                let title_col = if is_liquid {
                    (1.0, 1.0, 1.0, 0.98)
                } else {
                    (0.96, 0.97, 0.99, 0.98)
                };
                let artist_col = if is_liquid {
                    tokens.text_secondary
                } else {
                    (0.62, 0.64, 0.69, 0.90)
                };
                self.surface.draw_text_themed(
                    cfg,
                    title,
                    &self.fmt_media_title,
                    rect_f(text_x, pill_rect.top + 3.0, text_w, (pill_h * 0.50).max(13.0)),
                    title_col,
                );
                self.surface.draw_text_themed(
                    cfg,
                    artist,
                    &self.fmt_media_artist,
                    rect_f(
                        text_x,
                        pill_rect.top + pill_h * 0.48,
                        text_w,
                        (pill_h * 0.44).max(12.0),
                    ),
                    artist_col,
                );

                self.hits.push(HitZone {
                    rect: info_hit,
                    visual_rect: info_rect,
                    action: DockAction::OpenMediaWidget,
                    accent: if media.has_session {
                        media.accent_rgb
                    } else {
                        DEFAULT_PLATINUM_ACCENT
                    },
                    tooltip: Some(media_tip),
                });

                // 3 x 18px icon-only transport buttons
                let btn_base_x = pill_rect.left + 118.0;
                let transport = [
                    (
                        0usize,
                        MediaTransportGlyph::Previous,
                        DockAction::MediaPrevious,
                        "Previous Track",
                    ),
                    (
                        1usize,
                        MediaTransportGlyph::PlayPause,
                        DockAction::MediaTogglePlayPause,
                        if media.is_playing { "Pause" } else { "Play" },
                    ),
                    (
                        2usize,
                        MediaTransportGlyph::Next,
                        DockAction::MediaNext,
                        "Next Track",
                    ),
                ];
                let btn_col = if is_liquid {
                    (1.0, 1.0, 1.0, 0.96)
                } else {
                    (0.90, 0.91, 0.95, 0.94)
                };
                for (idx, kind, action, tip) in transport {
                    let bx = btn_base_x + idx as f32 * 18.0;
                    let brect = rect_f(bx, mid_y - 9.0, 18.0, 18.0);
                    let bhit = rect_f(bx + 0.5, hit_y_top, 17.0, hit_y_h);
                    let bcx = bx + 9.0;
                    let is_play_pause = matches!(kind, MediaTransportGlyph::PlayPause);
                    if is_play_pause && media.has_session && media.is_playing {
                        self.surface.fill_ellipse(
                            bcx,
                            mid_y,
                            8.5,
                            8.5,
                            (0.24, 0.86, 0.58, if self.is_hovered(bhit) { 0.34 } else { 0.22 }),
                        );
                    } else if self.is_hovered(bhit) {
                        self.surface.fill_ellipse(
                            bcx,
                            mid_y,
                            8.5,
                            8.5,
                            (1.0, 1.0, 1.0, if is_liquid { 0.22 } else { 0.14 }),
                        );
                    }
                    if self.is_hovered(bhit) {
                        self.hovered_tooltip = Some((tip.into(), bcx, mid_y, 0.0));
                    }
                    let glyph_col = if is_play_pause && media.has_session && media.is_playing {
                        (0.42, 0.94, 0.68, 1.0)
                    } else {
                        btn_col
                    };
                    self.draw_media_transport_glyph(bcx, mid_y, kind, media.is_playing, glyph_col);
                    self.hits.push(HitZone {
                        rect: bhit,
                        visual_rect: brect,
                        action,
                        accent: DEFAULT_PLATINUM_ACCENT,
                        tooltip: Some(tip.into()),
                    });
                }

                cx += HORIZ_MEDIA_WIDGET_SLOT;
            }

            // 5b. Inline Weather Widget Pill
            if budget.show_weather {
                let pill_h = (dock_h - 10.0).max(30.0);
                let w_rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_WEATHER_WIDGET_W, pill_h);
                let w_hit = rect_f(cx, hit_y_top, HORIZ_WEATHER_WIDGET_W, hit_y_h);
                let loaded = weather.has_data && !weather.city.trim().is_empty();
                let w_kind = if loaded {
                    weather.kind
                } else if weather.is_day {
                    WeatherKind::PartlyCloudyDay
                } else {
                    WeatherKind::PartlyCloudyNight
                };
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    w_rect,
                    10.0,
                    Some(weather_pill_tint(w_kind)),
                    0.09,
                );
                let w_tip = if loaded {
                    format_dock_weather_tooltip(weather, cfg.weather_use_fahrenheit)
                } else {
                    "Weather".to_string()
                };
                if self.is_hovered(w_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, w_rect, 10.0);
                    }
                    self.hovered_tooltip =
                        Some((w_tip.clone(), w_rect.left + HORIZ_WEATHER_WIDGET_W * 0.5, mid_y, 0.0));
                }

                if let Some(bmp) = self.weather_icons.get(&w_kind.icon_key()) {
                    self.surface
                        .draw_bitmap(bmp, rect_f(w_rect.left + 5.0, mid_y - 11.0, 22.0, 22.0), 1.0);
                } else {
                    self.draw_weather_glyph(w_rect.left + 15.0, mid_y, 0.84, w_kind, 1.0);
                }

                let temp_str = if loaded {
                    format_temp(weather.temp_c, cfg.weather_use_fahrenheit)
                } else {
                    "--°".to_string()
                };
                let hilo_str = if loaded {
                    format_dock_weather_hilo(
                        weather.high_c,
                        weather.low_c,
                        cfg.weather_use_fahrenheit,
                    )
                } else {
                    "--/--".to_string()
                };
                let text_x = w_rect.left + 30.0;
                let text_w = HORIZ_WEATHER_WIDGET_W - 33.0;
                self.surface.draw_text_themed(
                    cfg,
                    &temp_str,
                    &self.fmt_weather_temp,
                    rect_f(text_x, w_rect.top + 3.0, text_w, (pill_h * 0.50).max(14.0)),
                    if is_liquid {
                        (1.0, 1.0, 1.0, 0.98)
                    } else {
                        (0.96, 0.97, 0.99, 0.98)
                    },
                );
                self.surface.draw_text_themed(
                    cfg,
                    &hilo_str,
                    &self.fmt_weather_hilo,
                    rect_f(
                        text_x,
                        w_rect.top + pill_h * 0.48,
                        text_w,
                        (pill_h * 0.44).max(12.0),
                    ),
                    if is_liquid {
                        tokens.text_secondary
                    } else {
                        (0.62, 0.64, 0.69, 0.90)
                    },
                );
                self.hits.push(HitZone {
                    rect: w_hit,
                    visual_rect: w_rect,
                    action: DockAction::OpenWeatherWidget,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some(w_tip),
                });

                cx += HORIZ_WEATHER_WIDGET_SLOT;
            }

            // 5b2. Inline Stock Widget Pill (first watchlist stock)
            if budget.show_stock {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_STOCK_WIDGET_W, pill_h);
                let hit = rect_f(cx, hit_y_top, HORIZ_STOCK_WIDGET_W, hit_y_h);
                let pct_rgb = if widgets.stock_name.is_empty() {
                    (0.62, 0.66, 0.72)
                } else if widgets.stock_up {
                    (0.94, 0.32, 0.30)
                } else {
                    (0.20, 0.78, 0.42)
                };
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    10.0,
                    Some(pct_rgb),
                    if widgets.stock_name.is_empty() { 0.02 } else { 0.08 },
                );
                let tip = if widgets.stock_tooltip.trim().is_empty() {
                    "Stocks · Empty".to_string()
                } else {
                    "Stocks · Click to open watchlist".to_string()
                        + " · "
                        + widgets.stock_tooltip
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 10.0);
                    }
                    self.hovered_tooltip =
                        Some((tip.clone(), rect.left + HORIZ_STOCK_WIDGET_W * 0.5, mid_y, 0.0));
                }
                self.surface.draw_text_themed(
                    cfg,
                    widgets.stock_name,
                    &self.fmt_stock_name,
                    rect_f(rect.left + 8.0, rect.top + 2.0, HORIZ_STOCK_WIDGET_W - 16.0, 12.0),
                    (0.86, 0.90, 0.96, 0.92),
                );
                self.surface.draw_text_themed(
                    cfg,
                    widgets.stock_price,
                    &self.fmt_widget_val,
                    rect_f(rect.left + 8.0, rect.top + 14.0, 44.0, 14.0),
                    (0.98, 0.99, 1.0, 0.98),
                );
                self.surface.draw_text_themed(
                    cfg,
                    widgets.stock_pct,
                    &self.fmt_stock_pct,
                    rect_f(rect.left + 52.0, rect.top + 14.0, HORIZ_STOCK_WIDGET_W - 60.0, 14.0),
                    (pct_rgb.0, pct_rgb.1, pct_rgb.2, 0.98),
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::OpenStockWidget,
                    accent: pct_rgb,
                    tooltip: Some(tip),
                });
                cx += HORIZ_STOCK_WIDGET_SLOT;
            }

            // 5c. Inline AI Subs / Quota Widget Pill
            if budget.show_ai {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_AI_WIDGET_W, pill_h);
                let hit = rect_f(cx, hit_y_top, HORIZ_AI_WIDGET_W, hit_y_h);
                let pct_opt = widgets.ai_pct.map(|p| p.min(100));
                let ring_col = ai_quota_ring_color(pct_opt);
                let ai_tint = pct_opt.map(|_| (ring_col.0, ring_col.1, ring_col.2));
                self.draw_inline_sub_pill_tinted(cfg, rect, 10.0, ai_tint, 0.08);
                let tip = if widgets.ai_tooltip.trim().is_empty() {
                    "AI Quota".to_string()
                } else {
                    widgets.ai_tooltip.to_string()
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 10.0);
                    }
                    self.hovered_tooltip =
                        Some((tip.clone(), rect.left + HORIZ_AI_WIDGET_W * 0.5, mid_y, 0.0));
                }

                let ring_cx = rect.left + 17.0;
                self.surface
                    .stroke_ellipse(ring_cx, mid_y, 11.5, 11.5, 2.2, (1.0, 1.0, 1.0, 0.14));
                let fill_ratio = pct_opt.unwrap_or(0) as f32 / 100.0;
                if fill_ratio > 0.0 {
                    self.surface.draw_arc(
                        ring_cx,
                        mid_y,
                        11.5,
                        -90.0,
                        360.0 * fill_ratio,
                        2.2,
                        ring_col,
                    );
                }
                if let Some(bmp) = widgets.ai_provider.and_then(|p| self.ai_logos.get(&p)) {
                    self.surface
                        .draw_bitmap(bmp, rect_f(ring_cx - 7.5, mid_y - 7.5, 15.0, 15.0), 1.0);
                } else {
                    self.draw_sparkle_glyph(ring_cx, mid_y, 5.2, ring_col);
                }

                let pct_str = match pct_opt {
                    Some(p) => format!("{p}%"),
                    None => "--%".to_string(),
                };
                let prov_name = ai_provider_short_label(widgets.ai_provider, widgets.ai_label);
                let text_x = rect.left + 33.0;
                let text_w = HORIZ_AI_WIDGET_W - 36.0;
                let pct_col = if pct_opt.is_some() {
                    (1.0, 1.0, 1.0, 0.98)
                } else {
                    (0.84, 0.87, 0.94, 0.86)
                };
                self.surface.draw_text_themed(
                    cfg,
                    &pct_str,
                    &self.fmt_widget_val,
                    rect_f(text_x, rect.top + 3.0, text_w, (pill_h * 0.50).max(14.0)),
                    pct_col,
                );
                self.surface.draw_text_themed(
                    cfg,
                    prov_name,
                    &self.fmt_weather_hilo,
                    rect_f(
                        text_x,
                        rect.top + pill_h * 0.48,
                        text_w,
                        (pill_h * 0.44).max(12.0),
                    ),
                    if is_liquid {
                        tokens.text_secondary
                    } else {
                        (0.68, 0.71, 0.78, 0.92)
                    },
                );

                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::OpenAiWidget,
                    accent: (ring_col.0, ring_col.1, ring_col.2),
                    tooltip: Some(tip),
                });
                cx += HORIZ_AI_WIDGET_SLOT;
            }

            // 5d. Inline Focus Timer Widget Pill
            if budget.show_timer {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_TIMER_WIDGET_W, pill_h);
                let amber_rgb = (0.98, 0.72, 0.24);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    10.0,
                    if widgets.timer_running {
                        Some(amber_rgb)
                    } else {
                        None
                    },
                    if widgets.timer_running { 0.10 } else { 0.0 },
                );
                if widgets.timer_running {
                    self.surface.stroke_rounded_rect(
                        rect,
                        10.0,
                        1.0,
                        (0.98, 0.72, 0.24, if is_liquid { 0.44 } else { 0.32 }),
                    );
                }

                let info_w = HORIZ_TIMER_WIDGET_W - 22.0;
                let info_rect = rect_f(rect.left, rect.top, info_w, pill_h);
                let info_hit = rect_f(rect.left, hit_y_top, info_w, hit_y_h);
                let timer_tip = if widgets.timer_running {
                    format!("Focus Timer · {} (Running)", widgets.timer_text)
                } else {
                    format!("Focus Timer · {}", widgets.timer_text)
                };
                if self.is_hovered(info_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, info_rect, 9.0);
                    }
                    self.hovered_tooltip = Some((
                        timer_tip.clone(),
                        info_rect.left + info_w * 0.5,
                        mid_y,
                        0.0,
                    ));
                }

                let ring_cx = rect.left + 14.0;
                let amber = (0.98, 0.72, 0.24, 0.98);
                let prog = widgets.timer_progress.clamp(0.0, 1.0);
                self.surface
                    .stroke_ellipse(ring_cx, mid_y, 7.5, 7.5, 2.0, (1.0, 1.0, 1.0, 0.14));
                if prog > 0.005 {
                    self.surface
                        .draw_arc(ring_cx, mid_y, 7.5, -90.0, 360.0 * prog, 2.0, amber);
                }
                self.surface.fill_ellipse(ring_cx, mid_y, 1.4, 1.4, amber);
                self.surface
                    .draw_line(ring_cx, mid_y, ring_cx, mid_y - 3.6, 1.2, amber);

                let txt_col = if widgets.timer_running {
                    (1.0, 0.94, 0.82, 1.0)
                } else {
                    (0.96, 0.97, 1.0, 0.94)
                };
                self.surface.draw_text_themed(
                    cfg,
                    widgets.timer_text,
                    &self.fmt_widget_val,
                    rect_f(rect.left + 25.0, rect.top, info_w - 25.0, pill_h),
                    txt_col,
                );
                self.hits.push(HitZone {
                    rect: info_hit,
                    visual_rect: info_rect,
                    action: DockAction::OpenTimerWidget,
                    accent: amber_rgb,
                    tooltip: Some(timer_tip),
                });

                // Right 18x18 play/pause micro-button
                let bx = rect.right - 21.0;
                let brect = rect_f(bx, mid_y - 9.0, 18.0, 18.0);
                let bhit = rect_f(bx, hit_y_top, 20.0, hit_y_h);
                let bcx = bx + 9.0;
                let toggle_tip = if widgets.timer_running {
                    "Pause Timer"
                } else {
                    "Start Timer"
                };
                let btn_hovered = self.is_hovered(bhit);
                self.surface.fill_ellipse(
                    bcx,
                    mid_y,
                    8.5,
                    8.5,
                    (0.98, 0.72, 0.24, if btn_hovered { 0.36 } else { 0.24 }),
                );
                if btn_hovered {
                    self.hovered_tooltip = Some((toggle_tip.into(), bcx, mid_y, 0.0));
                }
                self.draw_media_transport_glyph(
                    bcx,
                    mid_y,
                    MediaTransportGlyph::PlayPause,
                    widgets.timer_running,
                    (1.0, 0.78, 0.32, 0.98),
                );
                self.hits.push(HitZone {
                    rect: bhit,
                    visual_rect: brect,
                    action: DockAction::ToggleTimerWidget,
                    accent: amber_rgb,
                    tooltip: Some(toggle_tip.into()),
                });

                cx += HORIZ_TIMER_WIDGET_SLOT;
            }

            // 5e. Inline Quick Shelf Widget Pill
            if budget.show_shelf {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_SHELF_WIDGET_W, pill_h);
                let hit = rect_f(cx, hit_y_top, HORIZ_SHELF_WIDGET_W, hit_y_h);
                let sky_rgb = (0.38, 0.68, 1.0);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    10.0,
                    if widgets.shelf_count > 0 {
                        Some(sky_rgb)
                    } else {
                        None
                    },
                    if widgets.shelf_count > 0 { 0.08 } else { 0.0 },
                );
                let tip = if widgets.shelf_preview.trim().is_empty() {
                    format!("Quick Shelf ({} items)", widgets.shelf_count)
                } else {
                    format!("Shelf ({}) · {}", widgets.shelf_count, widgets.shelf_preview)
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 10.0);
                    }
                    self.hovered_tooltip =
                        Some((tip.clone(), rect.left + HORIZ_SHELF_WIDGET_W * 0.5, mid_y, 0.0));
                }

                let shelf_icon_col = (0.38, 0.68, 1.0, 0.98);
                self.draw_shelf_glyph(rect.left + 13.5, mid_y, shelf_icon_col);
                if widgets.shelf_count > 0 {
                    let badge_r = rect_f(
                        rect.left + 25.0,
                        mid_y - 8.5,
                        HORIZ_SHELF_WIDGET_W - 31.0,
                        17.0,
                    );
                    self.surface
                        .fill_rounded_rect(badge_r, 6.0, (0.30, 0.60, 0.98, 0.26));
                    let count_label = widgets.shelf_count.to_string();
                    self.surface.draw_text_themed(
                        cfg,
                        &count_label,
                        &self.fmt_side_widget,
                        badge_r,
                        (0.92, 0.97, 1.0, 0.98),
                    );
                } else {
                    self.surface.draw_text_themed(
                        cfg,
                        "Shelf",
                        &self.fmt_widget_val,
                        rect_f(rect.left + 25.0, rect.top, HORIZ_SHELF_WIDGET_W - 29.0, pill_h),
                        (0.88, 0.93, 1.0, 0.90),
                    );
                }
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::OpenShelfWidget,
                    accent: sky_rgb,
                    tooltip: Some(tip),
                });
                cx += HORIZ_SHELF_WIDGET_SLOT;
            }

            // 5f. Inline Keep Awake Widget Pill
            if budget.show_awake {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_AWAKE_WIDGET_W, pill_h);
                let hit = rect_f(cx, hit_y_top, HORIZ_AWAKE_WIDGET_W, hit_y_h);
                let active = widgets.awake_badge.is_some();
                let awake_rgb = (0.98, 0.68, 0.20);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    10.0,
                    Some(awake_rgb),
                    if active { 0.15 } else { 0.05 },
                );
                if active {
                    self.surface
                        .stroke_rounded_rect(rect, 10.0, 1.0, (0.98, 0.74, 0.30, 0.44));
                }
                let label = widgets.awake_badge.unwrap_or("Off");
                let tip = if let Some(b) = widgets.awake_badge {
                    format!("Keep Awake · {b} (Click to cycle)")
                } else {
                    "Keep Awake · Off (Click to enable)".to_string()
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 10.0);
                    }
                    self.hovered_tooltip =
                        Some((tip.clone(), rect.left + HORIZ_AWAKE_WIDGET_W * 0.5, mid_y, 0.0));
                }

                let cup_col = if active {
                    (0.98, 0.68, 0.20, 1.0)
                } else {
                    (0.86, 0.58, 0.32, 0.92)
                };
                let txt_col = if active {
                    (1.0, 0.93, 0.76, 1.0)
                } else {
                    (0.94, 0.86, 0.78, 0.88)
                };
                if active {
                    self.surface.fill_ellipse(
                        rect.left + 13.0,
                        mid_y + 0.5,
                        8.5,
                        8.5,
                        (0.98, 0.68, 0.20, 0.22),
                    );
                }
                self.draw_coffee_glyph(rect.left + 13.0, mid_y + 0.5, cup_col);
                self.surface.draw_text_themed(
                    cfg,
                    label,
                    &self.fmt_widget_val,
                    rect_f(rect.left + 23.0, rect.top, HORIZ_AWAKE_WIDGET_W - 26.0, pill_h),
                    txt_col,
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::CycleAwakeWidget,
                    accent: awake_rgb,
                    tooltip: Some(tip),
                });
                cx += HORIZ_AWAKE_WIDGET_SLOT;
            }

            // 5g. Inline Battery / Power Widget Pill
            if budget.show_battery {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_BATTERY_WIDGET_W, pill_h);
                let hit = rect_f(cx, hit_y_top, HORIZ_BATTERY_WIDGET_W, hit_y_h);
                let bat_col = battery_status_color(widgets.battery_has_battery, widgets.battery_pct);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    10.0,
                    Some((bat_col.0, bat_col.1, bat_col.2)),
                    0.07,
                );
                let tip = if !widgets.battery_has_battery {
                    "AC Power".to_string()
                } else if widgets.battery_charging {
                    format!("Battery {}% (Charging)", widgets.battery_pct)
                } else if widgets.battery_ac_online {
                    format!("Battery {}% (Plugged in)", widgets.battery_pct)
                } else {
                    format!("Battery {}%", widgets.battery_pct)
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 10.0);
                    }
                    self.hovered_tooltip = Some((
                        tip.clone(),
                        rect.left + HORIZ_BATTERY_WIDGET_W * 0.5,
                        mid_y,
                        0.0,
                    ));
                }

                let shell_col = if widgets.battery_has_battery {
                    (0.94, 0.97, 1.0, 0.94)
                } else {
                    bat_col
                };
                self.draw_battery_glyph(
                    rect.left + 15.0,
                    mid_y,
                    widgets.battery_pct,
                    widgets.battery_charging,
                    widgets.battery_has_battery,
                    shell_col,
                );
                let bat_txt = if widgets.battery_has_battery {
                    format!("{}%", widgets.battery_pct)
                } else {
                    "AC".to_string()
                };
                self.surface.draw_text_themed(
                    cfg,
                    &bat_txt,
                    &self.fmt_widget_val,
                    rect_f(rect.left + 28.0, rect.top, HORIZ_BATTERY_WIDGET_W - 31.0, pill_h),
                    bat_col,
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::ToggleStatsPopup,
                    accent: (bat_col.0, bat_col.1, bat_col.2),
                    tooltip: Some(tip),
                });
                cx += HORIZ_BATTERY_WIDGET_SLOT;
            }

            // 5h. Inline Quick Tools Strip (3 x 20x20 icon-only micro-buttons)
            if budget.show_tools {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_TOOLS_WIDGET_W, pill_h);
                self.draw_inline_sub_pill(cfg, rect, 10.0);

                let tools = [
                    (
                        0usize,
                        QuickToolGlyph::ColorPicker,
                        DockAction::StartColorPicker,
                        "Color Picker (Ctrl+Alt+P)",
                    ),
                    (
                        1usize,
                        QuickToolGlyph::RegionSnip,
                        DockAction::StartRegionSnip,
                        "Screen Snip (Ctrl+Alt+S)",
                    ),
                    (
                        2usize,
                        QuickToolGlyph::TextExtract,
                        DockAction::StartTextExtract,
                        "Text OCR (Ctrl+Alt+O)",
                    ),
                ];
                let start_bx = rect.left + 5.0;
                for (idx, kind, action, tip) in tools {
                    let bx = start_bx + idx as f32 * 20.0;
                    let brect = rect_f(bx, mid_y - 10.0, 20.0, 20.0);
                    let bhit = rect_f(bx, hit_y_top, 20.0, hit_y_h);
                    let bcx = bx + 10.0;
                    let tool_col = quick_tool_color(kind);
                    let hovered = self.is_hovered(bhit);
                    self.surface.fill_ellipse(
                        bcx,
                        mid_y,
                        8.5,
                        8.5,
                        (tool_col.0, tool_col.1, tool_col.2, if hovered { 0.28 } else { 0.16 }),
                    );
                    if hovered {
                        self.hovered_tooltip = Some((tip.into(), bcx, mid_y, 0.0));
                    }
                    self.draw_quick_tool_glyph(bcx, mid_y, kind, tool_col);
                    self.hits.push(HitZone {
                        rect: bhit,
                        visual_rect: brect,
                        action,
                        accent: (tool_col.0, tool_col.1, tool_col.2),
                        tooltip: Some(tip.into()),
                    });
                }
                cx += HORIZ_TOOLS_WIDGET_SLOT;
            }

            // 5i. Inline Focus / DND Squircle Pill
            if budget.show_dnd {
                let pill_h = (dock_h - 10.0).max(30.0);
                let rect = rect_f(cx, mid_y - pill_h * 0.5, HORIZ_DND_WIDGET_W, pill_h);
                let hit = rect_f(cx, hit_y_top, HORIZ_DND_WIDGET_W, hit_y_h);
                let dnd_rgb = (0.58, 0.56, 1.0);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    10.0,
                    Some(dnd_rgb),
                    if widgets.dnd_enabled { 0.20 } else { 0.05 },
                );
                if widgets.dnd_enabled {
                    self.surface
                        .stroke_rounded_rect(rect, 10.0, 1.0, (0.68, 0.66, 1.0, 0.48));
                }
                let tip = if widgets.dnd_enabled {
                    "Focus / Do Not Disturb (On)"
                } else {
                    "Focus / Do Not Disturb (Off)"
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 10.0);
                    }
                    self.hovered_tooltip =
                        Some((tip.into(), rect.left + HORIZ_DND_WIDGET_W * 0.5, mid_y, 0.0));
                }
                let moon_col = if widgets.dnd_enabled {
                    (0.68, 0.66, 1.0, 1.0)
                } else {
                    (0.62, 0.66, 0.94, 0.92)
                };
                self.draw_moon_glyph(rect.left + HORIZ_DND_WIDGET_W * 0.5, mid_y, moon_col);
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::ToggleDndWidget,
                    accent: dnd_rgb,
                    tooltip: Some(tip.into()),
                });
                cx += HORIZ_DND_WIDGET_SLOT;
            }

            // 6. Compact Clock
            if core.show_clock {
                let clock_rect = rect_f(cx, y0 + 5.0, clock_w - 4.0, dock_h - 10.0);
                let clock_hit = rect_f(cx, hit_y_top, clock_w - 4.0, hit_y_h);
                if self.is_hovered(clock_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, clock_rect, 9.0);
                    }
                    self.hovered_tooltip = Some((
                        "Clock & Calendar".into(),
                        clock_rect.left + (clock_w - 4.0) * 0.5,
                        mid_y,
                        0.0,
                    ));
                }
                let cl_cx = cx + 12.0;
                let cl_col = if is_liquid {
                    (1.0, 1.0, 1.0, 0.96)
                } else {
                    (0.88, 0.91, 0.96, 0.90)
                };
                self.surface
                    .stroke_ellipse(cl_cx, mid_y, 5.8, 5.8, 1.35, cl_col);
                self.surface
                    .draw_line(cl_cx, mid_y, cl_cx, mid_y - 3.3, 1.3, cl_col);
                self.surface
                    .draw_line(cl_cx, mid_y, cl_cx + 2.6, mid_y + 1.4, 1.3, cl_col);
                self.surface.draw_text_themed(
                    cfg,
                    &stats.clock_text,
                    &self.fmt_clock,
                    rect_f(cx + 21.0, y0, clock_w - 25.0, dock_h),
                    if is_liquid {
                        (1.0, 1.0, 1.0, 1.0)
                    } else {
                        (0.97, 0.97, 0.99, 0.98)
                    },
                );
                self.hits.push(HitZone {
                    rect: clock_hit,
                    visual_rect: clock_rect,
                    action: DockAction::ToggleClockPopup,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("Clock & Calendar".into()),
                });
                cx += clock_w;
            }

            // Divider
            if budget.dividers.show_right_divider {
                self.surface
                    .draw_line(cx + 2.0, y0 + 13.0, cx + 2.0, y0 + dock_h - 13.0, 1.0, div_col);
                cx += 10.0;
            }

            // 7. System Tray chevron (^ on Bottom, v on Top)
            if core.show_tray {
                let tray_h = util_max_h.min(30.0);
                let tray_rect = rect_f(cx, mid_y - tray_h * 0.5, 30.0, tray_h);
                let tray_hit = rect_f(cx, hit_y_top, 31.0, hit_y_h);
                if self.is_hovered(tray_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, tray_rect, 8.0);
                    }
                    self.hovered_tooltip =
                        Some(("System Tray".into(), tray_rect.left + 15.0, mid_y, 0.0));
                }
                self.draw_tray_chevron(tray_rect.left + 15.0, mid_y, pos, glyph_col);
                self.hits.push(HitZone {
                    rect: tray_hit,
                    visual_rect: tray_rect,
                    action: DockAction::ToggleTrayPopup,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("System Tray".into()),
                });
                cx += 32.0;
            }

            // 7a. 1-click App Update button (visible only when an update is available and fits)
            if show_update_btn {
                if let Some(tag) = self.update_tag.clone() {
                    let upd_rect = rect_f(cx + 2.0, mid_y - 13.0, 26.0, 26.0);
                    let upd_hit = rect_f(cx, hit_y_top, 31.0, hit_y_h);
                    let hovered = self.is_hovered(upd_hit);
                    let tip = format!("Update {tag} ready");
                    if hovered {
                        self.hovered_tooltip = Some((tip.clone(), cx + 15.0, mid_y, 0.0));
                    }
                    self.draw_update_button(upd_rect, hovered);
                    self.hits.push(HitZone {
                        rect: upd_hit,
                        visual_rect: upd_rect,
                        action: DockAction::TriggerAppUpdate,
                        accent: DEFAULT_PLATINUM_ACCENT,
                        tooltip: Some(tip),
                    });
                    cx += HORIZ_UPDATE_SLOT;
                }
            }

            // 7b. Pinned Folder Stacks (stationary utility icons right before Recycle Bin)
            if !cfg.dock_stacks.is_empty() {
                cx += budget.stack_gap;
                let stack_zones = build_stack_hit_zones(
                    &cfg.dock_stacks,
                    false,
                    cx,
                    mid_y,
                    util_max_h,
                    hit_y_top,
                    hit_y_h,
                    budget.stack_slot,
                );
                let stack_sz = budget.stack_icon_base;
                for (stack_idx, zone) in stack_zones.into_iter().enumerate() {
                    let hovered = self.is_hovered(zone.rect);
                    let scx = (zone.visual_rect.left + zone.visual_rect.right) * 0.5;
                    let scy = (zone.visual_rect.top + zone.visual_rect.bottom) * 0.5;
                    if hovered {
                        if !cfg.liquid_lens_enabled {
                            self.draw_hover_pill(cfg, zone.visual_rect, 8.5);
                        }
                        if let Some(ref tip) = zone.tooltip {
                            self.hovered_tooltip = Some((tip.clone(), scx, mid_y, 0.0));
                        }
                    }
                    if let Some(stack) = cfg.dock_stacks.get(stack_idx) {
                        let custom_bmp = stack
                            .custom_icon_path
                            .as_deref()
                            .map(str::trim)
                            .filter(|p| !p.is_empty())
                            .and_then(|p| self.stack_custom_icons.get(p));
                        self.draw_stack_folder_icon(
                            scx, scy, stack_sz, is_liquid, hovered, stack, custom_bmp,
                        );
                    }
                    self.hits.push(zone);
                    cx += budget.stack_slot;
                }
            }

            // 8. Recycle Bin (stationary utility icon)
            if core.show_recycle_bin {
                let bin_h = util_max_h.min(34.0);
                let bin_rect = rect_f(cx, mid_y - bin_h * 0.5, 34.0, bin_h);
                let bin_hit = rect_f(cx, hit_y_top, 38.0, hit_y_h);
                let bin_cx = bin_rect.left + 17.0;
                if self.is_hovered(bin_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, bin_rect, 8.0);
                    }
                    self.hovered_tooltip = Some(("Recycle Bin".into(), bin_cx, mid_y, 0.0));
                }
                if let Some(bmp) = &self.recycle_bmp {
                    self.surface.draw_bitmap(
                        bmp,
                        rect_f(bin_cx - 14.0, mid_y - 14.0, 28.0, 28.0),
                        1.0,
                    );
                }
                self.hits.push(HitZone {
                    rect: bin_hit,
                    visual_rect: bin_rect,
                    action: DockAction::OpenRecycleBin,
                    accent: self.recycle_accent,
                    tooltip: Some("Recycle Bin".into()),
                });
            }

            // Dragged pinned icon rendered on top (lifted inward at 1.16x)
            if let Some((ref drag_id, drag_x)) = active_drag {
                let draw_size = icon_base * 1.16;
                let (lift_dx, lift_dy) = inward_lift_offset(pos, 6.0);
                let ix = drag_x - draw_size * 0.5 + lift_dx;
                let iy = mid_y - draw_size * 0.5 + lift_dy;
                self.draw_dragged_icon(drag_id, ix, iy, draw_size);
            }

            if !popup_open && active_drag.is_none() {
                self.draw_hover_tooltip(cfg);
            }
        }

        self.surface.end_draw();
    }

    #[allow(clippy::too_many_arguments)]
    fn render_vertical(
        &mut self,
        cfg: &AppConfig,
        items: &[DockAppItem],
        audio: AudioState,
        stats: &SystemSnapshot,
        widgets: &DockWidgetsData<'_>,
        popup_open: bool,
    ) {
        let media = widgets.media;
        let weather = widgets.weather;
        let pos = cfg.dock_position;
        let dock_w = cfg.dock_height;
        let pad_y = 10.0f32;
        let audio_h = 36.0f32;
        let stats_h = VERT_STATS_H; // compact stacked CPU / RAM / GPU
        let clock_h = 36.0f32; // compact 2-line Clock
        let core = DockCoreElements::from_cfg(cfg);
        let max_dock_h = (self.host_height - 16.0).max(0.0);
        let budget = compute_vertical_dock_budget_with_core(
            items.len(),
            cfg.dock_stacks.len(),
            max_dock_h,
            dock_w,
            cfg.dock_stats_enabled,
            DockWidgetFlags::from_cfg(cfg, self.update_tag.is_some()),
            core,
        );
        let fixed_non_item_h = budget.fixed_non_item_h;
        let base_slot = budget.app_slot;
        let icon_base = budget.app_icon_base;
        let mag_gain = budget.mag_gain;
        let avail_apps_h = budget.avail_apps_h;
        let fixed_h = fixed_non_item_h + budget.stacks_total_h;
        self.current_base_slot = base_slot;
        self.last_vertical = true;

        // Calculate live slot heights with auto-clamped magnification so nothing clips top/bottom
        let (slot_heights, apps_total_h) = compute_active_app_slots(
            items.len(),
            base_slot,
            mag_gain,
            avail_apps_h,
            &self.icon_springs,
        );

        let total_h = fixed_h + apps_total_h;
        self.dock_rect = compute_dock_capsule_rect(
            pos,
            self.host_width,
            self.host_height,
            total_h,
            dock_w,
            cfg.dock_bottom_gap,
            self.hide_spring.value,
        );
        let rest_dock_rect = compute_dock_capsule_rect(
            pos,
            self.host_width,
            self.host_height,
            fixed_h + items.len() as f32 * base_slot,
            dock_w,
            cfg.dock_bottom_gap,
            self.hide_spring.value,
        );
        let leading_offset = compute_app_strip_leading_offset(true, core, budget.dividers);
        self.apps_start_axis = Some(self.dock_rect.top + leading_offset);
        self.rest_apps_start_axis = Some(rest_dock_rect.top + leading_offset);
        self.apps_end_axis = Some(self.dock_rect.top + leading_offset + apps_total_h);
        let x0 = self.dock_rect.left;
        let y0 = self.dock_rect.top;

        self.hits.clear();
        self.hovered_tooltip = None;
        self.tooltip_rect = None;

        self.surface.begin_draw();

        if self.hide_spring.value < 0.99 {
            let is_liquid = cfg.is_liquid_glass();
            self.draw_capsule_and_droplet(cfg, true);

            let mut cy = y0 + pad_y;
            let mid_x = x0 + dock_w * 0.5;
            let util_max_w = (dock_w - 8.0).clamp(28.0, 36.0);
            let is_left = matches!(pos, DockPosition::Left);
            let hit_x_left = if is_left { 0.0 } else { x0 };
            let hit_x_w = if is_left {
                x0 + dock_w
            } else {
                self.host_width - x0
            };

            let glyph_col = if is_liquid {
                (1.0, 1.0, 1.0, 0.96)
            } else {
                (0.94, 0.95, 0.97, 0.92)
            };
            let div_col = if is_liquid {
                (1.0, 1.0, 1.0, 0.28)
            } else {
                (1.0, 1.0, 1.0, 0.18)
            };

            // 1. Windows Start button
            if core.show_start {
                let start_w = util_max_w.min(34.0);
                let start_rect = rect_f(mid_x - start_w * 0.5, cy, start_w, 32.0);
                let start_hit = rect_f(hit_x_left, cy - 2.0, hit_x_w, 34.0);
                if self.is_hovered(start_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, start_rect, 9.0);
                    }
                    self.hovered_tooltip =
                        Some(("Start".into(), mid_x, start_rect.top + 16.0, 0.0));
                }
                self.draw_start_glyph(mid_x, start_rect.top + 16.0);
                self.hits.push(HitZone {
                    rect: start_hit,
                    visual_rect: start_rect,
                    action: DockAction::ToggleStartMenu,
                    accent: (0.18, 0.62, 1.0),
                    tooltip: Some("Start".into()),
                });
                cy += 34.0;
            }

            // 2. Search button
            if core.show_search {
                let search_w = util_max_w.min(34.0);
                let search_rect = rect_f(mid_x - search_w * 0.5, cy, search_w, 32.0);
                let search_hit = rect_f(hit_x_left, cy, hit_x_w, 34.0);
                if self.is_hovered(search_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, search_rect, 9.0);
                    }
                    self.hovered_tooltip = Some((
                        "Search (Alt+Space)".into(),
                        mid_x,
                        search_rect.top + 16.0,
                        0.0,
                    ));
                }
                self.draw_search_glyph(mid_x, search_rect.top + 16.0, glyph_col);
                self.hits.push(HitZone {
                    rect: search_hit,
                    visual_rect: search_rect,
                    action: DockAction::ToggleSpotlight,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("Search".into()),
                });
                cy += 34.0;
            }

            // Horizontal hairline divider
            if budget.dividers.show_left_divider {
                self.surface
                    .draw_line(x0 + 11.0, cy + 4.0, x0 + dock_w - 11.0, cy + 4.0, 1.0, div_col);
                cy += 10.0;
            }

            self.apps_start_axis = Some(cy);
            self.pinned_slot_centers.clear();
            let active_drag: Option<(String, f32)> = self
                .pointer
                .drag
                .as_ref()
                .filter(|d| d.active && d.vertical)
                .map(|d| (d.id.clone(), d.drag_pos));

            // 3. Pinned + Running Apps stacked vertically with smooth Y-fisheye & inward X-lift
            for (i, item) in items.iter().enumerate() {
                let sh = slot_heights[i];
                if item.is_pinned {
                    self.pinned_slot_centers.push((item.id.clone(), cy + sh * 0.5));
                }
                let sc = self.icon_springs.get(i).map(|s| s.value).unwrap_or(1.0);
                let launch = self.launch_anims.get(&item.id);
                let launch_scale = launch.map(|a| a.scale_factor()).unwrap_or(1.0);
                let launch_lift = launch.map(|a| a.lift.value).unwrap_or(0.0);
                let geom = compute_app_icon_geometry(
                    pos,
                    self.dock_rect,
                    cy,
                    sh,
                    mid_x,
                    icon_base,
                    sc,
                    launch_scale,
                    launch_lift,
                );
                let base_bias_x = if is_left { 1.0 } else { -1.0 };

                let hit = if is_left {
                    rect_f(0.0, cy, x0 + dock_w + 14.0, sh)
                } else {
                    rect_f(x0 - 14.0, cy, self.host_width - (x0 - 14.0), sh)
                };
                let is_dragged_slot = active_drag
                    .as_ref()
                    .map(|(did, _)| did == &item.id)
                    .unwrap_or(false);

                if is_dragged_slot {
                    let slot_r = rect_f(
                        mid_x - icon_base * 0.5 + base_bias_x,
                        cy + (sh - icon_base) * 0.5,
                        icon_base,
                        icon_base,
                    );
                    self.surface
                        .fill_rounded_rect(slot_r, 9.0, (1.0, 1.0, 1.0, 0.06));
                    self.surface
                        .stroke_rounded_rect(slot_r, 9.0, 1.0, (1.0, 1.0, 1.0, 0.18));
                } else {
                    if self.is_hovered(hit) {
                        self.hovered_tooltip =
                            Some((item.name.clone(), mid_x, cy + sh * 0.5, geom.tooltip_protrusion));
                    }

                    if let Some(anim) = launch {
                        self.draw_launch_fx(
                            geom.slot_cx,
                            geom.slot_cy,
                            pos,
                            icon_base,
                            anim,
                            is_liquid,
                        );
                    }

                    if let Some(bmp) = self.gpu_icons.get(&item.id) {
                        self.surface.draw_bitmap(bmp, geom.bitmap_rect, 1.0);
                    } else {
                        let fb = geom.fallback_rect.right - geom.fallback_rect.left;
                        self.surface.fill_rounded_rect(
                            geom.fallback_rect,
                            8.0f32.min(fb * 0.5),
                            (0.24, 0.26, 0.30, 0.9),
                        );
                    }

                    // Edge-side vertical running indicator pill(s)
                    if item.is_running {
                        let dot_a = if is_liquid {
                            if item.is_active { 1.0 } else { 0.72 }
                        } else if item.is_active {
                            0.96
                        } else {
                            0.54
                        };
                        let dot_x = if is_left {
                            x0 + 2.3
                        } else {
                            x0 + dock_w - 5.5
                        };
                        let max_dot_span = (sh - 2.0).max(2.0);
                        if item.hwnds.len() > 1 {
                            let gap = 2.6f32.min(max_dot_span * 0.25);
                            let ph = (if item.is_active { 6.5_f32 } else { 4.2_f32 })
                                .min(((max_dot_span - gap) * 0.5).max(1.5));
                            let total = ph * 2.0 + gap;
                            let sy = cy + (sh - total) * 0.5;
                            self.surface.fill_rounded_rect(
                                rect_f(dot_x, sy, 3.2, ph),
                                1.6,
                                (1.0, 1.0, 1.0, dot_a),
                            );
                            self.surface.fill_rounded_rect(
                                rect_f(dot_x, sy + ph + gap, 3.2, ph),
                                1.6,
                                (1.0, 1.0, 1.0, dot_a * 0.82),
                            );
                        } else {
                            let dot_h = (if item.is_active { 10.0_f32 } else { 4.5_f32 })
                                .min(max_dot_span);
                            self.surface.fill_rounded_rect(
                                rect_f(dot_x, cy + (sh - dot_h) * 0.5, 3.2, dot_h),
                                1.6,
                                (1.0, 1.0, 1.0, dot_a),
                            );
                        }
                    }

                    self.draw_app_badge(item, geom.bitmap_rect);
                }

                let drop_w = (dock_w - 6.0).max(30.0);
                let drop_h = app_visual_slot_extent(sh, icon_base);
                let app_visual_rect = rect_f(
                    mid_x - drop_w * 0.5,
                    cy + (sh - drop_h) * 0.5,
                    drop_w,
                    drop_h,
                );
                let app_accent = self
                    .icon_accents
                    .get(&item.id)
                    .copied()
                    .unwrap_or(DEFAULT_PLATINUM_ACCENT);
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: app_visual_rect,
                    action: DockAction::ActivateApp(i),
                    accent: app_accent,
                    tooltip: Some(item.name.clone()),
                });
                cy += sh;
            }

            if budget.dividers.show_post_apps_gap {
                cy += 6.0;
            }

            // 4. Control Center button
            if core.show_audio {
                let audio_w = util_max_w.min(34.0);
                let audio_rect = rect_f(mid_x - audio_w * 0.5, cy + 1.0, audio_w, 34.0);
                let audio_hit = rect_f(hit_x_left, cy, hit_x_w, audio_h);
                let vol_pct = (audio.volume * 100.0).round() as i32;
                if self.is_hovered(audio_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, audio_rect, 9.0);
                    }
                    let tip = if audio.muted {
                        "Control Center · Muted".to_string()
                    } else {
                        format!("Control Center · {vol_pct}%")
                    };
                    self.hovered_tooltip = Some((tip, mid_x, audio_rect.top + 17.0, 0.0));
                }
                self.draw_control_center_glyph(
                    mid_x,
                    audio_rect.top + 17.0,
                    audio.muted,
                    is_liquid,
                );
                self.hits.push(HitZone {
                    rect: audio_hit,
                    visual_rect: audio_rect,
                    action: DockAction::ToggleAudioPopup,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("Control Center".into()),
                });
                cy += audio_h;
            }

            // 5. Compact stacked System Stats (C / R / G %)
            if budget.show_stats {
                let stats_rect = rect_f(x0 + 4.0, cy + 1.0, dock_w - 8.0, stats_h - 2.0);
                let stats_hit = rect_f(hit_x_left, cy, hit_x_w, stats_h);
                if self.is_hovered(stats_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, stats_rect, 9.0);
                    }
                    let tip = format!(
                        "CPU {}% · RAM {}% · GPU {}%",
                        stats.cpu_pct, stats.ram_pct, stats.gpu_pct
                    );
                    self.hovered_tooltip = Some((tip, mid_x, cy + stats_h * 0.5, 0.0));
                }
                let rows = [
                    ("C", stats.cpu_pct),
                    ("R", stats.ram_pct),
                    ("G", stats.gpu_pct),
                ];
                let row_h = (stats_h - 6.0) / 3.0;
                for (idx, (tag, pct)) in rows.into_iter().enumerate() {
                    let val_col = stat_value_color(pct, is_liquid);
                    let text = format!("{tag} {pct}%");
                    self.surface.draw_text_themed(
                        cfg,
                        &text,
                        &self.fmt_side_stat,
                        rect_f(x0 + 2.0, cy + 3.0 + idx as f32 * row_h, dock_w - 4.0, row_h),
                        val_col,
                    );
                }
                self.hits.push(HitZone {
                    rect: stats_hit,
                    visual_rect: stats_rect,
                    action: DockAction::ToggleStatsPopup,
                    accent: (0.84, 0.90, 1.0),
                    tooltip: Some("System Monitor".into()),
                });
                cy += stats_h;
            }

            // 5a. Compact Vertical Media Tile (32x32 rounded album-art / play-pause)
            if budget.show_media {
                let tile_rect = rect_f(mid_x - 16.0, cy + 2.0, 32.0, 32.0);
                let tile_hit = rect_f(hit_x_left, cy, hit_x_w, VERT_MEDIA_SLOT);
                let media_tip = if media.has_session && !media.title.trim().is_empty() {
                    let state_lbl = if media.is_playing { "Pause" } else { "Play" };
                    if media.artist.trim().is_empty() {
                        format!("{state_lbl} · {}", media.title)
                    } else {
                        format!("{state_lbl} · {} — {}", media.title, media.artist)
                    }
                } else {
                    "Media · Play/Pause".to_string()
                };
                let hovered = self.is_hovered(tile_hit);
                if hovered {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, tile_rect, 8.0);
                    }
                    self.hovered_tooltip = Some((media_tip.clone(), mid_x, cy + 18.0, 0.0));
                }
                let media_tint = if media.has_session && media.is_playing {
                    Some(media.accent_rgb)
                } else {
                    None
                };
                self.draw_inline_sub_pill_tinted(cfg, tile_rect, 8.0, media_tint, 0.12);
                if media.has_session {
                    if let Some(bmp) = &self.media_art_bmp {
                        self.surface.draw_bitmap_rounded(bmp, tile_rect, 8.0, 1.0);
                    } else {
                        self.draw_music_note_squircle(tile_rect, 8.0, is_liquid);
                    }
                } else {
                    self.draw_music_note_squircle(tile_rect, 8.0, is_liquid);
                }
                // Subtle translucent play/pause badge on hover or when paused with active session
                if hovered || (media.has_session && !media.is_playing) {
                    self.surface.fill_rounded_rect(
                        tile_rect,
                        8.0,
                        (0.05, 0.06, 0.08, if hovered { 0.45 } else { 0.30 }),
                    );
                    self.draw_media_transport_glyph(
                        mid_x,
                        cy + 18.0,
                        MediaTransportGlyph::PlayPause,
                        media.is_playing,
                        (1.0, 1.0, 1.0, 0.96),
                    );
                }
                self.hits.push(HitZone {
                    rect: tile_hit,
                    visual_rect: tile_rect,
                    action: DockAction::MediaTogglePlayPause,
                    accent: if media.has_session {
                        media.accent_rgb
                    } else {
                        DEFAULT_PLATINUM_ACCENT
                    },
                    tooltip: Some(media_tip),
                });
                cy += VERT_MEDIA_SLOT;
            }

            // 5b. Compact Vertical Weather Tile (34x32 stacked icon + temp)
            if budget.show_weather {
                let w_rect = rect_f(mid_x - 17.0, cy + 2.0, 34.0, 32.0);
                let w_hit = rect_f(hit_x_left, cy, hit_x_w, VERT_WEATHER_SLOT);
                let loaded = weather.has_data && !weather.city.trim().is_empty();
                let w_tip = if loaded {
                    format_dock_weather_tooltip(weather, cfg.weather_use_fahrenheit)
                } else {
                    "Weather".to_string()
                };
                if self.is_hovered(w_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, w_rect, 8.0);
                    }
                    self.hovered_tooltip = Some((w_tip.clone(), mid_x, cy + 18.0, 0.0));
                }
                let w_kind = if loaded {
                    weather.kind
                } else if weather.is_day {
                    WeatherKind::PartlyCloudyDay
                } else {
                    WeatherKind::PartlyCloudyNight
                };
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    w_rect,
                    8.0,
                    Some(weather_pill_tint(w_kind)),
                    0.09,
                );
                if let Some(bmp) = self.weather_icons.get(&w_kind.icon_key()) {
                    self.surface
                        .draw_bitmap(bmp, rect_f(mid_x - 9.0, cy + 1.0, 18.0, 18.0), 1.0);
                } else {
                    self.draw_weather_glyph(mid_x, cy + 11.5, 0.62, w_kind, 1.0);
                }
                let temp_str = if loaded {
                    format_temp(weather.temp_c, cfg.weather_use_fahrenheit)
                } else {
                    "--°".to_string()
                };
                self.surface.draw_text_themed(
                    cfg,
                    &temp_str,
                    &self.fmt_side_weather_temp,
                    rect_f(w_rect.left, cy + 19.0, 34.0, 14.0),
                    if is_liquid {
                        (1.0, 1.0, 1.0, 0.98)
                    } else {
                        (0.96, 0.97, 0.99, 0.98)
                    },
                );
                self.hits.push(HitZone {
                    rect: w_hit,
                    visual_rect: w_rect,
                    action: DockAction::OpenWeatherWidget,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some(w_tip),
                });
                cy += VERT_WEATHER_SLOT;
            }

            // 5b2. Compact Vertical Stock Tile
            if budget.show_stock {
                let rect = rect_f(mid_x - 17.0, cy + 2.0, 34.0, 28.0);
                let hit = rect_f(hit_x_left, cy, hit_x_w, VERT_STOCK_SLOT);
                let pct_rgb = if widgets.stock_name.is_empty() {
                    (0.62, 0.66, 0.72)
                } else if widgets.stock_up {
                    (0.94, 0.32, 0.30)
                } else {
                    (0.20, 0.78, 0.42)
                };
                let tip = if widgets.stock_tooltip.trim().is_empty() {
                    "Stocks · Empty".to_string()
                } else {
                    "Stocks · Click to open watchlist".to_string()
                        + " · "
                        + widgets.stock_tooltip
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 8.0);
                    }
                    self.hovered_tooltip = Some((tip.clone(), mid_x, cy + 16.0, 0.0));
                }
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    8.0,
                    Some(pct_rgb),
                    if widgets.stock_name.is_empty() { 0.02 } else { 0.08 },
                );
                self.surface.draw_text_themed(
                    cfg,
                    widgets.stock_pct,
                    &self.fmt_side_widget,
                    rect_f(rect.left, cy + 3.0, 34.0, 13.0),
                    (pct_rgb.0, pct_rgb.1, pct_rgb.2, 0.98),
                );
                self.surface.draw_text_themed(
                    cfg,
                    widgets.stock_price,
                    &self.fmt_side_widget,
                    rect_f(rect.left, cy + 16.0, 34.0, 13.0),
                    (0.94, 0.96, 1.0, 0.96),
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::OpenStockWidget,
                    accent: pct_rgb,
                    tooltip: Some(tip),
                });
                cy += VERT_STOCK_SLOT;
            }

            // 5c. Compact Vertical AI Tile
            if budget.show_ai {
                let rect = rect_f(mid_x - 17.0, cy + 2.0, 34.0, 28.0);
                let hit = rect_f(hit_x_left, cy, hit_x_w, VERT_AI_SLOT);
                let tip = if widgets.ai_tooltip.trim().is_empty() {
                    "AI Quota".to_string()
                } else {
                    widgets.ai_tooltip.to_string()
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 8.0);
                    }
                    self.hovered_tooltip = Some((tip.clone(), mid_x, cy + 16.0, 0.0));
                }
                let pct_opt = widgets.ai_pct.map(|p| p.min(100));
                let ring_col = ai_quota_ring_color(pct_opt);
                let ai_tint = pct_opt.map(|_| (ring_col.0, ring_col.1, ring_col.2));
                self.draw_inline_sub_pill_tinted(cfg, rect, 8.0, ai_tint, 0.08);
                let ring_cy = cy + 10.5;
                if let Some(bmp) = widgets.ai_provider.and_then(|p| self.ai_logos.get(&p)) {
                    self.surface
                        .draw_bitmap(bmp, rect_f(mid_x - 5.0, ring_cy - 5.0, 10.0, 10.0), 1.0);
                } else {
                    self.draw_sparkle_glyph(mid_x, ring_cy, 3.6, ring_col);
                }
                self.surface
                    .stroke_ellipse(mid_x, ring_cy, 8.2, 8.2, 1.6, (1.0, 1.0, 1.0, 0.14));
                let fill_ratio = pct_opt.unwrap_or(0) as f32 / 100.0;
                if fill_ratio > 0.0 {
                    self.surface.draw_arc(
                        mid_x,
                        ring_cy,
                        8.2,
                        -90.0,
                        360.0 * fill_ratio,
                        1.6,
                        ring_col,
                    );
                }
                let pct_str = match pct_opt {
                    Some(p) => format!("{p}%"),
                    None => "--%".to_string(),
                };
                self.surface.draw_text_themed(
                    cfg,
                    &pct_str,
                    &self.fmt_side_widget,
                    rect_f(rect.left, cy + 18.0, 34.0, 12.0),
                    (1.0, 1.0, 1.0, 0.96),
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::OpenAiWidget,
                    accent: (ring_col.0, ring_col.1, ring_col.2),
                    tooltip: Some(tip),
                });
                cy += VERT_AI_SLOT;
            }

            // 5d. Compact Vertical Focus Timer Tile
            if budget.show_timer {
                let rect = rect_f(mid_x - 17.0, cy + 2.0, 34.0, 28.0);
                let hit = rect_f(hit_x_left, cy, hit_x_w, VERT_TIMER_SLOT);
                let tip = format!("Focus Timer · {}", widgets.timer_text);
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 8.0);
                    }
                    self.hovered_tooltip = Some((tip.clone(), mid_x, cy + 16.0, 0.0));
                }
                let amber_rgb = (0.98, 0.72, 0.24);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    8.0,
                    if widgets.timer_running {
                        Some(amber_rgb)
                    } else {
                        None
                    },
                    if widgets.timer_running { 0.10 } else { 0.0 },
                );
                if widgets.timer_running {
                    self.surface
                        .stroke_rounded_rect(rect, 8.0, 1.0, (0.98, 0.72, 0.24, 0.42));
                }
                let ring_cy = cy + 10.5;
                let amber = (0.98, 0.72, 0.24, 0.98);
                let prog = widgets.timer_progress.clamp(0.0, 1.0);
                self.surface
                    .stroke_ellipse(mid_x, ring_cy, 6.0, 6.0, 1.7, (1.0, 1.0, 1.0, 0.14));
                if prog > 0.005 {
                    self.surface
                        .draw_arc(mid_x, ring_cy, 6.0, -90.0, 360.0 * prog, 1.7, amber);
                }
                self.surface.fill_ellipse(mid_x, ring_cy, 1.2, 1.2, amber);
                let txt_col = if widgets.timer_running {
                    (1.0, 0.94, 0.82, 1.0)
                } else {
                    (0.95, 0.97, 1.0, 0.94)
                };
                self.surface.draw_text_themed(
                    cfg,
                    widgets.timer_text,
                    &self.fmt_side_widget,
                    rect_f(rect.left, cy + 17.5, 34.0, 12.0),
                    txt_col,
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::OpenTimerWidget,
                    accent: amber_rgb,
                    tooltip: Some(tip),
                });
                cy += VERT_TIMER_SLOT;
            }

            // 5e. Compact Vertical Quick Shelf Tile
            if budget.show_shelf {
                let rect = rect_f(mid_x - 17.0, cy + 2.0, 34.0, 28.0);
                let hit = rect_f(hit_x_left, cy, hit_x_w, VERT_SHELF_SLOT);
                let tip = if widgets.shelf_preview.trim().is_empty() {
                    format!("Quick Shelf ({} items)", widgets.shelf_count)
                } else {
                    format!("Shelf ({}) · {}", widgets.shelf_count, widgets.shelf_preview)
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 8.0);
                    }
                    self.hovered_tooltip = Some((tip.clone(), mid_x, cy + 16.0, 0.0));
                }
                let sky_rgb = (0.38, 0.68, 1.0);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    8.0,
                    if widgets.shelf_count > 0 {
                        Some(sky_rgb)
                    } else {
                        None
                    },
                    if widgets.shelf_count > 0 { 0.08 } else { 0.0 },
                );
                self.draw_shelf_glyph(mid_x, cy + 10.5, (0.38, 0.68, 1.0, 0.98));
                let cnt = widgets.shelf_count.to_string();
                let txt_col = if widgets.shelf_count > 0 {
                    (0.92, 0.97, 1.0, 0.98)
                } else {
                    (0.84, 0.90, 0.98, 0.86)
                };
                self.surface.draw_text_themed(
                    cfg,
                    &cnt,
                    &self.fmt_side_widget,
                    rect_f(rect.left, cy + 16.0, 34.0, 13.0),
                    txt_col,
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::OpenShelfWidget,
                    accent: sky_rgb,
                    tooltip: Some(tip),
                });
                cy += VERT_SHELF_SLOT;
            }

            // 5f. Compact Vertical Keep Awake Tile
            if budget.show_awake {
                let rect = rect_f(mid_x - 17.0, cy + 2.0, 34.0, 28.0);
                let hit = rect_f(hit_x_left, cy, hit_x_w, VERT_AWAKE_SLOT);
                let active = widgets.awake_badge.is_some();
                let label = widgets.awake_badge.unwrap_or("Off");
                let tip = if let Some(b) = widgets.awake_badge {
                    format!("Keep Awake · {b}")
                } else {
                    "Keep Awake · Off".to_string()
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 8.0);
                    }
                    self.hovered_tooltip = Some((tip.clone(), mid_x, cy + 16.0, 0.0));
                }
                let awake_rgb = (0.98, 0.68, 0.20);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    8.0,
                    Some(awake_rgb),
                    if active { 0.15 } else { 0.05 },
                );
                if active {
                    self.surface
                        .stroke_rounded_rect(rect, 8.0, 1.0, (0.98, 0.74, 0.30, 0.44));
                }
                let cup_col = if active {
                    (0.98, 0.68, 0.20, 1.0)
                } else {
                    (0.86, 0.58, 0.32, 0.92)
                };
                let txt_col = if active {
                    (1.0, 0.93, 0.76, 1.0)
                } else {
                    (0.94, 0.86, 0.78, 0.88)
                };
                self.draw_coffee_glyph(mid_x, cy + 10.5, cup_col);
                self.surface.draw_text_themed(
                    cfg,
                    label,
                    &self.fmt_side_widget,
                    rect_f(rect.left, cy + 16.0, 34.0, 13.0),
                    txt_col,
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::CycleAwakeWidget,
                    accent: awake_rgb,
                    tooltip: Some(tip),
                });
                cy += VERT_AWAKE_SLOT;
            }

            // 5g. Compact Vertical Battery Tile
            if budget.show_battery {
                let rect = rect_f(mid_x - 17.0, cy + 2.0, 34.0, 28.0);
                let hit = rect_f(hit_x_left, cy, hit_x_w, VERT_BATTERY_SLOT);
                let tip = if widgets.battery_has_battery {
                    format!("Battery {}%", widgets.battery_pct)
                } else {
                    "AC Power".to_string()
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 8.0);
                    }
                    self.hovered_tooltip = Some((tip.clone(), mid_x, cy + 16.0, 0.0));
                }
                let bat_col = battery_status_color(widgets.battery_has_battery, widgets.battery_pct);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    8.0,
                    Some((bat_col.0, bat_col.1, bat_col.2)),
                    0.07,
                );
                let shell_col = if widgets.battery_has_battery {
                    (0.94, 0.97, 1.0, 0.94)
                } else {
                    bat_col
                };
                self.draw_battery_glyph(
                    mid_x,
                    cy + 10.5,
                    widgets.battery_pct,
                    widgets.battery_charging,
                    widgets.battery_has_battery,
                    shell_col,
                );
                let bat_txt = if widgets.battery_has_battery {
                    format!("{}%", widgets.battery_pct)
                } else {
                    "AC".to_string()
                };
                self.surface.draw_text_themed(
                    cfg,
                    &bat_txt,
                    &self.fmt_side_widget,
                    rect_f(rect.left, cy + 16.0, 34.0, 13.0),
                    bat_col,
                );
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::ToggleStatsPopup,
                    accent: (bat_col.0, bat_col.1, bat_col.2),
                    tooltip: Some(tip),
                });
                cy += VERT_BATTERY_SLOT;
            }

            // 5h. Compact Vertical Quick Tools Strip (Color, Snip, OCR)
            if budget.show_tools {
                let outer = rect_f(mid_x - 17.0, cy + 2.0, 34.0, VERT_TOOLS_SLOT - 4.0);
                self.draw_inline_sub_pill(cfg, outer, 8.0);
                let tools = [
                    (
                        QuickToolGlyph::ColorPicker,
                        DockAction::StartColorPicker,
                        "Color Picker (Ctrl+Alt+P)",
                    ),
                    (
                        QuickToolGlyph::RegionSnip,
                        DockAction::StartRegionSnip,
                        "Screen Snip (Ctrl+Alt+S)",
                    ),
                    (
                        QuickToolGlyph::TextExtract,
                        DockAction::StartTextExtract,
                        "Text OCR (Ctrl+Alt+O)",
                    ),
                ];
                let btn_h = 18.0f32;
                let start_y = outer.top + 3.0;
                for (idx, (glyph, action, tip)) in tools.into_iter().enumerate() {
                    let by = start_y + idx as f32 * btn_h;
                    let btn_r = rect_f(mid_x - 14.0, by, 28.0, btn_h);
                    let hit = rect_f(hit_x_left, by, hit_x_w, btn_h);
                    let tool_col = quick_tool_color(glyph);
                    let hovered = self.is_hovered(hit);
                    self.surface.fill_ellipse(
                        mid_x,
                        by + btn_h * 0.5,
                        7.5,
                        7.5,
                        (tool_col.0, tool_col.1, tool_col.2, if hovered { 0.28 } else { 0.16 }),
                    );
                    if hovered {
                        self.hovered_tooltip = Some((tip.into(), mid_x, by + btn_h * 0.5, 0.0));
                    }
                    self.draw_quick_tool_glyph(mid_x, by + btn_h * 0.5, glyph, tool_col);
                    self.hits.push(HitZone {
                        rect: hit,
                        visual_rect: btn_r,
                        action,
                        accent: (tool_col.0, tool_col.1, tool_col.2),
                        tooltip: Some(tip.into()),
                    });
                }
                cy += VERT_TOOLS_SLOT;
            }

            // 5i. Compact Vertical Focus / DND Tile
            if budget.show_dnd {
                let rect = rect_f(mid_x - 15.0, cy + 2.0, 30.0, 26.0);
                let hit = rect_f(hit_x_left, cy, hit_x_w, VERT_DND_SLOT);
                let tip = if widgets.dnd_enabled {
                    "Focus / Do Not Disturb (On)"
                } else {
                    "Focus / Do Not Disturb (Off)"
                };
                if self.is_hovered(hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, rect, 8.0);
                    }
                    self.hovered_tooltip = Some((tip.into(), mid_x, cy + 15.0, 0.0));
                }
                let dnd_rgb = (0.58, 0.56, 1.0);
                self.draw_inline_sub_pill_tinted(
                    cfg,
                    rect,
                    8.0,
                    Some(dnd_rgb),
                    if widgets.dnd_enabled { 0.20 } else { 0.05 },
                );
                if widgets.dnd_enabled {
                    self.surface
                        .stroke_rounded_rect(rect, 8.0, 1.0, (0.68, 0.66, 1.0, 0.48));
                }
                let col = if widgets.dnd_enabled {
                    (0.68, 0.66, 1.0, 1.0)
                } else {
                    (0.62, 0.66, 0.94, 0.92)
                };
                self.draw_moon_glyph(mid_x, cy + 15.0, col);
                self.hits.push(HitZone {
                    rect: hit,
                    visual_rect: rect,
                    action: DockAction::ToggleDndWidget,
                    accent: dnd_rgb,
                    tooltip: Some(tip.into()),
                });
                cy += VERT_DND_SLOT;
            }

            // 6. Compact 2-line Clock
            if core.show_clock {
                let clock_rect = rect_f(x0 + 4.0, cy + 1.0, dock_w - 8.0, clock_h - 2.0);
                let clock_hit = rect_f(hit_x_left, cy, hit_x_w, clock_h);
                if self.is_hovered(clock_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, clock_rect, 9.0);
                    }
                    self.hovered_tooltip = Some((
                        format!("Clock · {}", stats.clock_text),
                        mid_x,
                        cy + clock_h * 0.5,
                        0.0,
                    ));
                }
                let (time_line, suffix_line) = split_clock_lines(&stats.clock_text);
                let clock_fg = if is_liquid {
                    (1.0, 1.0, 1.0, 1.0)
                } else {
                    (0.97, 0.97, 0.99, 0.98)
                };
                if let Some(suffix) = suffix_line {
                    self.surface.draw_text_themed(
                        cfg,
                        time_line,
                        &self.fmt_side_clock_top,
                        rect_f(x0 + 2.0, cy + 4.0, dock_w - 4.0, 16.0),
                        clock_fg,
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        suffix,
                        &self.fmt_side_clock_sub,
                        rect_f(x0 + 2.0, cy + 19.0, dock_w - 4.0, 13.0),
                        if is_liquid {
                            (0.90, 0.94, 1.0, 0.88)
                        } else {
                            (0.72, 0.75, 0.82, 0.88)
                        },
                    );
                } else {
                    self.surface.draw_text_themed(
                        cfg,
                        time_line,
                        &self.fmt_side_clock_top,
                        rect_f(x0 + 2.0, cy + 4.0, dock_w - 4.0, clock_h - 8.0),
                        clock_fg,
                    );
                }
                self.hits.push(HitZone {
                    rect: clock_hit,
                    visual_rect: clock_rect,
                    action: DockAction::ToggleClockPopup,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("Clock & Calendar".into()),
                });
                cy += clock_h;
            }

            // Horizontal hairline divider
            if budget.dividers.show_right_divider {
                self.surface
                    .draw_line(x0 + 11.0, cy + 4.0, x0 + dock_w - 11.0, cy + 4.0, 1.0, div_col);
                cy += 10.0;
            }

            // 7. System Tray chevron (> on Left, < on Right)
            if core.show_tray {
                let tray_w = util_max_w.min(30.0);
                let tray_rect = rect_f(mid_x - tray_w * 0.5, cy + 1.0, tray_w, 26.0);
                let tray_hit = rect_f(hit_x_left, cy, hit_x_w, 28.0);
                if self.is_hovered(tray_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, tray_rect, 8.0);
                    }
                    self.hovered_tooltip = Some(("System Tray".into(), mid_x, cy + 14.0, 0.0));
                }
                self.draw_tray_chevron(mid_x, cy + 14.0, pos, glyph_col);
                self.hits.push(HitZone {
                    rect: tray_hit,
                    visual_rect: tray_rect,
                    action: DockAction::ToggleTrayPopup,
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: Some("System Tray".into()),
                });
                cy += 28.0;
            }

            // 7a. 1-click App Update button (visible only when an update is available and fits)
            if budget.show_update_btn {
                if let Some(tag) = self.update_tag.clone() {
                    let upd_rect = rect_f(mid_x - 13.0, cy + 1.0, 26.0, 26.0);
                    let upd_hit = rect_f(hit_x_left, cy, hit_x_w, VERT_UPDATE_SLOT);
                    let hovered = self.is_hovered(upd_hit);
                    let tip = format!("Update {tag} ready");
                    if hovered {
                        self.hovered_tooltip = Some((tip.clone(), mid_x, cy + 14.0, 0.0));
                    }
                    self.draw_update_button(upd_rect, hovered);
                    self.hits.push(HitZone {
                        rect: upd_hit,
                        visual_rect: upd_rect,
                        action: DockAction::TriggerAppUpdate,
                        accent: DEFAULT_PLATINUM_ACCENT,
                        tooltip: Some(tip),
                    });
                    cy += VERT_UPDATE_SLOT;
                }
            }

            // 7b. Pinned Folder Stacks (stationary utility icons right before Recycle Bin)
            if !cfg.dock_stacks.is_empty() {
                cy += budget.stack_gap;
                let stack_zones = build_stack_hit_zones(
                    &cfg.dock_stacks,
                    true,
                    cy,
                    mid_x,
                    util_max_w,
                    hit_x_left,
                    hit_x_w,
                    budget.stack_slot,
                );
                let stack_sz = (dock_w - 14.0).clamp(22.0, 28.0).min(budget.stack_icon_base);
                for (stack_idx, zone) in stack_zones.into_iter().enumerate() {
                    let hovered = self.is_hovered(zone.rect);
                    let scx = (zone.visual_rect.left + zone.visual_rect.right) * 0.5;
                    let scy = (zone.visual_rect.top + zone.visual_rect.bottom) * 0.5;
                    if hovered {
                        if !cfg.liquid_lens_enabled {
                            self.draw_hover_pill(cfg, zone.visual_rect, 8.5);
                        }
                        if let Some(ref tip) = zone.tooltip {
                            self.hovered_tooltip = Some((tip.clone(), mid_x, scy, 0.0));
                        }
                    }
                    if let Some(stack) = cfg.dock_stacks.get(stack_idx) {
                        let custom_bmp = stack
                            .custom_icon_path
                            .as_deref()
                            .map(str::trim)
                            .filter(|p| !p.is_empty())
                            .and_then(|p| self.stack_custom_icons.get(p));
                        self.draw_stack_folder_icon(
                            scx, scy, stack_sz, is_liquid, hovered, stack, custom_bmp,
                        );
                    }
                    self.hits.push(zone);
                    cy += budget.stack_slot;
                }
            }

            // 8. Recycle Bin (stationary utility icon)
            if core.show_recycle_bin {
                let bin_w = util_max_w.min(34.0);
                let bin_rect = rect_f(mid_x - bin_w * 0.5, cy + 1.0, bin_w, 32.0);
                let bin_hit = rect_f(hit_x_left, cy, hit_x_w, 34.0);
                let bin_cy = cy + 17.0;
                if self.is_hovered(bin_hit) {
                    if !cfg.liquid_lens_enabled {
                        self.draw_hover_pill(cfg, bin_rect, 8.0);
                    }
                    self.hovered_tooltip = Some(("Recycle Bin".into(), mid_x, bin_cy, 0.0));
                }
                if let Some(bmp) = &self.recycle_bmp {
                    self.surface.draw_bitmap(
                        bmp,
                        rect_f(mid_x - 14.0, bin_cy - 14.0, 28.0, 28.0),
                        1.0,
                    );
                }
                self.hits.push(HitZone {
                    rect: bin_hit,
                    visual_rect: bin_rect,
                    action: DockAction::OpenRecycleBin,
                    accent: self.recycle_accent,
                    tooltip: Some("Recycle Bin".into()),
                });
            }

            // Dragged pinned icon rendered on top along Y (lifted inward along X at 1.16x)
            if let Some((ref drag_id, drag_y)) = active_drag {
                let draw_size = icon_base * 1.16;
                let (lift_dx, lift_dy) = inward_lift_offset(pos, 6.0);
                let ix = mid_x - draw_size * 0.5 + lift_dx;
                let iy = drag_y - draw_size * 0.5 + lift_dy;
                self.draw_dragged_icon(drag_id, ix, iy, draw_size);
            }

            if !popup_open && active_drag.is_none() {
                self.draw_hover_tooltip(cfg);
            }
        }

        self.surface.end_draw();
    }

    fn draw_capsule_and_droplet(&self, cfg: &AppConfig, vertical: bool) {
        let dock_thickness = cfg.dock_height;
        let drop_alpha = if cfg.liquid_lens_enabled {
            self.droplet_alpha.value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let max_cross = (dock_thickness - 4.0).max(28.0);
        let (base_w, base_h) = if vertical {
            (
                self.droplet_w.value.clamp(10.0, max_cross),
                self.droplet_h.value.clamp(10.0, 64.0),
            )
        } else {
            (
                self.droplet_w.value.clamp(10.0, 150.0),
                self.droplet_h.value.clamp(10.0, max_cross),
            )
        };
        let raw_vel = if vertical {
            self.droplet_y.velocity.abs()
        } else {
            self.droplet_x.velocity.abs()
        };
        let raw_stretch = if raw_vel < 8.0 {
            0.0
        } else {
            ((raw_vel - 8.0) / 1400.0).clamp(0.0, 0.22)
        };
        let primary_extent = if vertical { base_h } else { base_w };
        let stretch_cap = if primary_extent <= 22.0 {
            0.0
        } else if primary_extent <= 38.0 {
            0.14
        } else {
            0.22
        };
        let stretch = raw_stretch.min(stretch_cap);
        let bulge_strength = drop_alpha * (1.0 + stretch * 0.25).min(1.15);
        let bulge_axis = if vertical {
            self.droplet_y.value
        } else {
            self.droplet_x.value
        };

        self.surface.draw_themed_glass_with_bulge(
            cfg,
            SurfaceRole::DockCapsule,
            self.dock_rect,
            cfg.dock_corner_radius,
            cfg.dock_opacity,
            true,
            bulge_axis,
            bulge_strength,
            vertical,
        );

        if drop_alpha > 0.005 {
            let press_scale = 1.0 - self.droplet_press.value.clamp(-0.2, 1.0) * 0.08;
            let (scale_x, scale_y) = if vertical {
                (
                    (1.0 / (1.0 + stretch * 0.72)) * press_scale,
                    (1.0 + stretch) * press_scale,
                )
            } else {
                (
                    (1.0 + stretch) * press_scale,
                    (1.0 / (1.0 + stretch * 0.72)) * press_scale,
                )
            };
            let draw_w = base_w * scale_x;
            let draw_h = base_h * scale_y;
            let dock_w = self.dock_rect.right - self.dock_rect.left;
            let dock_h = self.dock_rect.bottom - self.dock_rect.top;
            let (drop_cx, drop_cy) = if vertical {
                let min_cy = self.dock_rect.top + (draw_h * 0.5).min(dock_h * 0.5) + 2.0;
                let max_cy = self.dock_rect.bottom - (draw_h * 0.5).min(dock_h * 0.5) - 2.0;
                let cy = if max_cy > min_cy {
                    self.droplet_y.value.clamp(min_cy, max_cy)
                } else {
                    self.dock_rect.top + dock_h * 0.5
                };
                (self.dock_rect.left + dock_w * 0.5, cy)
            } else {
                let min_cx = self.dock_rect.left + (draw_w * 0.5).min(dock_w * 0.5) + 2.0;
                let max_cx = self.dock_rect.right - (draw_w * 0.5).min(dock_w * 0.5) - 2.0;
                let cx = if max_cx > min_cx {
                    self.droplet_x.value.clamp(min_cx, max_cx)
                } else {
                    self.dock_rect.left + dock_w * 0.5
                };
                (cx, self.dock_rect.top + dock_h * 0.5)
            };
            let drop_rect = rect_f(
                drop_cx - draw_w * 0.5,
                drop_cy - draw_h * 0.5,
                draw_w,
                draw_h,
            );
            let drop_radius = (draw_h * 0.5).min(draw_w * 0.5);
            let accent = (
                self.droplet_color[0].value.clamp(0.0, 1.0),
                self.droplet_color[1].value.clamp(0.0, 1.0),
                self.droplet_color[2].value.clamp(0.0, 1.0),
            );
            self.surface.draw_liquid_droplet(
                cfg,
                LiquidDropletParams {
                    rect: drop_rect,
                    radius: drop_radius,
                    opacity: drop_alpha,
                    accent_rgb: accent,
                    accent_strength: 0.92,
                    sheer_center: 0.0,
                },
            );
        }
    }

    fn draw_start_glyph(&self, cx: f32, cy: f32) {
        let wx = cx - 9.0;
        let wy = cy - 9.0;
        let pane = (0.0, 0.47, 0.84, 1.0); // Official Windows blue
        self.surface
            .fill_rounded_rect(rect_f(wx, wy, 8.2, 8.2), 1.2, pane);
        self.surface
            .fill_rounded_rect(rect_f(wx + 9.6, wy, 8.2, 8.2), 1.2, pane);
        self.surface
            .fill_rounded_rect(rect_f(wx, wy + 9.6, 8.2, 8.2), 1.2, pane);
        self.surface
            .fill_rounded_rect(rect_f(wx + 9.6, wy + 9.6, 8.2, 8.2), 1.2, pane);
    }

    fn draw_update_button(&self, rect: D2D_RECT_F, hovered: bool) {
        let fill_alpha = if hovered { 0.98 } else { 0.94 };
        self.surface
            .fill_rounded_rect(rect, 9.0, (0.89, 0.90, 0.92, fill_alpha));
        self.surface
            .stroke_rounded_rect(rect, 9.0, 1.0, (1.0, 1.0, 1.0, 0.45));

        let bx = (rect.left + rect.right) * 0.5;
        let by = (rect.top + rect.bottom) * 0.5;
        let ink = (0.078, 0.086, 0.106, 0.96); // #14161B obsidian glyph

        // Downward arrow shaft + chevron
        self.surface
            .draw_line(bx, by - 5.5, bx, by + 2.0, 1.8, ink);
        self.surface
            .draw_line(bx - 3.8, by - 1.2, bx, by + 2.4, 1.8, ink);
        self.surface
            .draw_line(bx + 3.8, by - 1.2, bx, by + 2.4, 1.8, ink);

        // Horizontal base tray with subtle side ticks
        self.surface
            .draw_line(bx - 5.2, by + 3.2, bx - 5.2, by + 5.5, 1.7, ink);
        self.surface
            .draw_line(bx - 5.2, by + 5.5, bx + 5.2, by + 5.5, 1.7, ink);
        self.surface
            .draw_line(bx + 5.2, by + 5.5, bx + 5.2, by + 3.2, 1.7, ink);
    }

    fn draw_search_glyph(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        let sx = cx - 7.0;
        let sy = cy - 7.0;
        self.surface
            .stroke_rounded_rect(rect_f(sx, sy, 11.5, 11.5), 5.75, 1.8, col);
        self.surface
            .draw_line(sx + 10.0, sy + 10.0, sx + 14.5, sy + 14.5, 1.9, col);
    }

    fn draw_control_center_glyph(&self, ctrl_cx: f32, mid_y: f32, muted: bool, is_liquid: bool) {
        let track_w = 16.0;
        let track_x = ctrl_cx - track_w * 0.5;
        let top_y = mid_y - 3.25;
        let bot_y = mid_y + 3.25;
        let track_col = if is_liquid {
            (1.0, 1.0, 1.0, 0.52)
        } else {
            (0.95, 0.96, 0.99, 0.38)
        };
        let knob_col = if is_liquid {
            (1.0, 1.0, 1.0, 1.0)
        } else {
            (0.95, 0.96, 0.99, 0.96)
        };

        self.surface
            .fill_rounded_rect(rect_f(track_x, top_y - 1.0, track_w, 2.0), 1.0, track_col);
        self.surface
            .fill_ellipse(ctrl_cx - 3.5, top_y, 2.5, 2.5, knob_col);

        self.surface
            .fill_rounded_rect(rect_f(track_x, bot_y - 1.0, track_w, 2.0), 1.0, track_col);
        self.surface
            .fill_ellipse(ctrl_cx + 3.5, bot_y, 2.5, 2.5, knob_col);

        if muted {
            self.surface.fill_ellipse(
                ctrl_cx + 9.0,
                mid_y - 6.2,
                2.2,
                2.2,
                (0.95, 0.38, 0.38, 0.98),
            );
        }
    }

    fn draw_tray_chevron(
        &self,
        cx: f32,
        cy: f32,
        pos: DockPosition,
        col: (f32, f32, f32, f32),
    ) {
        match pos {
            DockPosition::Bottom => {
                self.surface
                    .draw_line(cx - 5.0, cy + 2.5, cx, cy - 2.5, 1.8, col);
                self.surface
                    .draw_line(cx, cy - 2.5, cx + 5.0, cy + 2.5, 1.8, col);
            }
            DockPosition::Top => {
                self.surface
                    .draw_line(cx - 5.0, cy - 2.5, cx, cy + 2.5, 1.8, col);
                self.surface
                    .draw_line(cx, cy + 2.5, cx + 5.0, cy - 2.5, 1.8, col);
            }
            DockPosition::Left => {
                self.surface
                    .draw_line(cx - 2.5, cy - 5.0, cx + 2.5, cy, 1.8, col);
                self.surface
                    .draw_line(cx + 2.5, cy, cx - 2.5, cy + 5.0, 1.8, col);
            }
            DockPosition::Right => {
                self.surface
                    .draw_line(cx + 2.5, cy - 5.0, cx - 2.5, cy, 1.8, col);
                self.surface
                    .draw_line(cx - 2.5, cy, cx + 2.5, cy + 5.0, 1.8, col);
            }
        }
    }

    fn draw_app_badge(&self, item: &DockAppItem, icon_rect: D2D_RECT_F) {
        let count = badge_count_for_item(item, &self.app_badges);
        let Some(text) = format_badge_count(count) else {
            return;
        };
        let pill = badge_pill_rect(icon_rect, &text, self.host_width, self.host_height);
        let h = pill.bottom - pill.top;
        let w = pill.right - pill.left;
        let radius = h * 0.5;
        let shadow_rect = rect_f(pill.left, pill.top + 1.0, w, h);
        self.surface
            .fill_rounded_rect(shadow_rect, radius, (0.0, 0.0, 0.0, 0.35));
        self.surface
            .fill_rounded_rect(pill, radius, (0.96, 0.24, 0.22, 0.96));
        self.surface
            .stroke_rounded_rect(pill, radius, 0.9, (1.0, 1.0, 1.0, 0.42));
        self.surface
            .draw_text(&text, &self.fmt_badge, pill, (1.0, 1.0, 1.0, 0.99));
    }

    fn draw_launch_fx(
        &self,
        slot_cx: f32,
        slot_cy: f32,
        pos: DockPosition,
        icon_base: f32,
        anim: &LaunchAnim,
        is_liquid: bool,
    ) {
        let (ar, ag, ab) = anim.accent;
        let lift_norm = (anim.lift.value.max(0.0) / 16.0).clamp(0.0, 1.0);
        let ripple_rem = (1.0 - anim.ripple_t).clamp(0.0, 1.0);
        let fade = ripple_rem * ripple_rem * ripple_rem;

        // 1. Soft icon-accent radial halo glow beneath the lifted icon
        let halo_strength = (lift_norm * 0.72).max(fade * 0.85);
        if halo_strength > 0.01 {
            let (ldx, ldy) = inward_lift_offset(pos, anim.lift.value.max(0.0) * 0.35);
            let hx = slot_cx + ldx;
            let hy = slot_cy + ldy;
            let base_r = icon_base * (0.58 + 0.14 * lift_norm);
            let boost = if is_liquid { 1.15 } else { 1.0 };
            self.surface.fill_ellipse(
                hx,
                hy,
                base_r * 1.18,
                base_r * 1.18,
                (ar, ag, ab, (0.09 * halo_strength * boost).min(0.26)),
            );
            self.surface.fill_ellipse(
                hx,
                hy,
                base_r * 0.82,
                base_r * 0.82,
                (
                    (ar * 0.75 + 0.25).min(1.0),
                    (ag * 0.75 + 0.25).min(1.0),
                    (ab * 0.75 + 0.25).min(1.0),
                    (0.18 * halo_strength * boost).min(0.36),
                ),
            );
        }

        // 2. Translucent Liquid Glass specular shockwave ring (0.60x..1.65x icon size)
        if anim.ripple_t < 1.0 && fade > 0.005 {
            let ease = 1.0 - fade;
            let ring_radius = icon_base * (0.30 + 0.525 * ease);
            let outer_stroke = (2.1 - 1.0 * ease).max(0.9);
            self.surface.stroke_ellipse(
                slot_cx,
                slot_cy,
                ring_radius,
                ring_radius,
                outer_stroke,
                (ar, ag, ab, (0.44 * fade).min(0.65)),
            );
            let inner_r = (ring_radius - 0.85).max(2.0);
            self.surface.stroke_ellipse(
                slot_cx,
                slot_cy,
                inner_r,
                inner_r,
                1.05,
                (0.95, 0.97, 1.0, (0.76 * fade).min(0.85)),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stack_folder_icon(
        &self,
        cx: f32,
        cy: f32,
        size: f32,
        is_liquid: bool,
        hovered: bool,
        stack: &DockStackConfig,
        custom_bmp: Option<&ID2D1Bitmap1>,
    ) {
        let s = size.clamp(14.0, 64.0);
        let resolved_icon = stack.icon.resolve_for_folder(&stack.name, &stack.path);
        let (top_rgb, bot_rgb) = stack.color.gradient_rgb(resolved_icon);

        let front_w = s * 0.88;
        let front_h = s * 0.78;
        let front_x = cx - front_w * 0.5;
        let front_y = cy - front_h * 0.5 + s * 0.09;
        let front_r = (s * 0.24).clamp(4.0, 14.0);

        // Card 2 (furthest back peeking stack sheet, softly color-tinted)
        let c2_w = s * 0.66;
        let c2_h = s * 0.50;
        let c2_r = (front_r - 1.2).max(2.6);
        let c2 = rect_f(cx - c2_w * 0.5, front_y - s * 0.175, c2_w, c2_h);
        self.surface.fill_rounded_rect(
            c2,
            c2_r,
            (
                top_rgb.0,
                top_rgb.1,
                top_rgb.2,
                if hovered { 0.28 } else { 0.22 },
            ),
        );
        self.surface.stroke_rounded_rect(
            c2,
            c2_r,
            0.8,
            (1.0, 1.0, 1.0, if hovered { 0.34 } else { 0.22 }),
        );

        // Card 1 (mid peeking stack sheet, softly color-tinted)
        let c1_w = s * 0.78;
        let c1_h = s * 0.58;
        let c1_r = (front_r - 0.6).max(3.0);
        let c1 = rect_f(cx - c1_w * 0.5, front_y - s * 0.09, c1_w, c1_h);
        self.surface.fill_rounded_rect(
            c1,
            c1_r,
            (
                top_rgb.0,
                top_rgb.1,
                top_rgb.2,
                if hovered { 0.42 } else { 0.34 },
            ),
        );
        self.surface.stroke_rounded_rect(
            c1,
            c1_r,
            0.9,
            (1.0, 1.0, 1.0, if hovered { 0.44 } else { 0.30 }),
        );

        // Soft separation drop shadow directly under the front squircle
        let shadow = rect_f(front_x, front_y + 0.8, front_w, front_h);
        self.surface
            .fill_rounded_rect(shadow, front_r, (0.0, 0.0, 0.0, 0.22));

        // Front vibrant glossy color-coded squircle
        let front = rect_f(front_x, front_y, front_w, front_h);
        let body_alpha = if is_liquid {
            if hovered { 0.98 } else { 0.94 }
        } else {
            0.98
        };
        draw_glossy_stack_squircle(
            &self.surface,
            front,
            front_r,
            top_rgb,
            bot_rgb,
            body_alpha,
            hovered,
        );

        let front_cy = front_y + front_h * 0.5;
        if let Some(bmp) = custom_bmp {
            let bmp_sz = (s * 0.64).min(front_h * 0.84).min(front_w * 0.84);
            let dst = rect_f(cx - bmp_sz * 0.5, front_cy - bmp_sz * 0.5, bmp_sz, bmp_sz);
            let bmp_r = (bmp_sz * 0.18).clamp(2.0, 5.0);
            self.surface
                .draw_bitmap_rounded(bmp, dst, bmp_r, if hovered { 1.0 } else { 0.96 });
        } else {
            let glyph_sz = (front_h * 0.64).clamp(9.0, 28.0);
            // Soft dark micro-shadow (+0.8px Y) so crisp white glyph pops on bright amber/gold/teal
            draw_stack_glyph_preview(
                &self.surface,
                resolved_icon,
                cx,
                front_cy + 0.8,
                glyph_sz,
                (0.0, 0.0, 0.0, 0.28),
            );
            draw_stack_glyph_preview(
                &self.surface,
                resolved_icon,
                cx,
                front_cy,
                glyph_sz,
                (1.0, 1.0, 1.0, 0.98),
            );
        }
    }

    fn draw_dragged_icon(&self, drag_id: &str, ix: f32, iy: f32, draw_size: f32) {
        self.surface.fill_rounded_rect(
            rect_f(ix - 2.0, iy + 5.0, draw_size + 4.0, draw_size + 4.0),
            12.0,
            (0.0, 0.0, 0.0, 0.28),
        );
        let halo = rect_f(ix - 3.5, iy - 3.5, draw_size + 7.0, draw_size + 7.0);
        self.surface
            .fill_rounded_rect(halo, 12.0, (1.0, 1.0, 1.0, 0.11));
        self.surface
            .stroke_rounded_rect(halo, 12.0, 1.0, (1.0, 1.0, 1.0, 0.26));

        if let Some(bmp) = self.gpu_icons.get(drag_id) {
            self.surface
                .draw_bitmap(bmp, rect_f(ix, iy, draw_size, draw_size), 1.0);
        } else {
            self.surface.fill_rounded_rect(
                rect_f(ix + 2.0, iy + 2.0, draw_size - 4.0, draw_size - 4.0),
                9.0,
                (0.24, 0.26, 0.30, 0.95),
            );
        }
    }

    fn draw_hover_tooltip(&mut self, cfg: &AppConfig) {
        let Some((ref tip, anchor_x, anchor_y, extra_inward)) = self.hovered_tooltip else {
            return;
        };
        let desired_w = (tip.len() as f32 * 7.2 + 22.0).clamp(54.0, 190.0);
        let tip_r = compute_tooltip_rect_with_clearance(
            cfg.dock_position,
            self.dock_rect,
            self.host_width,
            self.host_height,
            anchor_x,
            anchor_y,
            desired_w,
            extra_inward,
        );
        self.tooltip_rect = Some(tip_r);
        if cfg.is_liquid_glass() {
            self.surface.draw_themed_glass(
                cfg,
                SurfaceRole::DenseOverlay,
                tip_r,
                8.0,
                0.92,
                false,
            );
        } else {
            self.surface
                .fill_rounded_rect(tip_r, 8.0, (0.06, 0.065, 0.075, 0.92));
            self.surface
                .stroke_rounded_rect(tip_r, 8.0, 1.0, (1.0, 1.0, 1.0, 0.15));
        }
        self.surface
            .draw_text_themed(cfg, tip, &self.fmt_tip, tip_r, (0.98, 0.99, 1.0, 1.0));
    }

    fn draw_hover_pill(&self, cfg: &AppConfig, rect: D2D_RECT_F, radius: f32) {
        if cfg.liquid_lens_enabled {
            return;
        }
        if cfg.is_liquid_glass() {
            self.surface
                .fill_rounded_rect(rect, radius, (1.0, 1.0, 1.0, 0.18));
            self.surface
                .stroke_rounded_rect(rect, radius, 0.8, (1.0, 1.0, 1.0, 0.34));
        } else {
            self.surface
                .fill_rounded_rect(rect, radius, (1.0, 1.0, 1.0, 0.10));
        }
    }

    fn draw_inline_sub_pill(&self, cfg: &AppConfig, rect: D2D_RECT_F, radius: f32) {
        self.draw_inline_sub_pill_tinted(cfg, rect, radius, None, 0.0);
    }

    fn draw_inline_sub_pill_tinted(
        &self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        radius: f32,
        tint_rgb: Option<(f32, f32, f32)>,
        tint_alpha: f32,
    ) {
        if cfg.is_liquid_glass() {
            self.surface
                .fill_rounded_rect(rect, radius, (0.05, 0.06, 0.09, 0.34));
            if let Some((r, g, b)) = tint_rgb {
                if tint_alpha > 0.0 {
                    self.surface
                        .fill_rounded_rect(rect, radius, (r, g, b, tint_alpha));
                }
            }
            self.surface
                .stroke_rounded_rect(rect, radius, 1.0, (1.0, 1.0, 1.0, 0.18));
        } else {
            self.surface
                .fill_rounded_rect(rect, radius, (0.08, 0.09, 0.12, 0.56));
            if let Some((r, g, b)) = tint_rgb {
                if tint_alpha > 0.0 {
                    self.surface
                        .fill_rounded_rect(rect, radius, (r, g, b, tint_alpha));
                }
            }
            self.surface
                .stroke_rounded_rect(rect, radius, 1.0, (1.0, 1.0, 1.0, 0.10));
        }
    }

    fn draw_sparkle_glyph(&self, cx: f32, cy: f32, r: f32, col: (f32, f32, f32, f32)) {
        // 4-point star from two crossed thin diamonds + tiny secondary glint
        let mid = r * 0.28;
        self.surface
            .fill_triangle((cx, cy - r), (cx + mid, cy), (cx - mid, cy), col);
        self.surface
            .fill_triangle((cx, cy + r), (cx - mid, cy), (cx + mid, cy), col);
        self.surface
            .fill_triangle((cx - r, cy), (cx, cy - mid), (cx, cy + mid), col);
        self.surface
            .fill_triangle((cx + r, cy), (cx, cy + mid), (cx, cy - mid), col);
        self.surface
            .fill_ellipse(cx + r * 0.72, cy - r * 0.72, 1.0, 1.0, col);
    }

    fn draw_shelf_glyph(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        // Open tray / stacked clipboard lines
        let w = 11.0f32;
        let h = 9.0f32;
        let left = cx - w * 0.5;
        let right = cx + w * 0.5;
        let top = cy - h * 0.5;
        let bot = cy + h * 0.5;
        self.surface
            .draw_line(left, top + 2.5, left, bot, 1.3, col);
        self.surface
            .draw_line(left, bot, right, bot, 1.3, col);
        self.surface
            .draw_line(right, bot, right, top + 2.5, 1.3, col);
        self.surface
            .draw_line(left + 2.2, cy - 0.5, right - 2.2, cy - 0.5, 1.2, col);
        self.surface
            .draw_line(left + 2.2, cy - 3.2, right - 2.2, cy - 3.2, 1.2, col);
    }

    fn draw_coffee_glyph(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        let cup = rect_f(cx - 4.8, cy - 2.2, 8.2, 7.2);
        self.surface.stroke_rounded_rect(cup, 2.2, 1.3, col);
        self.surface
            .draw_arc(cup.right, cy + 1.0, 2.2, -90.0, 180.0, 1.2, col);
        self.surface
            .draw_line(cx - 2.2, cy - 4.2, cx - 1.6, cy - 6.2, 1.1, col);
        self.surface
            .draw_line(cx + 0.6, cy - 4.2, cx + 1.2, cy - 6.2, 1.1, col);
    }

    fn draw_battery_glyph(
        &self,
        cx: f32,
        cy: f32,
        pct: u8,
        charging: bool,
        has_battery: bool,
        col: (f32, f32, f32, f32),
    ) {
        if !has_battery {
            // Crisp AC plug icon
            let body = rect_f(cx - 4.2, cy - 3.0, 8.4, 5.5);
            self.surface.stroke_rounded_rect(body, 1.8, 1.25, col);
            self.surface
                .draw_line(cx - 2.0, cy - 5.5, cx - 2.0, cy - 3.0, 1.25, col);
            self.surface
                .draw_line(cx + 2.0, cy - 5.5, cx + 2.0, cy - 3.0, 1.25, col);
            self.surface
                .draw_line(cx, cy + 2.5, cx, cy + 5.5, 1.25, col);
            return;
        }
        let shell = rect_f(cx - 8.0, cy - 4.5, 14.5, 9.0);
        self.surface.stroke_rounded_rect(shell, 2.0, 1.2, col);
        self.surface
            .fill_rounded_rect(rect_f(shell.right + 0.8, cy - 2.0, 1.6, 4.0), 0.7, col);

        let p = pct.min(100);
        let fill_col = if p >= 40 {
            (0.22, 0.86, 0.56, 0.98)
        } else if p >= 15 {
            (0.98, 0.74, 0.24, 0.98)
        } else {
            (0.96, 0.38, 0.42, 0.98)
        };
        let max_fill_w = 10.5f32;
        let fill_w = (max_fill_w * (p as f32 / 100.0)).max(if p > 0 { 1.5 } else { 0.0 });
        if fill_w > 0.0 {
            self.surface.fill_rounded_rect(
                rect_f(shell.left + 2.0, cy - 2.5, fill_w, 5.0),
                1.0,
                fill_col,
            );
        }
        if charging {
            let bolt_col = (1.0, 0.88, 0.28, 1.0);
            self.surface
                .draw_line(cx - 0.3, cy - 3.0, cx - 2.2, cy + 0.3, 1.35, bolt_col);
            self.surface
                .draw_line(cx - 2.2, cy + 0.3, cx + 0.6, cy + 0.3, 1.35, bolt_col);
            self.surface
                .draw_line(cx + 0.6, cy + 0.3, cx - 1.2, cy + 3.2, 1.35, bolt_col);
        }
    }

    fn draw_quick_tool_glyph(
        &self,
        cx: f32,
        cy: f32,
        kind: QuickToolGlyph,
        col: (f32, f32, f32, f32),
    ) {
        match kind {
            QuickToolGlyph::ColorPicker => {
                // Diagonal eyedropper
                self.surface
                    .draw_line(cx - 4.2, cy + 4.2, cx + 1.8, cy - 1.8, 1.5, col);
                self.surface
                    .draw_line(cx + 0.2, cy - 3.4, cx + 3.4, cy - 0.2, 1.3, col);
                self.surface
                    .fill_ellipse(cx + 3.0, cy - 3.0, 2.0, 2.0, col);
            }
            QuickToolGlyph::RegionSnip => {
                // Crisp crop / snip frame corners
                let r = 4.6f32;
                let s = 2.8f32;
                self.surface
                    .draw_line(cx - r, cy - r, cx - r + s, cy - r, 1.3, col);
                self.surface
                    .draw_line(cx - r, cy - r, cx - r, cy - r + s, 1.3, col);
                self.surface
                    .draw_line(cx + r, cy - r, cx + r - s, cy - r, 1.3, col);
                self.surface
                    .draw_line(cx + r, cy - r, cx + r, cy - r + s, 1.3, col);
                self.surface
                    .draw_line(cx - r, cy + r, cx - r + s, cy + r, 1.3, col);
                self.surface
                    .draw_line(cx - r, cy + r, cx - r, cy + r - s, 1.3, col);
                self.surface
                    .draw_line(cx + r, cy + r, cx + r - s, cy + r, 1.3, col);
                self.surface
                    .draw_line(cx + r, cy + r, cx + r, cy + r - s, 1.3, col);
            }
            QuickToolGlyph::TextExtract => {
                // Scan-Text OCR: brackets + 2 text lines
                let r = 4.5f32;
                self.surface
                    .draw_line(cx - r, cy - r, cx - r, cy + r, 1.25, col);
                self.surface
                    .draw_line(cx - r, cy - r, cx - r + 2.2, cy - r, 1.25, col);
                self.surface
                    .draw_line(cx - r, cy + r, cx - r + 2.2, cy + r, 1.25, col);
                self.surface
                    .draw_line(cx + r, cy - r, cx + r, cy + r, 1.25, col);
                self.surface
                    .draw_line(cx + r, cy - r, cx + r - 2.2, cy - r, 1.25, col);
                self.surface
                    .draw_line(cx + r, cy + r, cx + r - 2.2, cy + r, 1.25, col);
                self.surface
                    .draw_line(cx - 2.2, cy - 1.4, cx + 2.2, cy - 1.4, 1.2, col);
                self.surface
                    .draw_line(cx - 2.2, cy + 1.4, cx + 1.4, cy + 1.4, 1.2, col);
            }
        }
    }

    fn draw_moon_glyph(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        // Crescent moon via two arcs + tiny star dot
        self.surface.draw_arc(cx, cy, 5.2, 50.0, 235.0, 1.4, col);
        self.surface
            .draw_arc(cx + 2.3, cy - 1.6, 3.8, 72.0, 165.0, 1.2, col);
        self.surface.fill_ellipse(cx + 3.2, cy - 3.6, 0.9, 0.9, col);
    }

    fn draw_music_note_squircle(&self, rect: D2D_RECT_F, radius: f32, is_liquid: bool) {
        fill_rounded_rect_v_gradient(
            &self.surface,
            rect,
            radius,
            (0.42, 0.45, 0.96, 0.96),
            (0.88, 0.34, 0.68, 0.96),
        );
        let rim = if is_liquid {
            (1.0, 1.0, 1.0, 0.28)
        } else {
            (1.0, 1.0, 1.0, 0.16)
        };
        self.surface.stroke_rounded_rect(rect, radius, 0.8, rim);

        let cx = (rect.left + rect.right) * 0.5;
        let cy = (rect.top + rect.bottom) * 0.5;
        let note_col = (1.0, 1.0, 1.0, 0.98);
        // Crisp eighth-note pair
        self.surface.fill_ellipse(cx - 2.6, cy + 3.2, 2.2, 1.7, note_col);
        self.surface.fill_ellipse(cx + 2.8, cy + 2.2, 2.2, 1.7, note_col);
        self.surface
            .draw_line(cx - 0.8, cy + 3.0, cx - 0.8, cy - 4.0, 1.4, note_col);
        self.surface
            .draw_line(cx + 4.6, cy + 2.0, cx + 4.6, cy - 5.0, 1.4, note_col);
        self.surface
            .draw_line(cx - 1.2, cy - 3.8, cx + 5.0, cy - 5.0, 1.9, note_col);
    }

    fn draw_media_transport_glyph(
        &self,
        cx: f32,
        cy: f32,
        kind: MediaTransportGlyph,
        is_playing: bool,
        col: (f32, f32, f32, f32),
    ) {
        match kind {
            MediaTransportGlyph::Previous => {
                self.surface
                    .fill_rounded_rect(rect_f(cx - 4.4, cy - 4.0, 1.5, 8.0), 0.7, col);
                self.surface.fill_triangle(
                    (cx - 2.4, cy),
                    (cx + 3.8, cy - 4.0),
                    (cx + 3.8, cy + 4.0),
                    col,
                );
            }
            MediaTransportGlyph::PlayPause => {
                if is_playing {
                    self.surface
                        .fill_rounded_rect(rect_f(cx - 3.4, cy - 4.2, 2.2, 8.4), 0.8, col);
                    self.surface
                        .fill_rounded_rect(rect_f(cx + 1.2, cy - 4.2, 2.2, 8.4), 0.8, col);
                } else {
                    self.surface.fill_triangle(
                        (cx - 2.6, cy - 4.4),
                        (cx + 4.4, cy),
                        (cx - 2.6, cy + 4.4),
                        col,
                    );
                }
            }
            MediaTransportGlyph::Next => {
                self.surface.fill_triangle(
                    (cx - 3.8, cy - 4.0),
                    (cx + 2.4, cy),
                    (cx - 3.8, cy + 4.0),
                    col,
                );
                self.surface
                    .fill_rounded_rect(rect_f(cx + 2.9, cy - 4.0, 1.5, 8.0), 0.7, col);
            }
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

    fn draw_weather_glyph(&self, cx: f32, cy: f32, scale: f32, kind: WeatherKind, alpha: f32) {
        let s = scale;
        let sun_gold = (1.0, 0.78, 0.20, alpha);
        let moon_gold = (1.0, 0.84, 0.38, alpha);
        let moon_halo = (0.36, 0.48, 0.95, 0.34 * alpha);
        let cloud_light = (0.98, 0.99, 1.0, 0.98 * alpha);
        let cloud_sky_shadow = (0.76, 0.87, 0.99, 0.95 * alpha);
        let cloud_slate = (0.70, 0.80, 0.95, 0.95 * alpha);
        let cloud_depth = (0.62, 0.74, 0.92, 0.90 * alpha);
        let cloud_storm = (0.48, 0.56, 0.72, 0.94 * alpha);
        let rain_blue = (0.28, 0.72, 1.0, 0.98 * alpha);

        match kind {
            WeatherKind::ClearDay => {
                self.surface.fill_ellipse(
                    cx,
                    cy,
                    10.2 * s,
                    10.2 * s,
                    (1.0, 0.74, 0.16, 0.32 * alpha),
                );
                self.surface.fill_ellipse(cx, cy, 5.4 * s, 5.4 * s, sun_gold);
                self.surface.fill_ellipse(
                    cx - 0.8 * s,
                    cy - 0.8 * s,
                    2.6 * s,
                    2.6 * s,
                    (1.0, 0.90, 0.48, 0.86 * alpha),
                );
                for i in 0..8 {
                    let a = (i as f32 * 45.0).to_radians();
                    let r0 = 7.0 * s;
                    let r1 = 9.6 * s;
                    self.surface.draw_line(
                        cx + r0 * a.cos(),
                        cy + r0 * a.sin(),
                        cx + r1 * a.cos(),
                        cy + r1 * a.sin(),
                        (1.35 * s).max(1.0),
                        (1.0, 0.82, 0.28, 0.96 * alpha),
                    );
                }
            }
            WeatherKind::ClearNight => {
                self.surface
                    .fill_ellipse(cx, cy, 9.2 * s, 9.2 * s, moon_halo);
                self.surface.draw_arc(
                    cx,
                    cy,
                    5.6 * s,
                    32.0,
                    224.0,
                    (3.8 * s).max(2.0),
                    (1.0, 0.82, 0.32, 0.26 * alpha),
                );
                self.surface
                    .draw_arc(cx, cy, 5.6 * s, 36.0, 216.0, (2.3 * s).max(1.4), moon_gold);
                self.surface.fill_ellipse(
                    cx + 6.0 * s,
                    cy - 4.8 * s,
                    1.2 * s,
                    1.2 * s,
                    (1.0, 0.88, 0.45, 0.96 * alpha),
                );
                self.surface.fill_ellipse(
                    cx - 5.6 * s,
                    cy - 4.2 * s,
                    0.8 * s,
                    0.8 * s,
                    (0.85, 0.92, 1.0, 0.78 * alpha),
                );
            }
            WeatherKind::PartlyCloudyDay => {
                let sx = cx + 4.0 * s;
                let sy = cy - 3.4 * s;
                self.surface.fill_ellipse(
                    sx,
                    sy,
                    7.2 * s,
                    7.2 * s,
                    (1.0, 0.74, 0.16, 0.26 * alpha),
                );
                self.surface.fill_ellipse(sx, sy, 4.5 * s, 4.5 * s, sun_gold);
                self.draw_cloud_shape(cx - 1.1 * s, cy + 2.4 * s, s * 0.92, cloud_sky_shadow);
                self.draw_cloud_shape(cx - 1.2 * s, cy + 1.8 * s, s * 0.90, cloud_light);
            }
            WeatherKind::PartlyCloudyNight => {
                let mx = cx + 3.8 * s;
                let my = cy - 3.6 * s;
                self.surface
                    .fill_ellipse(mx, my, 6.4 * s, 6.4 * s, moon_halo);
                self.surface.draw_arc(
                    mx,
                    my,
                    4.0 * s,
                    38.0,
                    212.0,
                    (1.9 * s).max(1.2),
                    moon_gold,
                );
                self.surface.fill_ellipse(
                    mx + 4.8 * s,
                    my - 3.4 * s,
                    0.9 * s,
                    0.9 * s,
                    (1.0, 0.88, 0.45, 0.92 * alpha),
                );
                self.draw_cloud_shape(cx - 1.2 * s, cy + 2.0 * s, s * 0.92, cloud_sky_shadow);
            }
            WeatherKind::Cloudy => {
                self.draw_cloud_shape(cx + 2.2 * s, cy - 2.0 * s, s * 0.82, cloud_depth);
                self.draw_cloud_shape(cx - 1.0 * s, cy + 1.4 * s, s * 0.94, cloud_light);
            }
            WeatherKind::Fog => {
                self.draw_cloud_shape(cx, cy - 2.2 * s, s * 0.86, cloud_depth);
                let mist = (0.76, 0.85, 0.98, 0.78 * alpha);
                self.surface.fill_rounded_rect(
                    rect_f(cx - 7.0 * s, cy + 4.0 * s, 13.5 * s, 1.5 * s),
                    0.75 * s,
                    mist,
                );
                self.surface.fill_rounded_rect(
                    rect_f(cx - 5.0 * s, cy + 6.8 * s, 11.5 * s, 1.5 * s),
                    0.75 * s,
                    (0.76, 0.85, 0.98, 0.56 * alpha),
                );
            }
            WeatherKind::Drizzle | WeatherKind::Rain | WeatherKind::Showers => {
                self.draw_cloud_shape(cx, cy - 2.4 * s, s * 0.90, cloud_slate);
                let drop_len = if matches!(kind, WeatherKind::Drizzle) {
                    3.0 * s
                } else {
                    4.5 * s
                };
                let stroke = (1.4 * s).max(1.0);
                for dx in [-4.2 * s, 0.2 * s, 4.4 * s] {
                    self.surface.draw_line(
                        cx + dx,
                        cy + 3.6 * s,
                        cx + dx - 1.3 * s,
                        cy + 3.6 * s + drop_len,
                        stroke,
                        rain_blue,
                    );
                }
            }
            WeatherKind::Snow => {
                self.draw_cloud_shape(cx, cy - 2.4 * s, s * 0.90, (0.80, 0.90, 1.0, 0.96 * alpha));
                let snow = (0.52, 0.90, 1.0, 0.98 * alpha);
                let r = (1.3 * s).max(1.0);
                for (dx, dy) in [(-4.4, 5.0), (-0.6, 6.8), (3.0, 4.8)] {
                    self.surface
                        .fill_ellipse(cx + dx * s, cy + dy * s, r, r, snow);
                }
            }
            WeatherKind::Thunderstorm => {
                self.draw_cloud_shape(cx, cy - 2.8 * s, s * 0.90, cloud_storm);
                let bolt = (1.0, 0.82, 0.22, alpha);
                self.surface.fill_triangle(
                    (cx + 0.8 * s, cy + 1.8 * s),
                    (cx - 2.4 * s, cy + 6.0 * s),
                    (cx + 0.6 * s, cy + 6.0 * s),
                    bolt,
                );
                self.surface.fill_triangle(
                    (cx - 0.4 * s, cy + 5.2 * s),
                    (cx + 2.6 * s, cy + 5.2 * s),
                    (cx - 1.0 * s, cy + 9.8 * s),
                    bolt,
                );
                self.surface.draw_line(
                    cx - 4.4 * s,
                    cy + 3.8 * s,
                    cx - 5.5 * s,
                    cy + 7.2 * s,
                    (1.25 * s).max(1.0),
                    rain_blue,
                );
            }
        }
    }

    fn is_hovered(&self, r: D2D_RECT_F) -> bool {
        if self.is_dragging() {
            return false;
        }
        self.mouse_pos
            .map(|(x, y)| point_in_rect(x, y, r))
            .unwrap_or(false)
    }
}

fn stat_value_color(pct: u32, is_liquid: bool) -> (f32, f32, f32, f32) {
    if pct >= 85 {
        (0.96, 0.40, 0.38, 1.0)
    } else if pct >= 70 {
        (0.96, 0.76, 0.30, 1.0)
    } else if is_liquid {
        (1.0, 1.0, 1.0, 1.0)
    } else {
        (0.95, 0.96, 0.98, 0.96)
    }
}

fn weather_pill_tint(kind: WeatherKind) -> (f32, f32, f32) {
    match kind {
        WeatherKind::ClearDay | WeatherKind::PartlyCloudyDay => (1.0, 0.78, 0.24),
        WeatherKind::ClearNight | WeatherKind::PartlyCloudyNight => (0.36, 0.48, 0.95),
        WeatherKind::Drizzle
        | WeatherKind::Rain
        | WeatherKind::Showers
        | WeatherKind::Snow
        | WeatherKind::Thunderstorm => (0.28, 0.70, 1.0),
        WeatherKind::Cloudy | WeatherKind::Fog => (0.62, 0.76, 0.96),
    }
}

fn ai_quota_ring_color(pct: Option<u8>) -> (f32, f32, f32, f32) {
    match pct {
        Some(p) if p >= 40 => (0.24, 0.86, 0.58, 0.98),
        Some(p) if p >= 15 => (0.98, 0.72, 0.24, 0.98),
        Some(_) => (0.96, 0.38, 0.42, 0.98),
        None => (0.65, 0.72, 0.85, 0.48),
    }
}

fn ai_provider_short_label(provider: Option<AiProvider>, fallback: &str) -> &str {
    match provider {
        Some(AiProvider::Claude) => "Claude",
        Some(AiProvider::Codex) => "GPT",
        None => {
            if fallback.trim().is_empty() {
                "AI"
            } else {
                fallback
            }
        }
    }
}

fn battery_status_color(has_battery: bool, pct: u8) -> (f32, f32, f32, f32) {
    if !has_battery {
        (0.36, 0.76, 1.0, 0.98)
    } else if pct >= 40 {
        (0.22, 0.86, 0.56, 0.98)
    } else if pct >= 15 {
        (0.98, 0.74, 0.24, 0.98)
    } else {
        (0.96, 0.38, 0.42, 0.98)
    }
}

fn quick_tool_color(kind: QuickToolGlyph) -> (f32, f32, f32, f32) {
    match kind {
        QuickToolGlyph::ColorPicker => (0.28, 0.76, 1.0, 0.98),
        QuickToolGlyph::RegionSnip => (0.98, 0.58, 0.26, 0.98),
        QuickToolGlyph::TextExtract => (0.24, 0.86, 0.60, 0.98),
    }
}

const MAX_CUSTOM_ICON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CUSTOM_ICON_SRC_DIM: u32 = 4096;
const MAX_CUSTOM_ICON_OUT_DIM: u32 = 64;
const MAX_CUSTOM_ICO_DIM: u32 = 256;

struct CustomIconCache<T> {
    entries: HashMap<String, T>,
}

impl<T> Default for CustomIconCache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<T> CustomIconCache<T> {
    fn set(&mut self, path: &str, value: Option<T>) {
        let key = path.trim();
        if key.is_empty() {
            return;
        }
        match value {
            Some(v) => {
                self.entries.insert(key.to_string(), v);
            }
            None => {
                self.entries.remove(key);
            }
        }
    }

    fn invalidate(&mut self, path: &str) {
        let key = path.trim();
        if !key.is_empty() {
            self.entries.remove(key);
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    fn get(&self, path: &str) -> Option<&T> {
        let key = path.trim();
        if key.is_empty() {
            None
        } else {
            self.entries.get(key)
        }
    }

    fn contains(&self, path: &str) -> bool {
        let key = path.trim();
        !key.is_empty() && self.entries.contains_key(key)
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn retain_active(&mut self, active: &HashSet<&str>) {
        self.entries.retain(|k, _| active.contains(k.as_str()));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomIconKind {
    Ico,
    Raster,
}

fn classify_custom_icon_ext(path: &Path) -> Option<CustomIconKind> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("ico") {
        Some(CustomIconKind::Ico)
    } else if ext.eq_ignore_ascii_case("png")
        || ext.eq_ignore_ascii_case("jpg")
        || ext.eq_ignore_ascii_case("jpeg")
        || ext.eq_ignore_ascii_case("bmp")
    {
        Some(CustomIconKind::Raster)
    } else {
        None
    }
}

fn is_valid_ico_header(bytes: &[u8]) -> bool {
    bytes.len() >= 6
        && bytes[0] == 0
        && bytes[1] == 0
        && bytes[2] == 1
        && bytes[3] == 0
        && u16::from_le_bytes([bytes[4], bytes[5]]) > 0
}

fn is_valid_raw_icon(raw: &RawIcon, max_dim: u32) -> bool {
    if raw.width == 0 || raw.height == 0 || raw.width > max_dim || raw.height > max_dim {
        return false;
    }
    let expected = (raw.width as usize)
        .checked_mul(raw.height as usize)
        .and_then(|px| px.checked_mul(4));
    expected == Some(raw.bgra.len())
}

fn fit_icon_dimensions(src_w: u32, src_h: u32, max_dim: u32) -> (u32, u32) {
    let max_dim = max_dim.max(1);
    if src_w <= max_dim && src_h <= max_dim {
        return (src_w.max(1), src_h.max(1));
    }
    if src_w >= src_h {
        let dst_w = max_dim;
        let dst_h = ((u64::from(src_h) * u64::from(max_dim) + u64::from(src_w) / 2)
            / u64::from(src_w))
        .clamp(1, u64::from(max_dim)) as u32;
        (dst_w, dst_h)
    } else {
        let dst_h = max_dim;
        let dst_w = ((u64::from(src_w) * u64::from(max_dim) + u64::from(src_h) / 2)
            / u64::from(src_h))
        .clamp(1, u64::from(max_dim)) as u32;
        (dst_w, dst_h)
    }
}

struct ComStaGuard(bool);

impl ComStaGuard {
    fn init() -> Option<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Some(Self(true))
        } else if hr == RPC_E_CHANGED_MODE {
            Some(Self(false))
        } else {
            None
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn read_bounded_icon_bytes(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CUSTOM_ICON_BYTES {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::with_capacity(meta.len().min(MAX_CUSTOM_ICON_BYTES) as usize);
    file.take(MAX_CUSTOM_ICON_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_CUSTOM_ICON_BYTES {
        return None;
    }
    Some(bytes)
}

fn decode_wic_bytes(bytes: &[u8]) -> Option<RawIcon> {
    let _com = ComStaGuard::init()?;
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut src_w = 0u32;
        let mut src_h = 0u32;
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0
            || src_h == 0
            || src_w > MAX_CUSTOM_ICON_SRC_DIM
            || src_h > MAX_CUSTOM_ICON_SRC_DIM
        {
            return None;
        }

        let (dst_w, dst_h) = fit_icon_dimensions(src_w, src_h, MAX_CUSTOM_ICON_OUT_DIM);
        let converter = wic.CreateFormatConverter().ok()?;
        if dst_w != src_w || dst_h != src_h {
            let scaler = wic.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&frame, dst_w, dst_h, WICBitmapInterpolationModeFant)
                .ok()?;
            converter
                .Initialize(
                    &scaler,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
        } else {
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
        }

        let stride = dst_w.checked_mul(4)?;
        let buf_len = (stride as usize).checked_mul(dst_h as usize)?;
        let mut bgra = vec![0u8; buf_len];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut bgra)
            .ok()?;

        Some(RawIcon {
            width: dst_w,
            height: dst_h,
            bgra,
        })
    }
}

/// Validates and decodes a custom stack icon on a background thread into premultiplied BGRA pixels.
/// Only `.ico`, `.png`, `.jpg`, `.jpeg`, and `.bmp` regular files up to 4 MiB are accepted.
pub fn decode_custom_stack_icon(path: &Path) -> Option<RawIcon> {
    let kind = classify_custom_icon_ext(path)?;
    let bytes = read_bounded_icon_bytes(path)?;
    match kind {
        CustomIconKind::Ico => {
            if !is_valid_ico_header(&bytes) {
                return None;
            }
            let _com = ComStaGuard::init()?;
            if let Some(path_str) = path.to_str() {
                if let Some(raw) = extract_icon(path_str, MAX_CUSTOM_ICON_OUT_DIM as i32) {
                    if is_valid_raw_icon(&raw, MAX_CUSTOM_ICO_DIM) {
                        return Some(raw);
                    }
                }
            }
            decode_wic_bytes(&bytes)
        }
        CustomIconKind::Raster => decode_wic_bytes(&bytes),
    }
}

fn fill_rounded_rect_v_gradient(
    surface: &CompositionSurface,
    rect: D2D_RECT_F,
    radius: f32,
    top_rgba: (f32, f32, f32, f32),
    bot_rgba: (f32, f32, f32, f32),
) {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: D2D1_COLOR_F {
                r: top_rgba.0,
                g: top_rgba.1,
                b: top_rgba.2,
                a: top_rgba.3,
            },
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: D2D1_COLOR_F {
                r: bot_rgba.0,
                g: bot_rgba.1,
                b: bot_rgba.2,
                a: bot_rgba.3,
            },
        },
    ];
    let cx = (rect.left + rect.right) * 0.5;
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F { x: cx, y: rect.top },
        endPoint: D2D_POINT_2F {
            x: cx,
            y: rect.bottom,
        },
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(collection) = surface.dc.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
        ) {
            if let Ok(brush) = surface
                .dc
                .CreateLinearGradientBrush(&props, None, &collection)
            {
                surface.dc.FillRoundedRectangle(&rr, &brush);
                return;
            }
        }
    }
    surface.fill_rounded_rect(
        rect,
        radius,
        (
            (top_rgba.0 + bot_rgba.0) * 0.5,
            (top_rgba.1 + bot_rgba.1) * 0.5,
            (top_rgba.2 + bot_rgba.2) * 0.5,
            (top_rgba.3 + bot_rgba.3) * 0.5,
        ),
    );
}

fn stroke_rounded_rect_top_left_specular(
    surface: &CompositionSurface,
    rect: D2D_RECT_F,
    radius: f32,
    width: f32,
    top_left_a: f32,
    bot_right_a: f32,
) {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: top_left_a,
            },
        },
        D2D1_GRADIENT_STOP {
            position: 0.55,
            color: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: (top_left_a + bot_right_a) * 0.45,
            },
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: bot_right_a,
            },
        },
    ];
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F {
            x: rect.left,
            y: rect.top,
        },
        endPoint: D2D_POINT_2F {
            x: rect.right,
            y: rect.bottom,
        },
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(collection) = surface.dc.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
        ) {
            if let Ok(brush) = surface
                .dc
                .CreateLinearGradientBrush(&props, None, &collection)
            {
                surface.dc.DrawRoundedRectangle(&rr, &brush, width, None);
                return;
            }
        }
    }
    surface.stroke_rounded_rect(rect, radius, width, (1.0, 1.0, 1.0, top_left_a));
}

/// Renders a vibrant glossy color-coded squircle with vertical linear gradient,
/// upper-half specular sheen, and crisp 1px top-left specular rim.
/// Shared by Dock Stacks, `StackPopup` header badge, and Settings stack pills.
pub fn draw_glossy_stack_squircle(
    surface: &CompositionSurface,
    rect: D2D_RECT_F,
    radius: f32,
    top_rgb: (f32, f32, f32),
    bot_rgb: (f32, f32, f32),
    alpha: f32,
    hovered: bool,
) {
    let lift = if hovered { 0.06 } else { 0.0 };
    let t_rgb = (
        (top_rgb.0 + (1.0 - top_rgb.0) * lift).min(1.0),
        (top_rgb.1 + (1.0 - top_rgb.1) * lift).min(1.0),
        (top_rgb.2 + (1.0 - top_rgb.2) * lift).min(1.0),
    );
    let b_rgb = (
        (bot_rgb.0 + (1.0 - bot_rgb.0) * (lift * 0.65)).min(1.0),
        (bot_rgb.1 + (1.0 - bot_rgb.1) * (lift * 0.65)).min(1.0),
        (bot_rgb.2 + (1.0 - bot_rgb.2) * (lift * 0.65)).min(1.0),
    );

    // 1. Vibrant vertical linear gradient body
    fill_rounded_rect_v_gradient(
        surface,
        rect,
        radius,
        (t_rgb.0, t_rgb.1, t_rgb.2, alpha),
        (b_rgb.0, b_rgb.1, b_rgb.2, alpha),
    );

    // 2. Upper-half glossy specular highlight (rgba(255,255,255,0.28 -> 0.0))
    let w = (rect.right - rect.left).max(0.0);
    let h = (rect.bottom - rect.top).max(0.0);
    if w >= 6.0 && h >= 6.0 {
        let sheen_a = (if hovered { 0.34 } else { 0.28 }) * alpha;
        let sheen_r = rect_f(rect.left, rect.top, w, h * 0.52);
        if surface.push_rounded_clip(rect, radius) {
            fill_rounded_rect_v_gradient(
                surface,
                sheen_r,
                0.0,
                (1.0, 1.0, 1.0, sheen_a),
                (1.0, 1.0, 1.0, 0.0),
            );
            surface.pop_rounded_clip();
        }
    }

    // 3. Crisp 1px bright top-left specular rim
    let inset = rect_f(
        rect.left + 0.5,
        rect.top + 0.5,
        (w - 1.0).max(1.0),
        (h - 1.0).max(1.0),
    );
    let rim_r = (radius - 0.5).max(1.2);
    let rim_w = if w < 18.0 { 0.85 } else { 1.0 };
    stroke_rounded_rect_top_left_specular(
        surface,
        inset,
        rim_r,
        rim_w,
        (if hovered { 0.52 } else { 0.38 }) * alpha,
        (if hovered { 0.22 } else { 0.14 }) * alpha,
    );
}

/// Renders a crisp monochrome vector glyph for any `StackIcon` centered at `(cx, cy)`.
/// Shared by Dock Stacks, `StackPopup` header icon badge, and Settings stack rows.
pub fn draw_stack_glyph_preview(
    surface: &CompositionSurface,
    icon: StackIcon,
    cx: f32,
    cy: f32,
    size: f32,
    col: (f32, f32, f32, f32),
) {
    let s = size.clamp(8.0, 64.0);
    let u = s * 0.5;
    let sw = (s * 0.105).clamp(1.15, 2.2);
    let soft = (col.0, col.1, col.2, col.3 * 0.18);
    let mid = (col.0, col.1, col.2, col.3 * 0.74);

    match icon {
        StackIcon::Folder | StackIcon::Auto => {
            let tab_r = (s * 0.09).clamp(1.2, 2.8);
            surface.fill_rounded_rect(
                rect_f(cx - u * 0.90, cy - u * 0.68, u * 0.80, u * 0.38),
                tab_r,
                (col.0 * 0.84, col.1 * 0.86, col.2 * 0.90, col.3 * 0.92),
            );
            let pocket_r = (s * 0.13).clamp(1.6, 4.0);
            surface.fill_rounded_rect(
                rect_f(cx - u * 0.90, cy - u * 0.36, u * 1.80, u * 1.08),
                pocket_r,
                col,
            );
            surface.draw_line(
                cx - u * 0.72,
                cy - u * 0.24,
                cx + u * 0.72,
                cy - u * 0.24,
                (sw * 0.62).max(0.8),
                (1.0, 1.0, 1.0, col.3 * 0.44),
            );
        }
        StackIcon::Downloads => {
            let arrow_sw = sw * 1.12;
            // Downward arrow shaft + chevron head
            surface.draw_line(cx, cy - u * 0.82, cx, cy + u * 0.28, arrow_sw, col);
            surface.draw_line(cx - u * 0.46, cy - u * 0.12, cx, cy + u * 0.32, arrow_sw, col);
            surface.draw_line(cx + u * 0.46, cy - u * 0.12, cx, cy + u * 0.32, arrow_sw, col);
            // Crisp U-shaped tray bracket
            let tray_sw = sw * 1.08;
            surface.draw_line(cx - u * 0.82, cy + u * 0.34, cx - u * 0.82, cy + u * 0.78, tray_sw, col);
            surface.draw_line(cx - u * 0.82, cy + u * 0.78, cx + u * 0.82, cy + u * 0.78, tray_sw, col);
            surface.draw_line(cx + u * 0.82, cy + u * 0.34, cx + u * 0.82, cy + u * 0.78, tray_sw, col);
        }
        StackIcon::Documents => {
            let page_r = (s * 0.08).clamp(1.0, 2.4);
            surface.fill_rounded_rect(
                rect_f(cx - u * 0.66, cy - u * 0.82, u * 1.32, u * 1.64),
                page_r,
                soft,
            );
            // Folded-corner page outline
            surface.draw_line(cx - u * 0.66, cy - u * 0.82, cx - u * 0.66, cy + u * 0.82, sw, col);
            surface.draw_line(cx - u * 0.66, cy + u * 0.82, cx + u * 0.66, cy + u * 0.82, sw, col);
            surface.draw_line(cx + u * 0.66, cy + u * 0.82, cx + u * 0.66, cy - u * 0.32, sw, col);
            surface.draw_line(cx - u * 0.66, cy - u * 0.82, cx + u * 0.16, cy - u * 0.82, sw, col);
            surface.draw_line(cx + u * 0.16, cy - u * 0.82, cx + u * 0.66, cy - u * 0.32, sw, col);
            // Inner dog-ear fold crease
            surface.draw_line(cx + u * 0.16, cy - u * 0.82, cx + u * 0.16, cy - u * 0.32, sw * 0.85, mid);
            surface.draw_line(cx + u * 0.16, cy - u * 0.32, cx + u * 0.66, cy - u * 0.32, sw * 0.85, mid);
            // Two interior text lines
            surface.draw_line(cx - u * 0.36, cy + u * 0.08, cx + u * 0.36, cy + u * 0.08, sw * 0.90, col);
            surface.draw_line(cx - u * 0.36, cy + u * 0.44, cx + u * 0.18, cy + u * 0.44, sw * 0.90, col);
        }
        StackIcon::Code => {
            let b_sw = sw * 1.10;
            // Left angle bracket `<`
            surface.draw_line(cx - u * 0.44, cy - u * 0.46, cx - u * 0.90, cy, b_sw, col);
            surface.draw_line(cx - u * 0.90, cy, cx - u * 0.44, cy + u * 0.46, b_sw, col);
            // Center slash `/`
            surface.draw_line(cx + u * 0.16, cy - u * 0.66, cx - u * 0.16, cy + u * 0.66, sw * 1.05, col);
            // Right angle bracket `>`
            surface.draw_line(cx + u * 0.44, cy - u * 0.46, cx + u * 0.90, cy, b_sw, col);
            surface.draw_line(cx + u * 0.90, cy, cx + u * 0.44, cy + u * 0.46, b_sw, col);
        }
        StackIcon::Pictures => {
            let frame = rect_f(cx - u * 0.86, cy - u * 0.70, u * 1.72, u * 1.40);
            let frame_r = (s * 0.15).clamp(1.8, 3.6);
            surface.fill_rounded_rect(frame, frame_r, soft);
            surface.stroke_rounded_rect(frame, frame_r, sw, col);
            let sun_r = (u * 0.17).max(1.2);
            surface.fill_ellipse(cx - u * 0.38, cy - u * 0.26, sun_r, sun_r, col);
            surface.fill_triangle(
                (cx - u * 0.70, cy + u * 0.56),
                (cx - u * 0.32, cy + u * 0.06),
                (cx - u * 0.04, cy + u * 0.56),
                mid,
            );
            surface.fill_triangle(
                (cx - u * 0.06, cy + u * 0.56),
                (cx + u * 0.28, cy - u * 0.16),
                (cx + u * 0.70, cy + u * 0.56),
                col,
            );
        }
        StackIcon::Music => {
            let rx = (u * 0.26).max(1.6);
            let ry = (u * 0.20).max(1.3);
            surface.fill_ellipse(cx - u * 0.46, cy + u * 0.54, rx, ry, col);
            surface.fill_ellipse(cx + u * 0.42, cy + u * 0.38, rx, ry, col);
            surface.draw_line(cx - u * 0.22, cy + u * 0.50, cx - u * 0.22, cy - u * 0.54, sw * 1.05, col);
            surface.draw_line(cx + u * 0.66, cy + u * 0.34, cx + u * 0.66, cy - u * 0.72, sw * 1.05, col);
            surface.draw_line(cx - u * 0.22, cy - u * 0.54, cx + u * 0.66, cy - u * 0.72, sw * 1.55, col);
        }
        StackIcon::Videos => {
            let frame = rect_f(cx - u * 0.86, cy - u * 0.68, u * 1.72, u * 1.36);
            let frame_r = (s * 0.18).clamp(2.0, 4.0);
            surface.fill_rounded_rect(frame, frame_r, soft);
            surface.stroke_rounded_rect(frame, frame_r, sw, col);
            surface.fill_triangle(
                (cx - u * 0.24, cy - u * 0.36),
                (cx - u * 0.24, cy + u * 0.36),
                (cx + u * 0.44, cy),
                col,
            );
        }
        StackIcon::Desktop => {
            let screen = rect_f(cx - u * 0.88, cy - u * 0.74, u * 1.76, u * 1.12);
            let screen_r = (s * 0.13).clamp(1.6, 3.2);
            surface.fill_rounded_rect(screen, screen_r, soft);
            surface.stroke_rounded_rect(screen, screen_r, sw, col);
            surface.draw_line(cx, cy + u * 0.38, cx, cy + u * 0.76, sw * 1.12, col);
            surface.draw_line(cx - u * 0.44, cy + u * 0.78, cx + u * 0.44, cy + u * 0.78, sw * 1.12, col);
        }
        StackIcon::Games => {
            let body = rect_f(cx - u * 0.90, cy - u * 0.46, u * 1.80, u * 0.96);
            let body_r = u * 0.44;
            surface.fill_rounded_rect(body, body_r, soft);
            surface.stroke_rounded_rect(body, body_r, sw, col);
            // Subtle shoulder bumpers
            surface.draw_line(cx - u * 0.54, cy - u * 0.62, cx - u * 0.26, cy - u * 0.62, sw * 0.85, mid);
            surface.draw_line(cx + u * 0.26, cy - u * 0.62, cx + u * 0.54, cy - u * 0.62, sw * 0.85, mid);
            // D-pad cross on left
            let dy = cy + u * 0.02;
            surface.draw_line(cx - u * 0.62, dy, cx - u * 0.22, dy, sw * 0.95, col);
            surface.draw_line(cx - u * 0.42, dy - u * 0.20, cx - u * 0.42, dy + u * 0.20, sw * 0.95, col);
            // Action button dots on right
            let dot_r = (u * 0.13).max(1.1);
            surface.fill_ellipse(cx + u * 0.48, cy - u * 0.10, dot_r, dot_r, col);
            surface.fill_ellipse(cx + u * 0.24, cy + u * 0.16, dot_r, dot_r, col);
        }
        StackIcon::Star => {
            let outer_r = u * 0.88;
            let inner_r = u * 0.38;
            surface.fill_ellipse(cx, cy, inner_r * 0.85, inner_r * 0.85, soft);
            let mut pts = [(0.0f32, 0.0f32); 10];
            for (i, pt) in pts.iter_mut().enumerate() {
                let angle = -std::f32::consts::FRAC_PI_2
                    + (i as f32) * (std::f32::consts::PI / 5.0);
                let r = if i % 2 == 0 { outer_r } else { inner_r };
                *pt = (cx + r * angle.cos(), cy + r * angle.sin());
            }
            for i in 0..10 {
                let (x0, y0) = pts[i];
                let (x1, y1) = pts[(i + 1) % 10];
                surface.draw_line(x0, y0, x1, y1, sw * 1.02, col);
            }
        }
    }
}

/// Computes an inward-facing tooltip rect guaranteed to stay inside the Dock host window bounds.
#[cfg(test)]
fn compute_tooltip_rect(
    pos: DockPosition,
    dock_rect: D2D_RECT_F,
    host_w: f32,
    host_h: f32,
    anchor_x: f32,
    anchor_y: f32,
    desired_w: f32,
) -> D2D_RECT_F {
    compute_tooltip_rect_with_clearance(
        pos, dock_rect, host_w, host_h, anchor_x, anchor_y, desired_w, 0.0,
    )
}

#[allow(clippy::too_many_arguments)]
fn compute_tooltip_rect_with_clearance(
    pos: DockPosition,
    dock_rect: D2D_RECT_F,
    host_w: f32,
    host_h: f32,
    anchor_x: f32,
    anchor_y: f32,
    desired_w: f32,
    extra_inward: f32,
) -> D2D_RECT_F {
    let tip_h = 24.0;
    let pad = extra_inward.max(0.0);
    match pos {
        DockPosition::Bottom => {
            let tip_w = desired_w.min((host_w - 8.0).max(48.0));
            let tip_x = (anchor_x - tip_w * 0.5).clamp(4.0, (host_w - tip_w - 4.0).max(4.0));
            let tip_y = (dock_rect.top - 34.0 - pad).max(2.0);
            rect_f(tip_x, tip_y, tip_w, tip_h)
        }
        DockPosition::Top => {
            let tip_w = desired_w.min((host_w - 8.0).max(48.0));
            let tip_x = (anchor_x - tip_w * 0.5).clamp(4.0, (host_w - tip_w - 4.0).max(4.0));
            let tip_y = (dock_rect.bottom + 10.0 + pad).min((host_h - tip_h - 2.0).max(2.0));
            rect_f(tip_x, tip_y, tip_w, tip_h)
        }
        DockPosition::Left => {
            let tip_x = (dock_rect.right + 10.0 + pad).min((host_w - 52.0).max(4.0));
            let max_w = (host_w - tip_x - 4.0).max(48.0);
            let tip_w = desired_w.min(max_w);
            let tip_y = (anchor_y - tip_h * 0.5).clamp(4.0, (host_h - tip_h - 4.0).max(4.0));
            rect_f(tip_x, tip_y, tip_w, tip_h)
        }
        DockPosition::Right => {
            let max_w = (dock_rect.left - 14.0 - pad).max(48.0);
            let tip_w = desired_w.min(max_w);
            let tip_x = (dock_rect.left - 10.0 - pad - tip_w).max(4.0);
            let tip_y = (anchor_y - tip_h * 0.5).clamp(4.0, (host_h - tip_h - 4.0).max(4.0));
            rect_f(tip_x, tip_y, tip_w, tip_h)
        }
    }
}

/// Computes the Liquid Glass droplet target `(center_x, center_y, width, height, accent_rgb)`
/// for a hovered Dock item on either horizontal (`Bottom`/`Top`) or vertical (`Left`/`Right`) docks.
fn droplet_target_for_zone(
    z: &HitZone,
    dock_thickness: f32,
    vertical: bool,
) -> (f32, f32, f32, f32, (f32, f32, f32)) {
    let cx = (z.visual_rect.left + z.visual_rect.right) * 0.5;
    let cy = (z.visual_rect.top + z.visual_rect.bottom) * 0.5;
    let raw_w = z.visual_rect.right - z.visual_rect.left;
    let raw_h = z.visual_rect.bottom - z.visual_rect.top;
    let max_cross = (dock_thickness - 4.0).max(28.0);
    let (w, h) = match z.action {
        DockAction::ToggleStartMenu
        | DockAction::ToggleSpotlight
        | DockAction::ToggleAudioPopup
        | DockAction::ToggleTrayPopup
        | DockAction::TriggerAppUpdate
        | DockAction::ToggleStack(_)
        | DockAction::OpenRecycleBin
        | DockAction::ToggleDndWidget => {
            if vertical {
                let d = raw_w.min(raw_h).clamp(28.0, 36.0).min(max_cross);
                (d, d)
            } else {
                let w = raw_w.clamp(30.0, 36.0);
                let h = raw_h.clamp(30.0, 36.0).min(w);
                (w, h)
            }
        }
        DockAction::ToggleStatsPopup | DockAction::ToggleClockPopup => {
            if vertical {
                (raw_w.clamp(28.0, max_cross), raw_h.clamp(28.0, 60.0))
            } else {
                (raw_w.clamp(28.0, 150.0), raw_h.clamp(28.0, max_cross))
            }
        }
        DockAction::ActivateApp(_) | DockAction::AdjustVolume(_) => {
            if vertical {
                (raw_w.clamp(28.0, max_cross), raw_h.clamp(10.0, 56.0))
            } else {
                (raw_w.clamp(10.0, 150.0), raw_h.clamp(28.0, max_cross))
            }
        }
        DockAction::MediaPrevious
        | DockAction::MediaTogglePlayPause
        | DockAction::MediaNext => {
            let d = raw_w.min(raw_h).clamp(18.0, 32.0).min(max_cross);
            (d, d)
        }
        DockAction::ToggleTimerWidget
        | DockAction::StartColorPicker
        | DockAction::StartRegionSnip
        | DockAction::StartTextExtract => {
            let d = if vertical {
                raw_w.min(raw_h).clamp(24.0, 32.0).min(max_cross)
            } else {
                raw_w.min(raw_h).clamp(18.0, 20.0).min(max_cross)
            };
            (d, d)
        }
        DockAction::OpenWeatherWidget
        | DockAction::OpenStockWidget
        | DockAction::OpenAiWidget
        | DockAction::OpenTimerWidget
        | DockAction::OpenShelfWidget
        | DockAction::CycleAwakeWidget => {
            if vertical {
                (raw_w.clamp(28.0, max_cross), raw_h.clamp(28.0, 36.0))
            } else {
                (raw_w.clamp(28.0, 96.0), raw_h.clamp(28.0, max_cross))
            }
        }
        DockAction::OpenMediaWidget => {
            (raw_w.clamp(28.0, 130.0), raw_h.clamp(28.0, max_cross))
        }
    };
    (cx, cy, w, h, z.accent)
}

/// Extracts the dominant vibrant RGB accent color from a premultiplied BGRA app icon
/// using hue-bucketed chromatic weighting so warm/vivid brand colors glow cleanly on glass.
fn extract_dominant_accent(raw: &RawIcon) -> (f32, f32, f32) {
    let w = raw.width as usize;
    let h = raw.height as usize;
    if w == 0 || h == 0 || raw.bgra.len() < w.saturating_mul(h).saturating_mul(4) {
        return DEFAULT_PLATINUM_ACCENT;
    }

    // 12 hue buckets (30° each) prevent opposite colors from cancelling into grey
    let mut bucket_w = [0.0f32; 12];
    let mut bucket_r = [0.0f32; 12];
    let mut bucket_g = [0.0f32; 12];
    let mut bucket_b = [0.0f32; 12];

    let step = if w >= 32 { 2 } else { 1 };
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let idx = (y * w + x) * 4;
            let a_u8 = raw.bgra[idx + 3];
            if a_u8 >= 48 {
                let a = a_u8 as f32 / 255.0;
                let b = (raw.bgra[idx] as f32 / 255.0 / a).clamp(0.0, 1.0);
                let g = (raw.bgra[idx + 1] as f32 / 255.0 / a).clamp(0.0, 1.0);
                let r = (raw.bgra[idx + 2] as f32 / 255.0 / a).clamp(0.0, 1.0);

                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                let delta = max_c - min_c;
                let sat = if max_c > 1e-4 { delta / max_c } else { 0.0 };

                if sat > 0.18 && max_c > 0.14 {
                    let hue = if delta <= 1e-4 {
                        0.0
                    } else if (max_c - r).abs() < 1e-5 {
                        ((g - b) / delta).rem_euclid(6.0) * 60.0
                    } else if (max_c - g).abs() < 1e-5 {
                        (((b - r) / delta) + 2.0) * 60.0
                    } else {
                        (((r - g) / delta) + 4.0) * 60.0
                    };
                    let bin = ((hue / 30.0).floor() as usize).min(11);
                    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    let lum_w = (1.0 - (lum - 0.52).abs() * 1.1).clamp(0.25, 1.0);
                    let weight = a * sat * sat * lum_w;
                    bucket_w[bin] += weight;
                    bucket_r[bin] += r * weight;
                    bucket_g[bin] += g * weight;
                    bucket_b[bin] += b * weight;
                }
            }
            x += step;
        }
        y += step;
    }

    let mut best_bin = 0usize;
    let mut best_w = 0.0f32;
    for (i, &weight) in bucket_w.iter().enumerate() {
        if weight > best_w {
            best_w = weight;
            best_bin = i;
        }
    }

    if best_w <= 0.15 {
        return DEFAULT_PLATINUM_ACCENT;
    }

    let r = (bucket_r[best_bin] / best_w).clamp(0.0, 1.0);
    let g = (bucket_g[best_bin] / best_w).clamp(0.0, 1.0);
    let b = (bucket_b[best_bin] / best_w).clamp(0.0, 1.0);

    // Gently lift dark saturated colors so they read clearly as luminous glass rim light
    let peak = r.max(g).max(b).max(0.001);
    let lift = if peak < 0.88 { 0.88 / peak } else { 1.0 };
    (
        (r * lift).clamp(0.0, 1.0),
        (g * lift).clamp(0.0, 1.0),
        (b * lift).clamp(0.0, 1.0),
    )
}

fn any_maximized_app_on_monitor(items: &[DockAppItem], bounds: RECT) -> bool {
    let target_hmon = unsafe { MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL) };
    if target_hmon.0.is_null() {
        return false;
    }
    let mon_w = (bounds.right - bounds.left).max(1);
    let mon_h = (bounds.bottom - bounds.top).max(1);
    for item in items {
        for &hwnd in &item.hwnds {
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                    continue;
                }
                if MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) != target_hmon {
                    continue;
                }
                if IsZoomed(hwnd).as_bool() {
                    return true;
                }
                let mut r = RECT::default();
                let got_dwm = DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    &mut r as *mut _ as *mut _,
                    std::mem::size_of::<RECT>() as u32,
                )
                .is_ok();
                if !got_dwm && GetWindowRect(hwnd, &mut r).is_err() {
                    continue;
                }
                let win_w = r.right - r.left;
                let win_h = r.bottom - r.top;
                if win_w * 100 >= mon_w * 96 && win_h * 100 >= mon_h * 92 {
                    return true;
                }
            }
        }
    }
    false
}

fn format_dock_weather_tooltip(weather: &WeatherSnapshot, use_fahrenheit: bool) -> String {
    format!(
        "{} · {} · {}",
        weather.city,
        format_temp(weather.temp_c, use_fahrenheit),
        weather.condition
    )
}

fn format_dock_weather_hilo(high_c: f64, low_c: f64, use_fahrenheit: bool) -> String {
    format!(
        "{}/{}",
        format_temp(high_c, use_fahrenheit),
        format_temp(low_c, use_fahrenheit)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StackColor;

    #[test]
    fn drag_from_magnified_slot_does_not_jump_at_threshold_and_reorders_past_midpoint() {
        let slots = vec![
            ("pin:a".to_string(), 100.0),
            ("pin:b".to_string(), 146.0),
            ("pin:c".to_string(), 202.0), // magnified icon center
            ("pin:d".to_string(), 258.0),
        ];

        assert_eq!(compute_drag_target_index(209.0, &slots), Some(2));
        assert_eq!(compute_drag_target_index(195.0, &slots), Some(2));
        assert_eq!(compute_drag_target_index(229.0, &slots), Some(2));
        assert_eq!(compute_drag_target_index(231.0, &slots), Some(3));
        assert_eq!(compute_drag_target_index(175.0, &slots), Some(2));
        assert_eq!(compute_drag_target_index(173.0, &slots), Some(1));
    }

    fn dummy_item(id: &str) -> DockAppItem {
        DockAppItem {
            id: id.to_string(),
            name: id.to_string(),
            launch_target: String::new(),
            exe_path: String::new(),
            package_family: None,
            is_pinned: true,
            is_running: false,
            is_active: false,
            hwnds: Vec::new(),
            window_titles: Vec::new(),
            icon: None,
        }
    }

    #[test]
    fn mouse_move_without_left_button_cancels_stale_drag() {
        let items = vec![dummy_item("pin:a"), dummy_item("pin:b")];
        let hits = vec![
            HitZone {
                rect: rect_f(100.0, 20.0, 40.0, 40.0),
                visual_rect: rect_f(100.0, 20.0, 40.0, 40.0),
                action: DockAction::ActivateApp(0),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
            HitZone {
                rect: rect_f(140.0, 20.0, 40.0, 40.0),
                visual_rect: rect_f(140.0, 20.0, 40.0, 40.0),
                action: DockAction::ActivateApp(1),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
        ];
        let slots = vec![("pin:a".to_string(), 120.0), ("pin:b".to_string(), 160.0)];

        let mut ptr = DockPointerState::default();
        assert!(ptr.on_mouse_down(120.0, 40.0, false, &hits, &items));
        let (became_active, _) = ptr.on_mouse_move(130.0, 40.0, true, &items, &slots, 100.0, 40.0);
        assert!(became_active);
        assert!(ptr.is_dragging());

        let (_, reorder) = ptr.on_mouse_move(165.0, 40.0, false, &items, &slots, 100.0, 40.0);
        assert!(reorder.is_none());
        assert!(!ptr.is_dragging());
        assert!(!ptr.press_active);
    }

    #[test]
    fn vertical_drag_to_reorder_tracks_y_axis_and_reorders_past_midpoint() {
        let items = vec![dummy_item("pin:a"), dummy_item("pin:b"), dummy_item("pin:c")];
        let hits = vec![
            HitZone {
                rect: rect_f(0.0, 100.0, 60.0, 40.0),
                visual_rect: rect_f(8.0, 102.0, 48.0, 36.0),
                action: DockAction::ActivateApp(0),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
            HitZone {
                rect: rect_f(0.0, 140.0, 60.0, 40.0),
                visual_rect: rect_f(8.0, 142.0, 48.0, 36.0),
                action: DockAction::ActivateApp(1),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
            HitZone {
                rect: rect_f(0.0, 180.0, 60.0, 40.0),
                visual_rect: rect_f(8.0, 182.0, 48.0, 36.0),
                action: DockAction::ActivateApp(2),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
        ];
        let slots = vec![
            ("pin:a".to_string(), 120.0),
            ("pin:b".to_string(), 160.0),
            ("pin:c".to_string(), 200.0),
        ];

        let mut ptr = DockPointerState::default();
        assert!(ptr.on_mouse_down(24.0, 120.0, true, &hits, &items));
        // Small X jitter must NOT activate a vertical drag
        let (active_x, _) = ptr.on_mouse_move(44.0, 122.0, true, &items, &slots, 100.0, 40.0);
        assert!(!active_x);
        assert!(!ptr.is_dragging());

        // Moving >= 6px along Y activates vertical drag; past midpoint 140 reorders to index 1
        let (active_y, reorder) = ptr.on_mouse_move(24.0, 152.0, true, &items, &slots, 100.0, 40.0);
        assert!(active_y);
        assert!(ptr.is_dragging());
        assert_eq!(reorder, Some(("pin:a".to_string(), 1)));
    }

    #[test]
    fn mouse_up_after_cancel_drag_does_not_fire_click() {
        let items = vec![dummy_item("pin:a")];
        let hits = vec![HitZone {
            rect: rect_f(100.0, 20.0, 40.0, 40.0),
            visual_rect: rect_f(100.0, 20.0, 40.0, 40.0),
            action: DockAction::ActivateApp(0),
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: None,
        }];

        let mut ptr = DockPointerState::default();
        assert!(ptr.on_mouse_down(120.0, 40.0, false, &hits, &items));
        assert!(ptr.press_active);

        ptr.cancel_drag();
        assert!(!ptr.press_active);
        assert!(!ptr.is_dragging());

        let (was_drag, act) = ptr.on_mouse_up(Some(DockAction::ActivateApp(0)));
        assert!(!was_drag);
        assert_eq!(act, None);

        let (was_drag2, act2) = ptr.on_mouse_up(Some(DockAction::ToggleStartMenu));
        assert!(!was_drag2);
        assert_eq!(act2, None);
    }

    #[test]
    fn dominant_accent_extracts_vibrant_color_and_falls_back_for_monochrome() {
        let mut orange_bgra = Vec::with_capacity(8 * 8 * 4);
        for _ in 0..(8 * 8) {
            orange_bgra.extend_from_slice(&[20, 120, 245, 255]);
        }
        let orange = extract_dominant_accent(&RawIcon {
            width: 8,
            height: 8,
            bgra: orange_bgra,
        });
        assert!(orange.0 > 0.85 && orange.1 > 0.35 && orange.1 < 0.75 && orange.2 < 0.25);

        let mut grey_bgra = Vec::with_capacity(8 * 8 * 4);
        for _ in 0..(8 * 8) {
            grey_bgra.extend_from_slice(&[190, 190, 190, 255]);
        }
        let mono = extract_dominant_accent(&RawIcon {
            width: 8,
            height: 8,
            bgra: grey_bgra,
        });
        assert_eq!(mono, DEFAULT_PLATINUM_ACCENT);

        let empty = extract_dominant_accent(&RawIcon {
            width: 4,
            height: 4,
            bgra: vec![0u8; 4 * 4 * 4],
        });
        assert_eq!(empty, DEFAULT_PLATINUM_ACCENT);
    }

    #[test]
    fn droplet_targets_fit_utility_orbs_wide_pills_and_apps_cleanly() {
        let dock_h = 48.0;
        let audio_zone = HitZone {
            rect: rect_f(498.0, 10.0, 38.0, 56.0),
            visual_rect: rect_f(499.0, 17.0, 34.0, 34.0),
            action: DockAction::ToggleAudioPopup,
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: None,
        };
        let stats_zone = HitZone {
            rect: rect_f(538.0, 10.0, 114.0, 56.0),
            visual_rect: rect_f(538.0, 15.0, 114.0, 38.0),
            action: DockAction::ToggleStatsPopup,
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: None,
        };
        let clock_zone = HitZone {
            rect: rect_f(657.0, 10.0, 92.0, 56.0),
            visual_rect: rect_f(657.0, 15.0, 92.0, 38.0),
            action: DockAction::ToggleClockPopup,
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: None,
        };
        let app_zone = HitZone {
            rect: rect_f(200.0, 0.0, 40.0, 60.0),
            visual_rect: rect_f(201.0, 13.0, 38.0, 42.0),
            action: DockAction::ActivateApp(0),
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: None,
        };

        let (acx, _, aw, ah, _) = droplet_target_for_zone(&audio_zone, dock_h, false);
        assert_eq!(aw, 34.0);
        assert_eq!(ah, 34.0);
        assert!(acx + aw * 0.5 < stats_zone.visual_rect.left);

        let (_, _, sw, sh, _) = droplet_target_for_zone(&stats_zone, dock_h, false);
        assert_eq!(sw, 114.0);
        assert_eq!(sh, 38.0);
        let (_, _, cw, ch, _) = droplet_target_for_zone(&clock_zone, dock_h, false);
        assert_eq!(cw, 92.0);
        assert_eq!(ch, 38.0);

        let (_, _, app_w, app_h, _) = droplet_target_for_zone(&app_zone, dock_h, false);
        assert_eq!(app_w, 38.0);
        assert_eq!(app_h, 42.0);
    }

    #[test]
    fn vertical_droplet_targets_and_inward_tooltips_stay_within_bounds() {
        let dock_w = 48.0;
        let side_stats = HitZone {
            rect: rect_f(0.0, 420.0, 56.0, 48.0),
            visual_rect: rect_f(12.0, 421.0, 40.0, 46.0),
            action: DockAction::ToggleStatsPopup,
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: None,
        };
        let (cx, cy, w, h, _) = droplet_target_for_zone(&side_stats, dock_w, true);
        assert_eq!(cx, 32.0);
        assert_eq!(cy, 444.0);
        assert_eq!(w, 40.0);
        assert_eq!(h, 46.0);

        // Left dock tooltip opens strictly right of dock and stays inside 240px host
        let left_dock = compute_dock_capsule_rect(DockPosition::Left, 240.0, 900.0, 520.0, 48.0, 8.0, 0.0);
        let left_tip = compute_tooltip_rect(DockPosition::Left, left_dock, 240.0, 900.0, 32.0, 300.0, 140.0);
        assert!(left_tip.left >= left_dock.right + 9.0);
        assert!(left_tip.right <= 236.0);

        // Right dock tooltip opens strictly left of dock and stays >= 4px
        let right_dock = compute_dock_capsule_rect(DockPosition::Right, 240.0, 900.0, 520.0, 48.0, 8.0, 0.0);
        let right_tip = compute_tooltip_rect(DockPosition::Right, right_dock, 240.0, 900.0, 208.0, 300.0, 140.0);
        assert!(right_tip.right <= right_dock.left - 9.0);
        assert!(right_tip.left >= 4.0);

        // Top dock tooltip opens below dock; Bottom opens above dock
        let top_dock = compute_dock_capsule_rect(DockPosition::Top, 1920.0, 136.0, 720.0, 48.0, 8.0, 0.0);
        let top_tip = compute_tooltip_rect(DockPosition::Top, top_dock, 1920.0, 136.0, 960.0, 32.0, 100.0);
        assert!(top_tip.top >= top_dock.bottom + 9.0);
        assert!(top_tip.bottom <= 134.0);

        let bot_dock = compute_dock_capsule_rect(DockPosition::Bottom, 1920.0, 136.0, 720.0, 48.0, 8.0, 0.0);
        let bot_tip = compute_tooltip_rect(DockPosition::Bottom, bot_dock, 1920.0, 136.0, 960.0, 104.0, 100.0);
        assert!(bot_tip.bottom <= bot_dock.top - 9.0);
        assert!(bot_tip.top >= 2.0);
    }

    #[test]
    fn dock_capsule_rect_slides_off_active_edge_and_vertical_auto_shrink_prevents_clip() {
        // Hidden slide direction pushes capsule off its active edge
        let bot_hidden = compute_dock_capsule_rect(DockPosition::Bottom, 1920.0, 136.0, 600.0, 48.0, 8.0, 1.0);
        assert!(bot_hidden.top >= 136.0);
        let top_hidden = compute_dock_capsule_rect(DockPosition::Top, 1920.0, 136.0, 600.0, 48.0, 8.0, 1.0);
        assert!(top_hidden.bottom <= 0.0);
        let left_hidden = compute_dock_capsule_rect(DockPosition::Left, 240.0, 1080.0, 500.0, 48.0, 8.0, 1.0);
        assert!(left_hidden.right <= 0.0);
        let right_hidden = compute_dock_capsule_rect(DockPosition::Right, 240.0, 1080.0, 500.0, 48.0, 8.0, 1.0);
        assert!(right_hidden.left >= 240.0);

        // Inward lift directions
        assert_eq!(inward_lift_offset(DockPosition::Bottom, 10.0), (0.0, -10.0));
        assert_eq!(inward_lift_offset(DockPosition::Top, 10.0), (0.0, 10.0));
        assert_eq!(inward_lift_offset(DockPosition::Left, 10.0), (10.0, 0.0));
        assert_eq!(inward_lift_offset(DockPosition::Right, 10.0), (-10.0, 0.0));

        // 18 pinned apps on a 768px tall screen must auto-shrink to fit strictly within [8, 760]
        let fixed_h = 296.0;
        let avail_apps_h = 768.0 - 16.0 - fixed_h;
        let (slot, icon, _) = compute_app_slot_metrics(18, avail_apps_h, 48.0, true);
        assert!(slot < 40.0);
        assert!(slot >= 22.0);
        assert!(icon <= slot);
        assert!(fixed_h + 18.0 * slot <= 768.0 - 16.0 + 0.5);
    }

    #[test]
    fn liquid_lift_and_pulse_directions_settle_and_disabled_noop() {
        let mut items = vec![dummy_item("pin:code")];
        let accents = HashMap::new();

        // Disabled config must be a no-op
        let disabled_cfg = AppConfig {
            launch_animation_enabled: false,
            ..AppConfig::default()
        };
        let mut anims = HashMap::new();
        trigger_launch_anim_in(&mut anims, 0, &items, &accents, &disabled_cfg);
        assert!(anims.is_empty());

        // Enabled config triggers animation
        let enabled_cfg = AppConfig {
            launch_animation_enabled: true,
            ..AppConfig::default()
        };
        trigger_launch_anim_in(&mut anims, 0, &items, &accents, &enabled_cfg);
        assert_eq!(anims.len(), 1);

        // During first 75ms: tactile press dip (negative lift, scale < 1.0)
        for _ in 0..3 {
            assert!(step_launch_anims(&mut anims, 0.016, &items));
        }
        let press_anim = anims.get("pin:code").unwrap();
        assert!(press_anim.lift.value < 0.0, "expected initial press dip, got {}", press_anim.lift.value);
        assert!(press_anim.scale_factor() < 1.0, "expected initial compression, got {}", press_anim.scale_factor());

        // Advance to peak inward lift (~220ms) and verify all 4 dock edge directions
        for _ in 0..12 {
            assert!(step_launch_anims(&mut anims, 0.016, &items));
        }
        let peak_anim = anims.get("pin:code").unwrap();
        assert!(peak_anim.lift.value > 6.0, "expected upward surge, got {}", peak_anim.lift.value);
        assert!(peak_anim.lift_offset(DockPosition::Bottom).1 < -6.0);
        assert!(peak_anim.lift_offset(DockPosition::Top).1 > 6.0);
        assert!(peak_anim.lift_offset(DockPosition::Left).0 > 6.0);
        assert!(peak_anim.lift_offset(DockPosition::Right).0 < -6.0);

        // Advance past 1.35s and verify animation settles cleanly and removes itself (0% idle GPU)
        let mut still_running = true;
        for _ in 0..180 {
            still_running = step_launch_anims(&mut anims, 1.0 / 60.0, &items);
            if !still_running {
                break;
            }
        }
        assert!(!still_running);
        assert!(anims.is_empty());

        // Early settle when a new window HWND appears
        trigger_launch_anim_in(&mut anims, 0, &items, &accents, &enabled_cfg);
        for _ in 0..15 {
            step_launch_anims(&mut anims, 1.0 / 60.0, &items);
        }
        items[0].hwnds.push(HWND(std::ptr::dangling_mut()));
        let mut steps_after_open = 0usize;
        while step_launch_anims(&mut anims, 1.0 / 60.0, &items) && steps_after_open < 120 {
            steps_after_open += 1;
        }
        assert!(anims.is_empty());
        assert!(steps_after_open < 90, "should settle promptly after window opens");
    }

    #[test]
    fn dock_stack_hit_zones_and_anchor_rect_work_on_horizontal_and_vertical_docks() {
        let stacks = vec![
            DockStackConfig {
                id: "stack:dl".into(),
                name: "Downloads".into(),
                path: r"C:\Users\demo\Downloads".into(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            },
            DockStackConfig {
                id: "stack:docs".into(),
                name: "Documents".into(),
                path: r"C:\Users\demo\Documents".into(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            },
        ];

        assert_eq!(compute_stack_strip_len(0, false), 0.0);
        assert_eq!(compute_stack_strip_len(2, false), STACK_STRIP_GAP + 2.0 * HORIZ_STACK_SLOT);
        assert_eq!(compute_stack_strip_len(2, true), STACK_STRIP_GAP + 2.0 * VERT_STACK_SLOT);

        let h_zones = build_stack_hit_zones(
            &stacks,
            false,
            600.0,
            100.0,
            36.0,
            76.0,
            60.0,
            HORIZ_STACK_SLOT,
        );
        assert_eq!(h_zones.len(), 2);
        assert_eq!(h_zones[0].action, DockAction::ToggleStack(0));
        assert_eq!(h_zones[1].action, DockAction::ToggleStack(1));
        let a0 = stack_anchor_rect_from_hits(&h_zones, 0).expect("stack 0 anchor");
        let a1 = stack_anchor_rect_from_hits(&h_zones, 1).expect("stack 1 anchor");
        assert!(a1.left > a0.right);
        assert!(stack_anchor_rect_from_hits(&h_zones, 2).is_none());

        let v_zones = build_stack_hit_zones(
            &stacks,
            true,
            500.0,
            32.0,
            36.0,
            0.0,
            56.0,
            VERT_STACK_SLOT,
        );
        assert_eq!(v_zones.len(), 2);
        let va0 = stack_anchor_rect_from_hits(&v_zones, 0).expect("vertical stack 0 anchor");
        let va1 = stack_anchor_rect_from_hits(&v_zones, 1).expect("vertical stack 1 anchor");
        assert!(va1.top > va0.bottom);

        // Droplet target wraps ToggleStack cleanly
        let (_, _, dw, dh, _) = droplet_target_for_zone(&h_zones[0], 48.0, false);
        assert!((30.0..=36.0).contains(&dw));
        assert!((30.0..=36.0).contains(&dh));
    }

    #[test]
    fn hovered_running_app_returns_some_only_for_running_non_dragged_apps() {
        let mut running = dummy_item("pin:code");
        running.is_running = true;
        running.hwnds.push(HWND(42 as *mut _));

        let idle = dummy_item("pin:notes");

        let mut running_no_hwnds = dummy_item("pin:ghost");
        running_no_hwnds.is_running = true;

        let items = vec![running, idle, running_no_hwnds];
        let hits = vec![
            HitZone {
                rect: rect_f(100.0, 60.0, 40.0, 56.0),
                visual_rect: rect_f(101.0, 70.0, 38.0, 42.0),
                action: DockAction::ActivateApp(0),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
            HitZone {
                rect: rect_f(140.0, 60.0, 40.0, 56.0),
                visual_rect: rect_f(141.0, 70.0, 38.0, 42.0),
                action: DockAction::ActivateApp(1),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
            HitZone {
                rect: rect_f(180.0, 60.0, 40.0, 56.0),
                visual_rect: rect_f(181.0, 70.0, 38.0, 42.0),
                action: DockAction::ActivateApp(2),
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            },
        ];

        // Running app with HWND -> Some
        let anchor = hovered_running_app_from_hits(&hits, Some((120.0, 85.0)), false, &items)
            .expect("expected hovered running app");
        assert_eq!(anchor.item_idx, 0);
        assert_eq!(anchor.rect.left, 101.0);

        // While dragging -> None
        assert!(hovered_running_app_from_hits(&hits, Some((120.0, 85.0)), true, &items).is_none());

        // Non-running app -> None
        assert!(hovered_running_app_from_hits(&hits, Some((160.0, 85.0)), false, &items).is_none());

        // Running app with empty hwnds -> None
        assert!(hovered_running_app_from_hits(&hits, Some((200.0, 85.0)), false, &items).is_none());

        // Mouse outside -> None
        assert!(hovered_running_app_from_hits(&hits, None, false, &items).is_none());
    }

    #[test]
    fn vertical_dock_budgets_stacks_and_apps_together_on_short_scaled_display() {
        // 1080p @ 150% DPI = 720 logical px tall; 4 pinned stacks + 12 apps
        let host_h = 720.0_f32;
        let dock_w = 48.0_f32;
        let fixed_non_item_h = compute_vertical_fixed_non_item_h(false);
        let max_dock_h = host_h - 16.0;

        let budget = compute_vertical_dock_budget(12, 4, max_dock_h, dock_w, false);
        assert!(budget.app_slot < 40.0);
        assert!(budget.stack_slot < VERT_STACK_SLOT);
        // App and stack slots scale proportionally together
        let app_ratio = budget.app_slot / 40.0;
        let stack_ratio = budget.stack_slot / VERT_STACK_SLOT;
        assert!((app_ratio - stack_ratio).abs() < 0.01);
        assert!(budget.app_icon_base <= budget.app_slot);
        assert!(budget.stack_icon_base <= budget.stack_slot);

        let total_h = fixed_non_item_h + budget.stacks_total_h + 12.0 * budget.app_slot;
        assert!(
            total_h <= max_dock_h + 0.5,
            "total vertical dock height ({total_h}) must fit within {max_dock_h} without clipping utility controls"
        );

        let capsule = compute_dock_capsule_rect(
            DockPosition::Left,
            240.0,
            host_h,
            total_h,
            dock_w,
            8.0,
            0.0,
        );
        assert!(capsule.top >= 8.0 - 0.5);
        assert!(capsule.bottom <= host_h - 8.0 + 0.5);

        // Even heavier case (4 stacks + 16 apps on 720px height) still fits strictly inside work area
        let dense = compute_vertical_dock_budget(16, 4, max_dock_h, dock_w, false);
        let dense_total_h = fixed_non_item_h + dense.stacks_total_h + 16.0 * dense.app_slot;
        assert!(dense_total_h <= max_dock_h + 0.5);
    }

    #[test]
    fn only_pinned_or_open_apps_magnify_and_launch_animate_utilities_stay_stationary() {
        let cfg = AppConfig {
            magnification_enabled: true,
            magnification_max_scale: 1.48,
            launch_animation_enabled: true,
            ..AppConfig::default()
        };
        let pinned_app = dummy_item("pin:code");
        let mut open_app = dummy_item("run:notepad");
        open_app.is_pinned = false;
        open_app.is_running = true;
        let items = vec![pinned_app, open_app];
        let base_slot = 40.0_f32;
        let fisheye_sigma = 86.0_f32;

        for pos in [
            DockPosition::Bottom,
            DockPosition::Top,
            DockPosition::Left,
            DockPosition::Right,
        ] {
            let vertical = pos.is_vertical();
            let (host_w, host_h, dock_len) = if vertical {
                (240.0, 900.0, 520.0)
            } else {
                (1920.0, 136.0, 760.0)
            };
            let dock_rect = compute_dock_capsule_rect(pos, host_w, host_h, dock_len, 48.0, 8.0, 0.0);
            let apps_start = if vertical {
                dock_rect.top + 88.0
            } else {
                dock_rect.left + 100.0
            };

            let (app0_center, stack_center, bin_center) = if vertical {
                let mid_x = (dock_rect.left + dock_rect.right) * 0.5;
                let stack_y = dock_rect.bottom - 10.0 - 34.0 - VERT_STACK_SLOT * 0.5;
                let bin_y = dock_rect.bottom - 10.0 - 17.0;
                (
                    (mid_x, apps_start + base_slot * 0.5),
                    (mid_x, stack_y),
                    (mid_x, bin_y),
                )
            } else {
                let mid_y = (dock_rect.top + dock_rect.bottom) * 0.5;
                let stack_x = dock_rect.right - 12.0 - 34.0 - HORIZ_STACK_SLOT * 0.5;
                let bin_x = dock_rect.right - 12.0 - 17.0;
                (
                    (apps_start + base_slot * 0.5, mid_y),
                    (stack_x, mid_y),
                    (bin_x, mid_y),
                )
            };

            let mut icon_springs = vec![Spring::dock_fisheye(1.0); items.len()];

            // 1. Hovering a pinned/open app magnifies it along all 4 edges
            for _ in 0..180 {
                update_app_fisheye_springs(
                    pos,
                    dock_rect,
                    apps_start,
                    base_slot,
                    fisheye_sigma,
                    Some(app0_center),
                    false,
                    false,
                    &cfg,
                    1.0 / 60.0,
                    &mut icon_springs,
                );
            }
            assert!(
                (icon_springs[0].value - cfg.magnification_max_scale).abs() < 0.01,
                "{pos:?}: expected app 0 magnification near {}, got {}",
                cfg.magnification_max_scale,
                icon_springs[0].value
            );

            // 2. Hovering Folder Stack or Recycle Bin leaves all magnification springs flat at 1.0
            for utility_pos in [stack_center, bin_center] {
                for _ in 0..180 {
                    update_app_fisheye_springs(
                        pos,
                        dock_rect,
                        apps_start,
                        base_slot,
                        fisheye_sigma,
                        Some(utility_pos),
                        false,
                        false,
                        &cfg,
                        1.0 / 60.0,
                        &mut icon_springs,
                    );
                }
                assert!(
                    icon_springs
                        .iter()
                        .all(|s| s.is_settled() && (s.value - 1.0).abs() < 1e-4),
                    "{pos:?}: hovering utility icon must not trigger magnification"
                );
            }
        }

        // 3. Liquid Lift & Pulse launch animations only accept real DockAppItem indices
        let accents = HashMap::new();
        let mut anims = HashMap::new();
        trigger_launch_anim_in(&mut anims, 0, &items, &accents, &cfg);
        trigger_launch_anim_in(&mut anims, 1, &items, &accents, &cfg);
        trigger_launch_anim_in(&mut anims, 99, &items, &accents, &cfg);
        assert_eq!(anims.len(), 2);
        assert!(anims.contains_key("pin:code"));
        assert!(anims.contains_key("run:notepad"));

        // Verify they lift and settle cleanly
        for _ in 0..15 {
            assert!(step_launch_anims(&mut anims, 0.016, &items));
        }
        assert!(anims["pin:code"].lift.value > 6.0);
        assert!(anims["run:notepad"].lift.value > 6.0);
        for _ in 0..180 {
            if !step_launch_anims(&mut anims, 1.0 / 60.0, &items) {
                break;
            }
        }
        assert!(anims.is_empty());

        // 4. Folder Stack & Recycle Bin still get clean stationary hover droplet targets
        let stack_zone = HitZone {
            rect: rect_f(600.0, 76.0, HORIZ_STACK_SLOT, 56.0),
            visual_rect: rect_f(601.0, 83.0, 34.0, 34.0),
            action: DockAction::ToggleStack(0),
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: Some("Downloads".into()),
        };
        let bin_zone = HitZone {
            rect: rect_f(636.0, 76.0, 38.0, 56.0),
            visual_rect: rect_f(636.0, 83.0, 34.0, 34.0),
            action: DockAction::OpenRecycleBin,
            accent: DEFAULT_PLATINUM_ACCENT,
            tooltip: Some("Recycle Bin".into()),
        };
        let (_, _, sw, sh, _) = droplet_target_for_zone(&stack_zone, 48.0, false);
        let (_, _, bw, bh, _) = droplet_target_for_zone(&bin_zone, 48.0, false);
        assert!((30.0..=36.0).contains(&sw) && (30.0..=36.0).contains(&sh));
        assert!((30.0..=36.0).contains(&bw) && (30.0..=36.0).contains(&bh));
    }

    #[test]
    fn dock_stacks_resolve_distinct_explicit_and_auto_icons_in_hit_zones() {
        let stacks = vec![
            DockStackConfig {
                id: "stack:dl".into(),
                name: "Downloads".into(),
                path: r"C:\Users\demo\Downloads".into(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            },
            DockStackConfig {
                id: "stack:dev".into(),
                name: "Projects".into(),
                path: r"D:\Work\Projects".into(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            },
            DockStackConfig {
                id: "stack:fav".into(),
                name: "Favorites".into(),
                path: r"D:\Stuff".into(),
                icon: StackIcon::Star,
                color: StackColor::Pink,
                custom_icon_path: Some(r"C:\Icons\star.png".into()),
            },
            DockStackConfig {
                id: "stack:misc".into(),
                name: "Archive".into(),
                path: r"D:\Archive".into(),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            },
        ];

        assert_eq!(
            stacks[0].icon.resolve_for_folder(&stacks[0].name, &stacks[0].path),
            StackIcon::Downloads
        );
        assert_eq!(
            stacks[1].icon.resolve_for_folder(&stacks[1].name, &stacks[1].path),
            StackIcon::Code
        );
        assert_eq!(
            stacks[2].icon.resolve_for_folder(&stacks[2].name, &stacks[2].path),
            StackIcon::Star
        );
        assert_eq!(
            stacks[3].icon.resolve_for_folder(&stacks[3].name, &stacks[3].path),
            StackIcon::Folder
        );

        let zones = build_stack_hit_zones(
            &stacks,
            false,
            500.0,
            100.0,
            36.0,
            76.0,
            56.0,
            HORIZ_STACK_SLOT,
        );
        assert_eq!(zones.len(), 4);
        for (idx, zone) in zones.iter().enumerate() {
            assert_eq!(zone.action, DockAction::ToggleStack(idx));
            assert_eq!(zone.tooltip.as_deref(), Some(stacks[idx].name.as_str()));
            let resolved = stacks[idx]
                .icon
                .resolve_for_folder(&stacks[idx].name, &stacks[idx].path);
            assert_eq!(zone.accent, stacks[idx].color.accent_rgb(resolved));
        }
    }

    #[test]
    fn custom_icon_cache_overwrites_and_invalidates_without_stale_entries() {
        let mut cache: CustomIconCache<u32> = CustomIconCache::default();
        let path = r"C:\Icons\folder.png";

        // Initial upload
        cache.set(path, Some(101));
        assert_eq!(cache.get(path), Some(&101));
        assert!(cache.contains(path));

        // Overwrite at exact same path immediately replaces stale pixels
        cache.set(path, Some(202));
        assert_eq!(cache.get(path), Some(&202));

        // Setting None removes entry (never leaves a sticky None)
        cache.set(path, None);
        assert_eq!(cache.get(path), None);
        assert!(!cache.contains(path));

        // Reselecting after None uploads fresh pixels cleanly
        cache.set(path, Some(303));
        assert_eq!(cache.get(path), Some(&303));

        // Explicit invalidate removes entry
        cache.invalidate(path);
        assert_eq!(cache.get(path), None);
        assert!(!cache.contains(path));
    }

    fn make_solid_24bpp_bmp(width: u32, height: u32, bgr: [u8; 3]) -> Vec<u8> {
        let row_bytes = width * 3;
        let row_stride = (row_bytes + 3) & !3;
        let pixel_size = row_stride * height;
        let file_size = 54 + pixel_size;
        let mut out = Vec::with_capacity(file_size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&file_size.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(width as i32).to_le_bytes());
        out.extend_from_slice(&(height as i32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&pixel_size.to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        let pad = (row_stride - row_bytes) as usize;
        for _ in 0..height {
            for _ in 0..width {
                out.extend_from_slice(&bgr);
            }
            out.resize(out.len() + pad, 0);
        }
        out
    }

    #[test]
    fn decode_custom_stack_icon_validates_ext_size_and_downscales_via_wic() {
        assert_eq!(fit_icon_dimensions(128, 96, 64), (64, 48));
        assert_eq!(fit_icon_dimensions(96, 128, 64), (48, 64));
        assert_eq!(fit_icon_dimensions(32, 32, 64), (32, 32));

        let temp_dir = std::env::temp_dir().join(format!(
            "chalzdock_stack_icon_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&temp_dir);

        // Disallowed extensions rejected (exe/dll/lnk/txt)
        for name in ["app.exe", "lib.dll", "shortcut.lnk", "note.txt", "noext"] {
            let p = temp_dir.join(name);
            std::fs::write(&p, b"MZfake").unwrap();
            assert!(
                decode_custom_stack_icon(&p).is_none(),
                "expected {name} to be rejected"
            );
        }

        // Empty file rejected
        let empty_png = temp_dir.join("empty.png");
        std::fs::write(&empty_png, b"").unwrap();
        assert!(decode_custom_stack_icon(&empty_png).is_none());

        // Oversized (> 4 MiB) file rejected before decoding
        let big_png = temp_dir.join("oversized.png");
        std::fs::write(&big_png, vec![0u8; (MAX_CUSTOM_ICON_BYTES + 1) as usize]).unwrap();
        assert!(decode_custom_stack_icon(&big_png).is_none());

        // Corrupt .ico and corrupt .png rejected
        let bad_ico = temp_dir.join("corrupt.ico");
        std::fs::write(&bad_ico, b"not an icon").unwrap();
        assert!(decode_custom_stack_icon(&bad_ico).is_none());

        let bad_png = temp_dir.join("corrupt.png");
        std::fs::write(&bad_png, b"not a png").unwrap();
        assert!(decode_custom_stack_icon(&bad_png).is_none());

        // Directory with .png suffix rejected
        let dir_png = temp_dir.join("folder.png");
        let _ = std::fs::create_dir_all(&dir_png);
        assert!(decode_custom_stack_icon(&dir_png).is_none());

        // Valid 128x96 BMP decodes via WIC and downscales to 64x48 BGRA
        let bmp_path = temp_dir.join("valid_UPPER.BMP");
        std::fs::write(&bmp_path, make_solid_24bpp_bmp(128, 96, [0x10, 0x80, 0xF0])).unwrap();
        let decoded = decode_custom_stack_icon(&bmp_path).expect("valid BMP should decode");
        assert_eq!(decoded.width, 64);
        assert_eq!(decoded.height, 48);
        assert_eq!(decoded.bgra.len(), 64 * 48 * 4);
        // Premultiplied BGRA opaque pixel check
        assert_eq!(decoded.bgra[3], 255);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn set_update_available_reports_only_state_changes() {
        let mut update_tag: Option<String> = None;

        assert!(!apply_update_tag(&mut update_tag, None));
        assert_eq!(update_tag, None);

        assert!(apply_update_tag(&mut update_tag, Some("v1.4.1".into())));
        assert_eq!(update_tag.as_deref(), Some("v1.4.1"));

        assert!(!apply_update_tag(&mut update_tag, Some("v1.4.1".into())));
        assert_eq!(update_tag.as_deref(), Some("v1.4.1"));

        assert!(apply_update_tag(&mut update_tag, Some("v1.4.2".into())));
        assert_eq!(update_tag.as_deref(), Some("v1.4.2"));

        assert!(apply_update_tag(&mut update_tag, None));
        assert_eq!(update_tag, None);
    }

    #[test]
    fn update_button_expands_horizontal_and_vertical_dock_sizing_without_clipping() {
        let base_horiz = compute_horizontal_fixed_w(2, false);
        let update_horiz = compute_horizontal_fixed_w(2, true);
        assert_eq!(update_horiz - base_horiz, HORIZ_UPDATE_SLOT);

        let base_vert = compute_vertical_fixed_non_item_h(false);
        let update_vert = compute_vertical_fixed_non_item_h(true);
        assert_eq!(update_vert - base_vert, VERT_UPDATE_SLOT);

        // Short scaled display (720 logical px tall) with 4 stacks + 12 apps + update button
        let host_h = 720.0_f32;
        let dock_w = 48.0_f32;
        let max_dock_h = host_h - 16.0;
        let budget = compute_vertical_dock_budget(12, 4, max_dock_h, dock_w, true);
        assert!(budget.show_update_btn);
        let total_h = budget.fixed_non_item_h + budget.stacks_total_h + 12.0 * budget.app_slot;
        assert!(
            total_h <= max_dock_h + 0.5,
            "vertical dock with update button ({total_h}) must fit within {max_dock_h}"
        );
        let capsule = compute_dock_capsule_rect(
            DockPosition::Left,
            240.0,
            host_h,
            total_h,
            dock_w,
            8.0,
            0.0,
        );
        assert!(capsule.top >= 8.0 - 0.5);
        assert!(capsule.bottom <= host_h - 8.0 + 0.5);
    }

    #[test]
    fn narrow_horizontal_viewport_omits_update_button_to_prevent_recycle_bin_clip() {
        let base_fixed_w = compute_horizontal_fixed_w(4, false);

        // 768px narrow viewport with 7 apps and 4 stacks: omits update slot so Dock fits <= 768.0
        let max_w_narrow = 768.0 - 16.0;
        let show_narrow = should_show_horizontal_update_button(true, base_fixed_w, 7, max_w_narrow);
        assert!(!show_narrow);
        let fixed_narrow = base_fixed_w + if show_narrow { HORIZ_UPDATE_SLOT } else { 0.0 };
        let avail_narrow = (max_w_narrow - fixed_narrow).max(60.0);
        let (slot_narrow, _, _) = compute_app_slot_metrics(7, avail_narrow, 48.0, false);
        let total_narrow = fixed_narrow + 7.0 * slot_narrow;
        assert!(
            total_narrow <= 768.0,
            "narrow horizontal dock ({total_narrow}) must stay <= 768.0 without clipping Recycle Bin"
        );
        let capsule_narrow = compute_dock_capsule_rect(
            DockPosition::Bottom,
            768.0,
            136.0,
            total_narrow,
            48.0,
            8.0,
            0.0,
        );
        assert!(capsule_narrow.right <= 768.0);

        // Normal 1920px viewport with 7 apps and 4 stacks: shows update button cleanly
        let max_w_normal = 1920.0 - 16.0;
        let show_normal = should_show_horizontal_update_button(true, base_fixed_w, 7, max_w_normal);
        assert!(show_normal);
        let fixed_normal = base_fixed_w + HORIZ_UPDATE_SLOT;
        let avail_normal = (max_w_normal - fixed_normal).max(60.0);
        let (slot_normal, _, _) = compute_app_slot_metrics(7, avail_normal, 48.0, false);
        let total_normal = fixed_normal + 7.0 * slot_normal;
        assert!(total_normal <= max_w_normal);
    }

    #[test]
    fn short_vertical_viewport_omits_update_button_and_prevents_stack_recycle_bin_overlap() {
        let host_h = 480.0_f32;
        let dock_w = 48.0_f32;
        let max_dock_h = host_h - 16.0;
        let budget = compute_vertical_dock_budget(7, 4, max_dock_h, dock_w, true);
        assert!(
            !budget.show_update_btn,
            "480px vertical viewport with 7 apps and 4 stacks should omit update button when stack_slot would drop below 12px"
        );
        assert!(budget.stack_slot >= 12.0);
        let total_h = budget.fixed_non_item_h + budget.stacks_total_h + 7.0 * budget.app_slot;
        assert!(
            total_h <= max_dock_h + 0.5,
            "short vertical dock ({total_h}) must stay <= {max_dock_h}"
        );

        // Verify stack hit zones never overlap Recycle Bin even when slot_step < 12.0
        let stacks: Vec<DockStackConfig> = (0..4)
            .map(|i| DockStackConfig {
                id: format!("s{i}"),
                name: format!("Stack {i}"),
                path: format!("C:\\Stack{i}"),
                icon: StackIcon::Auto,
                color: crate::config::StackColor::Auto,
                custom_icon_path: None,
            })
            .collect();
        let strip_start = 300.0_f32;
        let extreme_slot = 9.0_f32;
        let zones = build_stack_hit_zones(&stacks, true, strip_start, 24.0, 34.0, 0.0, 48.0, extreme_slot);
        let recycle_top = strip_start + 4.0 * extreme_slot;
        for z in &zones {
            assert!(
                z.rect.bottom <= recycle_top + 0.01,
                "stack hitbox bottom ({}) must not overlap Recycle Bin top ({recycle_top})",
                z.rect.bottom
            );
            assert!(
                z.visual_rect.bottom <= z.rect.bottom + 0.01,
                "stack visual rect bottom ({}) must stay within its slot ({})",
                z.visual_rect.bottom,
                z.rect.bottom
            );
        }
    }

    #[test]
    fn dock_stats_disabled_reclaims_horizontal_and_vertical_space() {
        let with_stats_h = compute_horizontal_fixed_w_with_stats(2, false, true);
        let without_stats_h = compute_horizontal_fixed_w_with_stats(2, false, false);
        assert_eq!(with_stats_h - without_stats_h, HORIZ_STATS_W);

        let with_stats_v =
            compute_vertical_fixed_non_item_h_with_options(true, DockWidgetFlags::default());
        let without_stats_v =
            compute_vertical_fixed_non_item_h_with_options(false, DockWidgetFlags::default());
        assert_eq!(with_stats_v - without_stats_v, VERT_STATS_H);

        let budget_no_stats = compute_vertical_dock_budget_with_widgets(
            10,
            4,
            600.0,
            48.0,
            false,
            DockWidgetFlags::default(),
        );
        assert_eq!(budget_no_stats.fixed_non_item_h, without_stats_v);
    }

    #[test]
    fn horizontal_media_and_weather_widgets_expand_budget_and_omit_before_clipping_recycle_bin() {
        let flags = DockWidgetFlags {
            has_update: true,
            want_weather: true,
            want_media: true,
            ..Default::default()
        };
        // Wide 1920px viewport: Update + Weather + Media all fit without squeezing apps
        let wide_max = 1920.0 - 16.0;
        let wide = compute_horizontal_dock_widgets_budget(3, 8, wide_max, true, flags);
        assert!(wide.show_update_btn);
        assert!(wide.show_weather);
        assert!(wide.show_media);
        let base_only = compute_horizontal_fixed_w_with_stats(3, false, true);
        assert_eq!(
            wide.fixed_w - base_only,
            HORIZ_UPDATE_SLOT + HORIZ_WEATHER_WIDGET_SLOT + HORIZ_MEDIA_WIDGET_SLOT
        );
        let avail_apps_wide = (wide_max - wide.fixed_w).max(60.0);
        let (slot_wide, _, _) = compute_app_slot_metrics(8, avail_apps_wide, 48.0, false);
        assert!(slot_wide >= 22.0);
        assert!(wide.fixed_w + 8.0 * slot_wide <= wide_max + 0.5);

        // Narrow 768px viewport with 8 apps & 3 stacks: drops Media first (and Weather/Update if needed)
        // so Recycle Bin never clips and apps stay >= 22px
        let narrow_max = 768.0 - 16.0;
        let narrow = compute_horizontal_dock_widgets_budget(3, 8, narrow_max, true, flags);
        assert!(!narrow.show_media);
        let avail_apps_narrow = (narrow_max - narrow.fixed_w).max(60.0);
        let (slot_narrow, _, _) = compute_app_slot_metrics(8, avail_apps_narrow, 48.0, false);
        let total_narrow = narrow.fixed_w + 8.0 * slot_narrow;
        assert!(
            total_narrow <= narrow_max + 0.5,
            "narrow horizontal dock ({total_narrow}) must stay <= {narrow_max} without clipping Recycle Bin"
        );
    }

    #[test]
    fn vertical_dock_budget_accounts_for_media_weather_and_stats_without_overlap() {
        let flags = DockWidgetFlags {
            has_update: true,
            want_weather: true,
            want_media: true,
            ..Default::default()
        };
        // 1080px tall display: Stats + Update + Weather + Media all fit cleanly
        let tall_max = 1080.0 - 16.0;
        let tall = compute_vertical_dock_budget_with_widgets(10, 4, tall_max, 48.0, true, flags);
        assert!(tall.show_update_btn);
        assert!(tall.show_weather);
        assert!(tall.show_media);
        let tall_total = tall.fixed_non_item_h + tall.stacks_total_h + 10.0 * tall.app_slot;
        assert!(tall_total <= tall_max + 0.5);

        // Short 480px display with 7 apps & 4 stacks: omits optional widgets so stack_slot >= 12px & no overlap
        let short_max = 480.0 - 16.0;
        let short = compute_vertical_dock_budget_with_widgets(7, 4, short_max, 48.0, true, flags);
        assert!(!short.show_media);
        assert!(!short.show_weather);
        assert!(short.stack_slot >= 12.0);
        let short_total = short.fixed_non_item_h + short.stacks_total_h + 7.0 * short.app_slot;
        assert!(
            short_total <= short_max + 0.5,
            "short vertical dock ({short_total}) must fit within {short_max}"
        );
    }

    #[test]
    fn horizontal_ten_widget_suite_fits_wide_and_gracefully_sheds_on_tight_viewports() {
        let all_flags = DockWidgetFlags {
            has_update: true,
            want_dnd: true,
            want_awake: true,
            want_battery: true,
            want_weather: true,
            want_stock: true,
            want_ai: true,
            want_timer: true,
            want_shelf: true,
            want_tools: true,
            want_media: true,
        };

        // 1920px wide viewport with 8 apps & 3 stacks: all 10 widgets fit cleanly
        let wide_max = 1920.0 - 16.0;
        let wide = compute_horizontal_dock_widgets_budget(3, 8, wide_max, true, all_flags);
        assert!(wide.show_update_btn);
        assert!(wide.show_dnd);
        assert!(wide.show_awake);
        assert!(wide.show_battery);
        assert!(wide.show_weather);
        assert!(wide.show_ai);
        assert!(wide.show_timer);
        assert!(wide.show_shelf);
        assert!(wide.show_tools);
        assert!(wide.show_media);
        let min_apps_w = 8.0 * 22.0;
        assert!(wide.fixed_w + min_apps_w <= wide_max + 0.5);

        // Tight 900px and 768px viewports: sheds lowest-priority widgets first, never clips Recycle Bin
        for viewport_w in [900.0_f32, 768.0_f32] {
            let max_w = viewport_w - 16.0;
            let b = compute_horizontal_dock_widgets_budget(3, 8, max_w, true, all_flags);
            assert!(
                !b.show_media,
                "Media (lowest priority) should shed on {viewport_w}px viewport"
            );
            assert!(
                b.fixed_w + min_apps_w <= max_w + 0.5,
                "fixed_w ({}) + min_apps_w ({min_apps_w}) must stay <= {max_w} on {viewport_w}px",
                b.fixed_w
            );
            let avail_apps = (max_w - b.fixed_w).max(60.0);
            let (slot, _, _) = compute_app_slot_metrics(8, avail_apps, 48.0, false);
            assert!(
                b.fixed_w + 8.0 * slot <= max_w + 0.5,
                "total horizontal dock width must not exceed {max_w} on {viewport_w}px"
            );
        }
    }

    #[test]
    fn vertical_ten_widget_suite_never_clips_recycle_bin_or_overlaps_stacks() {
        let all_flags = DockWidgetFlags {
            has_update: true,
            want_dnd: true,
            want_awake: true,
            want_battery: true,
            want_weather: true,
            want_stock: true,
            want_ai: true,
            want_timer: true,
            want_shelf: true,
            want_tools: true,
            want_media: true,
        };

        for host_h in [1080.0_f32, 768.0_f32, 480.0_f32] {
            let max_h = host_h - 16.0;
            let b = compute_vertical_dock_budget_with_widgets(8, 4, max_h, 48.0, true, all_flags);
            assert!(b.stack_slot >= 12.0, "stack_slot must stay >= 12px at {host_h}px");
            let total_h = b.fixed_non_item_h + b.stacks_total_h + 8.0 * b.app_slot;
            assert!(
                total_h <= max_h + 0.5,
                "vertical dock ({total_h}) must fit within {max_h} at {host_h}px"
            );
        }
    }

    #[test]
    fn droplet_targets_for_new_widget_actions_respect_micro_button_bounds() {
        let micro_actions = [
            DockAction::ToggleTimerWidget,
            DockAction::StartColorPicker,
            DockAction::StartRegionSnip,
            DockAction::StartTextExtract,
        ];
        for action in micro_actions {
            let z = HitZone {
                rect: rect_f(0.0, 0.0, 20.0, 48.0),
                visual_rect: rect_f(0.0, 14.0, 20.0, 20.0),
                action,
                accent: DEFAULT_PLATINUM_ACCENT,
                tooltip: None,
            };
            let (_, _, w, h, _) = droplet_target_for_zone(&z, 48.0, false);
            assert!((18.0..=20.0).contains(&w));
            assert!((18.0..=20.0).contains(&h));
        }
    }

    #[test]
    fn normalize_badge_app_key_and_lookup_match_variants_without_double_counting() {
        assert_eq!(normalize_badge_app_key("  Discord.exe "), "discord");
        assert_eq!(normalize_badge_app_key("Google Chrome"), "chrome");
        assert_eq!(normalize_badge_app_key("chrome.exe"), "chrome");
        assert_eq!(normalize_badge_app_key("ms-teams.exe"), "teams");
        assert_eq!(normalize_badge_app_key("Microsoft Teams"), "teams");

        let mut discord = dummy_item("pin:discord");
        discord.name = "Discord".to_string();
        discord.exe_path = r"C:\Users\demo\AppData\Local\Discord\app-1.0\Discord.exe".to_string();

        let mut chrome = dummy_item("pin:chrome");
        chrome.name = "Google Chrome".to_string();
        chrome.exe_path = r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string();

        let mut badges = HashMap::new();
        badges.insert("discord".to_string(), 4);
        badges.insert("Discord.exe".to_string(), 4);
        badges.insert("Chrome".to_string(), 12);

        assert_eq!(badge_count_for_item(&discord, &badges), 4);
        assert_eq!(badge_count_for_item(&chrome, &badges), 12);

        let slack = dummy_item("Slack");
        assert_eq!(badge_count_for_item(&slack, &badges), 0);
    }

    #[test]
    fn format_badge_count_caps_at_99_plus() {
        assert_eq!(format_badge_count(0), None);
        assert_eq!(format_badge_count(1), Some("1".to_string()));
        assert_eq!(format_badge_count(99), Some("99".to_string()));
        assert_eq!(format_badge_count(142), Some("99+".to_string()));
    }

    #[test]
    fn badge_pill_rect_stays_inside_host_bounds_when_magnified() {
        // Horizontal magnified icon near top/right edge of host
        let horiz_icon = rect_f(755.0, 2.0, 64.0, 64.0);
        let pill_h = badge_pill_rect(horiz_icon, "99+", 800.0, 96.0);
        assert!(pill_h.left >= 2.0);
        assert!(pill_h.top >= 2.0);
        assert!(pill_h.right <= 798.0);
        assert!(pill_h.bottom <= 94.0);
        let h_height = pill_h.bottom - pill_h.top;
        assert!((15.5..=16.5).contains(&h_height));
        assert!((pill_h.right - pill_h.left) >= 23.0);

        // Vertical magnified icon near right/bottom edge of host
        let vert_icon = rect_f(32.0, 748.0, 60.0, 60.0);
        let pill_v = badge_pill_rect(vert_icon, "3", 96.0, 800.0);
        assert!(pill_v.left >= 2.0);
        assert!(pill_v.top >= 2.0);
        assert!(pill_v.right <= 94.0);
        assert!(pill_v.bottom <= 798.0);
        let v_w = pill_v.right - pill_v.left;
        let v_h = pill_v.bottom - pill_v.top;
        assert!((v_w - v_h).abs() < 0.01);
    }

    #[test]
    fn dock_weather_formatting_respects_celsius_and_fahrenheit() {
        let snap = WeatherSnapshot {
            city: "New Delhi".into(),
            condition: "Clear".into(),
            temp_c: 20.0,
            high_c: 25.0,
            low_c: 10.0,
            has_data: true,
            ..Default::default()
        };
        assert_eq!(format_dock_weather_tooltip(&snap, false), "New Delhi · 20.0° · Clear");
        assert_eq!(format_dock_weather_tooltip(&snap, true), "New Delhi · 68.0° · Clear");
        assert_eq!(format_dock_weather_hilo(25.0, 10.0, false), "25.0°/10.0°");
        assert_eq!(format_dock_weather_hilo(25.0, 10.0, true), "77.0°/50.0°");
    }

    #[test]
    fn dock_ai_provider_short_label_uses_gpt_for_codex() {
        assert_eq!(ai_provider_short_label(Some(AiProvider::Claude), ""), "Claude");
        assert_eq!(ai_provider_short_label(Some(AiProvider::Codex), ""), "GPT");
        assert_eq!(ai_provider_short_label(None, ""), "AI");
        assert_eq!(ai_provider_short_label(None, "Custom"), "Custom");
    }

    #[test]
    fn hiding_dock_core_elements_collapses_horizontal_and_vertical_budgets_cleanly() {
        let all_on = DockCoreElements::default();
        let minimal = DockCoreElements {
            show_start: false,
            show_search: false,
            show_audio: false,
            show_clock: false,
            show_tray: false,
            show_recycle_bin: false,
        };
        let full_h = compute_horizontal_fixed_w_with_core(0, false, true, all_on);
        let min_h = compute_horizontal_fixed_w_with_core(0, false, false, minimal);
        // Only pad_x*2 (24) when every fixed control is hidden — zero dead post-apps gap
        assert_eq!(min_h, 24.0);
        assert!(full_h > min_h + 250.0);

        let full_v =
            compute_vertical_fixed_non_item_h_with_core(true, DockWidgetFlags::default(), 0, all_on);
        let min_v =
            compute_vertical_fixed_non_item_h_with_core(false, DockWidgetFlags::default(), 0, minimal);
        // Only pad_y*2 (20) when every fixed control is hidden — zero dead post-apps gap
        assert_eq!(min_v, 20.0);
        assert!(full_v > min_v + 200.0);

        // Zero orphan dividers & zero double dividers across edge combinations
        let left_only = DockCoreElements {
            show_start: true,
            ..minimal
        };
        let right_only = DockCoreElements {
            show_recycle_bin: true,
            ..minimal
        };
        let ends_only = DockCoreElements {
            show_start: true,
            show_recycle_bin: true,
            ..minimal
        };

        // Apps-only dock: no dividers, no trailing dead gap
        let h_apps = compute_horizontal_dock_widgets_budget_with_core(
            0,
            4,
            1920.0,
            48.0,
            false,
            DockWidgetFlags::default(),
            minimal,
        );
        assert_eq!(h_apps.fixed_w, 24.0);
        assert!(!h_apps.dividers.show_left_divider);
        assert!(!h_apps.dividers.show_post_apps_gap);
        assert!(!h_apps.dividers.show_right_divider);

        // Left-only with zero apps: no orphan trailing divider
        let d_left_no_apps = left_only.divider_layout(false, false, false, 0);
        assert!(!d_left_no_apps.show_left_divider);
        assert!(!d_left_no_apps.show_right_divider);

        // Right-only with zero apps: no orphan leading divider
        let d_right_no_apps = right_only.divider_layout(false, false, false, 0);
        assert!(!d_right_no_apps.show_left_divider);
        assert!(!d_right_no_apps.show_right_divider);

        // Start + Recycle Bin with zero apps & no middle: single divider (no double divider)
        let d_ends_no_apps = ends_only.divider_layout(false, false, false, 0);
        assert!(d_ends_no_apps.show_left_divider);
        assert!(!d_ends_no_apps.show_post_apps_gap);
        assert!(!d_ends_no_apps.show_right_divider);

        // Vertical apps-only dock: symmetric 20px padding, zero dividers
        let v_apps = compute_vertical_dock_budget_with_core(
            4,
            0,
            1000.0,
            48.0,
            false,
            DockWidgetFlags::default(),
            minimal,
        );
        assert_eq!(v_apps.fixed_non_item_h, 20.0);
        assert!(!v_apps.dividers.show_left_divider);
        assert!(!v_apps.dividers.show_post_apps_gap);
        assert!(!v_apps.dividers.show_right_divider);
    }

    #[test]
    fn horizontal_and_vertical_overflow_16_apps_4_stacks_and_mixed_core_controls_never_clip_or_overlap() {
        let stacks: Vec<DockStackConfig> = (0..4)
            .map(|i| DockStackConfig {
                id: format!("stack:{i}"),
                name: format!("Folder {i}"),
                path: format!(r"C:\Folder{i}"),
                icon: StackIcon::Auto,
                color: StackColor::Auto,
                custom_icon_path: None,
            })
            .collect();

        let core_variants = [
            DockCoreElements::default(),
            DockCoreElements {
                show_start: true,
                show_search: false,
                show_audio: false,
                show_clock: true,
                show_tray: false,
                show_recycle_bin: true,
            },
            DockCoreElements {
                show_start: false,
                show_search: false,
                show_audio: false,
                show_clock: false,
                show_tray: false,
                show_recycle_bin: false,
            },
        ];

        // Horizontal: 16 apps + 4 stacks inside 752 DIP (768px host - 16px margin)
        let avail_w = 752.0_f32;
        for core in core_variants {
            let b = compute_horizontal_dock_widgets_budget_with_core(
                stacks.len(),
                16,
                avail_w,
                48.0,
                true,
                DockWidgetFlags::default(),
                core,
            );
            let total_w = b.fixed_non_item_w + b.stacks_total_w + 16.0 * b.app_slot;
            assert!(
                total_w <= avail_w + 0.5,
                "horizontal 16 apps + 4 stacks ({total_w}) must fit <= {avail_w} for {core:?}"
            );
            assert!(b.app_icon_base <= b.app_slot + 0.01);
            assert!(b.stack_icon_base <= b.stack_slot + 0.01);

            let strip_start = 400.0;
            let zones = build_stack_hit_zones(
                &stacks,
                false,
                strip_start,
                24.0,
                36.0,
                0.0,
                48.0,
                b.stack_slot,
            );
            assert_eq!(zones.len(), 4);
            for w in zones.windows(2) {
                assert!(
                    w[0].rect.right <= w[1].rect.left + 0.01,
                    "adjacent horizontal stack hitboxes must not overlap"
                );
            }
            let recycle_left = strip_start + 4.0 * b.stack_slot;
            assert!(zones[3].rect.right <= recycle_left + 0.01);
        }

        // Direct compute_app_slot_metrics also stays strictly within available length
        let (slot, icon, _) = compute_app_slot_metrics(16, 266.0, 48.0, false);
        assert!(16.0 * slot <= 266.0 + 0.01);
        assert!(icon <= slot + 0.01);

        // Vertical: 16 apps + 4 stacks across both 752 DIP and tight 464 DIP viewports
        for max_h in [752.0_f32, 464.0_f32] {
            for core in core_variants {
                let b = compute_vertical_dock_budget_with_core(
                    16,
                    stacks.len(),
                    max_h,
                    48.0,
                    true,
                    DockWidgetFlags::default(),
                    core,
                );
                let total_h = b.fixed_non_item_h + b.stacks_total_h + 16.0 * b.app_slot;
                assert!(
                    total_h <= max_h + 0.5,
                    "vertical 16 apps + 4 stacks ({total_h}) must fit <= {max_h} for {core:?}"
                );
                assert!(b.app_icon_base <= b.app_slot + 0.01);
                assert!(b.stack_icon_base <= b.stack_slot + 0.01);
                let zones = build_stack_hit_zones(
                    &stacks,
                    true,
                    200.0,
                    24.0,
                    34.0,
                    0.0,
                    48.0,
                    b.stack_slot,
                );
                for w in zones.windows(2) {
                    assert!(
                        w[0].rect.bottom <= w[1].rect.top + 0.01,
                        "adjacent vertical stack hitboxes must not overlap"
                    );
                }
            }
        }
    }

    #[test]
    fn crowded_640_dip_16_apps_4_stacks_drives_exact_fisheye_spring_selection_for_every_center() {
        let cfg = AppConfig {
            magnification_enabled: true,
            magnification_max_scale: 1.48,
            dock_height: 48.0,
            dock_bottom_gap: 8.0,
            ..AppConfig::default()
        };
        let core = DockCoreElements::from_cfg(&cfg);
        let item_count = 16usize;
        let stack_count = 4usize;

        for pos in [
            DockPosition::Bottom,
            DockPosition::Top,
            DockPosition::Left,
            DockPosition::Right,
        ] {
            let vertical = pos.is_vertical();
            let (host_w, host_h) = if vertical {
                (240.0_f32, 640.0_f32)
            } else {
                (640.0_f32, 136.0_f32)
            };
            let max_dock_len = 640.0_f32 - 16.0;

            let (base_slot, icon_base, mag_gain, fixed_len, avail_apps_len, dividers) = if vertical
            {
                let b = compute_vertical_dock_budget_with_core(
                    item_count,
                    stack_count,
                    max_dock_len,
                    cfg.dock_height,
                    cfg.dock_stats_enabled,
                    DockWidgetFlags::from_cfg(&cfg, false),
                    core,
                );
                (
                    b.app_slot,
                    b.app_icon_base,
                    b.mag_gain,
                    b.fixed_non_item_h + b.stacks_total_h,
                    b.avail_apps_h,
                    b.dividers,
                )
            } else {
                let b = compute_horizontal_dock_widgets_budget_with_core(
                    stack_count,
                    item_count,
                    max_dock_len,
                    cfg.dock_height,
                    cfg.dock_stats_enabled,
                    DockWidgetFlags::from_cfg(&cfg, false),
                    core,
                );
                (
                    b.app_slot,
                    b.app_icon_base,
                    b.mag_gain,
                    b.fixed_w,
                    b.avail_apps_w,
                    b.dividers,
                )
            };

            // Must actually exercise the crowded < 22 DIP regime on both axes
            assert!(
                base_slot > 0.0 && base_slot < 22.0,
                "{pos:?}: expected crowded base_slot < 22.0, got {base_slot}"
            );
            assert!(
                app_visual_slot_extent(base_slot, icon_base) <= base_slot,
                "{pos:?}: crowded visual slot extent must stay <= base_slot ({base_slot})"
            );

            let leading_offset = compute_app_strip_leading_offset(vertical, core, dividers);
            let rest_dock_rect = compute_dock_capsule_rect(
                pos,
                host_w,
                host_h,
                fixed_len + item_count as f32 * base_slot,
                cfg.dock_height,
                cfg.dock_bottom_gap,
                0.0,
            );
            let rest_apps_start = (if vertical {
                rest_dock_rect.top
            } else {
                rest_dock_rect.left
            }) + leading_offset;

            // Exercise every single app center 0..16, including rightmost/bottommost apps
            for target_idx in 0..item_count {
                let mut springs = vec![Spring::dock_fisheye(1.0); item_count];
                let center_axis = rest_apps_start + (target_idx as f32 + 0.5) * base_slot;
                let mouse_pos = if vertical {
                    ((rest_dock_rect.left + rest_dock_rect.right) * 0.5, center_axis)
                } else {
                    (center_axis, (rest_dock_rect.top + rest_dock_rect.bottom) * 0.5)
                };

                let mut dock_rect = rest_dock_rect;
                let mut apps_start_axis = Some(rest_apps_start);
                let mut apps_end_axis = Some(rest_apps_start + item_count as f32 * base_slot);
                let mut last_slots = vec![base_slot; item_count];

                for _ in 0..120 {
                    let (r_start, b_start, b_end, resolved_slot, sigma) =
                        resolve_dock_fisheye_params(
                            pos,
                            dock_rect,
                            Some(rest_apps_start),
                            apps_start_axis,
                            apps_end_axis,
                            base_slot,
                            item_count,
                            stack_count,
                            false,
                            &cfg,
                        );
                    assert!((resolved_slot - base_slot).abs() < 1e-4);

                    update_app_fisheye_springs_with_band(
                        pos,
                        dock_rect,
                        r_start,
                        b_start,
                        b_end,
                        resolved_slot,
                        sigma,
                        Some(mouse_pos),
                        false,
                        false,
                        &cfg,
                        1.0 / 60.0,
                        &mut springs,
                    );

                    let (slots, apps_total_len) = compute_active_app_slots(
                        item_count,
                        base_slot,
                        mag_gain,
                        avail_apps_len,
                        &springs,
                    );
                    let total_len = fixed_len + apps_total_len;
                    assert!(
                        total_len <= max_dock_len + 0.5,
                        "{pos:?} idx {target_idx}: active total_len ({total_len}) exceeded budget ({max_dock_len})"
                    );
                    dock_rect = compute_dock_capsule_rect(
                        pos,
                        host_w,
                        host_h,
                        total_len,
                        cfg.dock_height,
                        cfg.dock_bottom_gap,
                        0.0,
                    );
                    let actual_start = (if vertical {
                        dock_rect.top
                    } else {
                        dock_rect.left
                    }) + leading_offset;
                    apps_start_axis = Some(actual_start);
                    apps_end_axis = Some(actual_start + apps_total_len);
                    last_slots = slots;
                }

                // Target app spring must be strictly the peak and grow close to max_scale
                let peak_val = springs[target_idx].value;
                assert!(
                    (peak_val - cfg.magnification_max_scale).abs() < 0.02,
                    "{pos:?} idx {target_idx}: expected peak near {}, got {peak_val}",
                    cfg.magnification_max_scale
                );
                for (other_idx, sp) in springs.iter().enumerate() {
                    if other_idx != target_idx {
                        assert!(
                            sp.value < peak_val - 0.01,
                            "{pos:?} idx {target_idx}: neighbor {other_idx} ({}) must be strictly below peak ({peak_val})",
                            sp.value
                        );
                    }
                }

                // Verify active rendered slot placement & hit containment for target_idx
                let active_start = apps_start_axis.unwrap()
                    + last_slots[..target_idx].iter().sum::<f32>();
                let active_end = active_start + last_slots[target_idx];
                assert!(
                    center_axis >= active_start && center_axis <= active_end,
                    "{pos:?} idx {target_idx}: hovered center {center_axis} outside active slot [{active_start}, {active_end}]"
                );
                let vis_extent = app_visual_slot_extent(last_slots[target_idx], icon_base);
                let visual_rect = if vertical {
                    rect_f(dock_rect.left + 3.0, active_start, cfg.dock_height - 6.0, vis_extent)
                } else {
                    rect_f(active_start, dock_rect.top + 3.0, vis_extent, cfg.dock_height - 6.0)
                };
                let z = HitZone {
                    rect: visual_rect,
                    visual_rect,
                    action: DockAction::ActivateApp(target_idx),
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: None,
                };
                let (_, _, dw, dh, _) = droplet_target_for_zone(&z, cfg.dock_height, vertical);
                let primary_drop = if vertical { dh } else { dw };
                assert!(
                    primary_drop <= last_slots[target_idx] + 0.01,
                    "{pos:?} idx {target_idx}: droplet primary extent ({primary_drop}) exceeded crowded slot ({})",
                    last_slots[target_idx]
                );
            }
        }
    }

    #[test]
    fn axis_origin_without_start_search_and_rightmost_app_growth_stay_aligned_on_both_axes() {
        // 1. Minimal core controls (Start & Search hidden) shift axis origin on both axes;
        // fallback origin resolution (before first render) must match rendered leading_offset.
        let min_cfg = AppConfig {
            magnification_enabled: true,
            magnification_max_scale: 1.48,
            dock_start_enabled: false,
            dock_search_enabled: false,
            ..AppConfig::default()
        };
        let min_core = DockCoreElements::from_cfg(&min_cfg);
        for pos in [DockPosition::Bottom, DockPosition::Left] {
            let vertical = pos.is_vertical();
            let dock_rect = compute_dock_capsule_rect(pos, 640.0, 640.0, 520.0, 48.0, 8.0, 0.0);
            let dividers = min_core.divider_layout(true, true, false, 4);
            let expected_start = (if vertical {
                dock_rect.top
            } else {
                dock_rect.left
            }) + compute_app_strip_leading_offset(vertical, min_core, dividers);
            let (fallback_start, _, _, resolved_slot, _) = resolve_dock_fisheye_params(
                pos,
                dock_rect,
                None,
                None,
                None,
                14.5,
                16,
                4,
                false,
                &min_cfg,
            );
            assert!((fallback_start - expected_start).abs() < 1e-4);
            assert!((resolved_slot - 14.5).abs() < 1e-4);
        }

        // 2. Uncrowded dock where rightmost app magnification grows the capsule:
        // hovering near the active outer edge of app 15 stays in-band with app 15 as peak.
        let cfg = AppConfig {
            magnification_enabled: true,
            magnification_max_scale: 1.48,
            ..AppConfig::default()
        };
        let core = DockCoreElements::from_cfg(&cfg);
        let item_count = 16usize;
        let b = compute_horizontal_dock_widgets_budget_with_core(
            4,
            item_count,
            1920.0 - 16.0,
            cfg.dock_height,
            cfg.dock_stats_enabled,
            DockWidgetFlags::from_cfg(&cfg, false),
            core,
        );
        let leading = compute_app_strip_leading_offset(false, core, b.dividers);
        let rest_dock = compute_dock_capsule_rect(
            DockPosition::Bottom,
            1920.0,
            136.0,
            b.fixed_w + item_count as f32 * b.app_slot,
            cfg.dock_height,
            cfg.dock_bottom_gap,
            0.0,
        );
        let rest_start = rest_dock.left + leading;
        let mut springs = vec![Spring::dock_fisheye(1.0); item_count];
        let mut dock_rect = rest_dock;
        let mut actual_start = rest_start;
        let mut actual_end = rest_start + item_count as f32 * b.app_slot;
        let mut mouse_x = rest_start + 15.5 * b.app_slot;

        for step in 0..120 {
            let (r_start, b_start, b_end, slot, sigma) = resolve_dock_fisheye_params(
                DockPosition::Bottom,
                dock_rect,
                Some(rest_start),
                Some(actual_start),
                Some(actual_end),
                b.app_slot,
                item_count,
                4,
                false,
                &cfg,
            );
            let mouse_y = (dock_rect.top + dock_rect.bottom) * 0.5;
            update_app_fisheye_springs_with_band(
                DockPosition::Bottom,
                dock_rect,
                r_start,
                b_start,
                b_end,
                slot,
                sigma,
                Some((mouse_x, mouse_y)),
                false,
                false,
                &cfg,
                1.0 / 60.0,
                &mut springs,
            );
            let (slots, apps_total_w) = compute_active_app_slots(
                item_count,
                b.app_slot,
                b.mag_gain,
                b.avail_apps_w,
                &springs,
            );
            dock_rect = compute_dock_capsule_rect(
                DockPosition::Bottom,
                1920.0,
                136.0,
                b.fixed_w + apps_total_w,
                cfg.dock_height,
                cfg.dock_bottom_gap,
                0.0,
            );
            actual_start = dock_rect.left + leading;
            actual_end = actual_start + apps_total_w;
            if step == 40 {
                // Move cursor toward the magnified outer edge of the rightmost app
                mouse_x = actual_end - 4.0;
                assert!(slots[15] > b.app_slot + 5.0);
            }
        }

        let peak = springs[15].value;
        assert!(peak > 1.25, "rightmost app should remain magnified at outer edge, got {peak}");
        assert!(
            springs[..15].iter().all(|s| s.value < peak),
            "app 15 must remain strict peak at its outer magnified edge"
        );

        // 3. Crowded drag fallback (base_slot = 14.5 < 18.0) respects actual rest slot without 18px floor
        let items: Vec<DockAppItem> = (0..4).map(|i| dummy_item(&format!("pin:{i}"))).collect();
        let crowded_slot = 14.5_f32;
        let strip_start = 108.0_f32;
        let hits: Vec<HitZone> = (0..4)
            .map(|i| {
                let left = strip_start + i as f32 * crowded_slot;
                HitZone {
                    rect: rect_f(left, 20.0, crowded_slot, 48.0),
                    visual_rect: rect_f(left, 20.0, crowded_slot, 48.0),
                    action: DockAction::ActivateApp(i),
                    accent: DEFAULT_PLATINUM_ACCENT,
                    tooltip: None,
                }
            })
            .collect();
        let mut ptr = DockPointerState::default();
        assert!(ptr.on_mouse_down(strip_start + 7.25, 40.0, false, &hits, &items));
        // Empty pinned_slot_centers exercises the strip_start + slot_step fallback path
        let (_, reorder) =
            ptr.on_mouse_move(strip_start + 22.5, 40.0, true, &items, &[], strip_start, crowded_slot);
        assert_eq!(reorder, Some(("pin:0".to_string(), 1)));
    }

    #[test]
    fn crowded_dock_app_bitmaps_stay_within_active_slots_without_adjacent_overlap() {
        let cfg = AppConfig {
            magnification_enabled: true,
            magnification_max_scale: 1.8,
            dock_height: 48.0,
            dock_bottom_gap: 8.0,
            ..AppConfig::default()
        };
        let core = DockCoreElements::from_cfg(&cfg);
        let flags = DockWidgetFlags::from_cfg(&cfg, false);

        // Scenarios:
        // 1. Crowded 640 DIP, 16 apps + 4 stacks, 1.8x magnification (reviewer repro)
        // 2. Extreme crowding 480 DIP, 24 apps + 4 stacks, 1.8x magnification
        // 3. Ample-space control 1920 DIP, 12 apps + 4 stacks, 1.8x magnification
        let scenarios: [(&str, f32, usize, usize, bool); 3] = [
            ("crowded_640_16x4", 640.0, 16, 4, false),
            ("extreme_480_24x4", 480.0, 24, 4, false),
            ("ample_1920_12x4", 1920.0, 12, 4, true),
        ];

        for (label, host_len, item_count, stack_count, expect_full_natural_growth) in scenarios {
            for pos in [
                DockPosition::Bottom,
                DockPosition::Top,
                DockPosition::Left,
                DockPosition::Right,
            ] {
                let vertical = pos.is_vertical();
                let (host_w, host_h) = if vertical {
                    (240.0_f32, host_len)
                } else {
                    (host_len, 136.0_f32)
                };
                let max_dock_len = (host_len - 16.0).max(0.0);

                let (base_slot, icon_base, mag_gain, fixed_len, avail_apps_len, dividers) =
                    if vertical {
                        let b = compute_vertical_dock_budget_with_core(
                            item_count,
                            stack_count,
                            max_dock_len,
                            cfg.dock_height,
                            cfg.dock_stats_enabled,
                            flags,
                            core,
                        );
                        (
                            b.app_slot,
                            b.app_icon_base,
                            b.mag_gain,
                            b.fixed_non_item_h + b.stacks_total_h,
                            b.avail_apps_h,
                            b.dividers,
                        )
                    } else {
                        let b = compute_horizontal_dock_widgets_budget_with_core(
                            stack_count,
                            item_count,
                            max_dock_len,
                            cfg.dock_height,
                            cfg.dock_stats_enabled,
                            flags,
                            core,
                        );
                        (
                            b.app_slot,
                            b.app_icon_base,
                            b.mag_gain,
                            b.fixed_w,
                            b.avail_apps_w,
                            b.dividers,
                        )
                    };

                let leading = compute_app_strip_leading_offset(vertical, core, dividers);
                let rest_dock = compute_dock_capsule_rect(
                    pos,
                    host_w,
                    host_h,
                    fixed_len + item_count as f32 * base_slot,
                    cfg.dock_height,
                    cfg.dock_bottom_gap,
                    0.0,
                );
                let rest_start = (if vertical {
                    rest_dock.top
                } else {
                    rest_dock.left
                }) + leading;

                // Test cursor around slot boundaries (+/- 0.5 DIP) on interior & rightmost edges
                let boundary_indices = [1usize, item_count / 2, item_count - 1];
                for boundary_idx in boundary_indices {
                    for delta in [-0.5_f32, 0.5_f32] {
                        let cursor_axis = rest_start + boundary_idx as f32 * base_slot + delta;
                        let mouse_pos = if vertical {
                            ((rest_dock.left + rest_dock.right) * 0.5, cursor_axis)
                        } else {
                            (cursor_axis, (rest_dock.top + rest_dock.bottom) * 0.5)
                        };

                        let mut springs = vec![Spring::dock_fisheye(1.0); item_count];
                        let mut dock_rect = rest_dock;
                        let mut actual_start = rest_start;
                        let mut actual_end = rest_start + item_count as f32 * base_slot;
                        let mut active_slots = vec![base_slot; item_count];

                        for _ in 0..120 {
                            let (r_start, b_start, b_end, slot, sigma) =
                                resolve_dock_fisheye_params(
                                    pos,
                                    dock_rect,
                                    Some(rest_start),
                                    Some(actual_start),
                                    Some(actual_end),
                                    base_slot,
                                    item_count,
                                    stack_count,
                                    false,
                                    &cfg,
                                );
                            update_app_fisheye_springs_with_band(
                                pos,
                                dock_rect,
                                r_start,
                                b_start,
                                b_end,
                                slot,
                                sigma,
                                Some(mouse_pos),
                                false,
                                false,
                                &cfg,
                                1.0 / 60.0,
                                &mut springs,
                            );
                            let (slots, apps_total_len) = compute_active_app_slots(
                                item_count,
                                base_slot,
                                mag_gain,
                                avail_apps_len,
                                &springs,
                            );
                            dock_rect = compute_dock_capsule_rect(
                                pos,
                                host_w,
                                host_h,
                                fixed_len + apps_total_len,
                                cfg.dock_height,
                                cfg.dock_bottom_gap,
                                0.0,
                            );
                            actual_start = (if vertical {
                                dock_rect.top
                            } else {
                                dock_rect.left
                            }) + leading;
                            actual_end = actual_start + apps_total_len;
                            active_slots = slots;
                        }

                        // Exercise both steady-state (launch_scale = 1.0) and transient launch surge
                        // (launch_scale = 1.08, lift = 16.0) on the hovered slot
                        let hovered_idx = if delta < 0.0 {
                            boundary_idx - 1
                        } else {
                            boundary_idx
                        };
                        let cross_mid = if vertical {
                            dock_rect.left + cfg.dock_height * 0.5
                        } else {
                            dock_rect.top + cfg.dock_height * 0.5
                        };

                        for (launch_scale_surge, launch_lift_surge) in
                            [(1.0_f32, 0.0_f32), (1.08_f32, 16.0_f32)]
                        {
                            let mut cursor = actual_start;
                            let mut prev_trailing: Option<f32> = None;
                            let mut max_overlap = 0.0_f32;

                            for i in 0..item_count {
                                let slot_len = active_slots[i];
                                let sc = springs[i].value;
                                let (l_scale, l_lift) = if i == hovered_idx {
                                    (launch_scale_surge, launch_lift_surge)
                                } else {
                                    (1.0, 0.0)
                                };
                                let geom = compute_app_icon_geometry(
                                    pos,
                                    dock_rect,
                                    cursor,
                                    slot_len,
                                    cross_mid,
                                    icon_base,
                                    sc,
                                    l_scale,
                                    l_lift,
                                );

                                let (bmp_start, bmp_end, fb_start, fb_end) = if vertical {
                                    (
                                        geom.bitmap_rect.top,
                                        geom.bitmap_rect.bottom,
                                        geom.fallback_rect.top,
                                        geom.fallback_rect.bottom,
                                    )
                                } else {
                                    (
                                        geom.bitmap_rect.left,
                                        geom.bitmap_rect.right,
                                        geom.fallback_rect.left,
                                        geom.fallback_rect.right,
                                    )
                                };

                                // 1. Bitmap & fallback centered in slot and strictly within [cursor, cursor + slot_len]
                                let slot_center = cursor + slot_len * 0.5;
                                assert!(
                                    ((bmp_start + bmp_end) * 0.5 - slot_center).abs() < 1e-3,
                                    "{label} {pos:?} idx {i}: bitmap must stay centered in hit slot"
                                );
                                assert!(
                                    bmp_start >= cursor - 1e-3 && bmp_end <= cursor + slot_len + 1e-3,
                                    "{label} {pos:?} idx {i} (launch={l_scale}): bitmap [{bmp_start:.2}, {bmp_end:.2}] exceeded slot [{cursor:.2}, {:.2}]",
                                    cursor + slot_len
                                );
                                assert!(
                                    fb_start >= cursor - 1e-3 && fb_end <= cursor + slot_len + 1e-3,
                                    "{label} {pos:?} idx {i}: fallback exceeded slot"
                                );

                                // 2. Adjacent bitmap overlap must be 0
                                if let Some(prev_end) = prev_trailing {
                                    let overlap = (prev_end - bmp_start).max(0.0);
                                    max_overlap = max_overlap.max(overlap);
                                }
                                prev_trailing = Some(bmp_end);

                                // 3. Cross-axis inward lift preserved for magnified/launching icon
                                if i == hovered_idx {
                                    let expected_lift = (sc - 1.0)
                                        * (if vertical { 18.0 } else { 20.0 })
                                        + l_lift;
                                    let actual_cross_center = if vertical {
                                        (geom.bitmap_rect.left + geom.bitmap_rect.right) * 0.5
                                    } else {
                                        (geom.bitmap_rect.top + geom.bitmap_rect.bottom) * 0.5
                                    };
                                    let rest_cross_center = if vertical {
                                        geom.slot_cx
                                    } else {
                                        geom.slot_cy
                                    };
                                    let (exp_dx, exp_dy) = inward_lift_offset(pos, expected_lift);
                                    let exp_shift = if vertical { exp_dx } else { exp_dy };
                                    assert!(
                                        ((actual_cross_center - rest_cross_center) - exp_shift).abs()
                                            < 1e-3,
                                        "{label} {pos:?} idx {i}: inward lift must be preserved"
                                    );
                                    // Tooltip protrusion stays tied to final bitmap geometry
                                    let expected_protrusion = match pos {
                                        DockPosition::Bottom => {
                                            (dock_rect.top - geom.bitmap_rect.top).max(0.0)
                                        }
                                        DockPosition::Top => {
                                            (geom.bitmap_rect.bottom - dock_rect.bottom).max(0.0)
                                        }
                                        DockPosition::Left => {
                                            (geom.bitmap_rect.right - dock_rect.right).max(0.0)
                                        }
                                        DockPosition::Right => {
                                            (dock_rect.left - geom.bitmap_rect.left).max(0.0)
                                        }
                                    };
                                    assert!(
                                        (geom.tooltip_protrusion - expected_protrusion).abs()
                                            < 1e-4
                                    );

                                    // 4. Ample-space control: natural magnified size preserved when it fits
                                    if expect_full_natural_growth && l_scale == 1.0 {
                                        let natural = icon_base * sc;
                                        let actual_size =
                                            geom.bitmap_rect.right - geom.bitmap_rect.left;
                                        assert!(
                                            natural <= slot_len + 1e-3,
                                            "{label} {pos:?}: ample-space slot ({slot_len}) should fit natural magnified size ({natural})"
                                        );
                                        assert!(
                                            (actual_size - natural).abs() < 1e-3,
                                            "{label} {pos:?}: ample-space icon must not shrink needlessly (got {actual_size}, expected {natural})"
                                        );
                                    }
                                }

                                cursor += slot_len;
                            }

                            assert!(
                                max_overlap <= 1e-5,
                                "{label} {pos:?} boundary={boundary_idx} delta={delta} launch={launch_scale_surge}: adjacent bitmap overlap was {max_overlap:.4} DIP"
                            );
                        }
                    }
                }
            }
        }
    }
}
