use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    GlassButtonStyle, LiquidDropletParams, SurfaceRole, TextAlign, ThemeTokens,
};
use crate::gfx::spring::Spring;
use crate::sys::power::BatteryHealth;
use crate::sys::stats::{ProcessMemoryRow, SystemSnapshot};
use crate::sys::storage::{format_bytes, CacheCategory, StorageSnapshot};
use std::collections::HashMap;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory1, ID2D1StrokeStyle, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_CAP_STYLE_ROUND,
    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB, D2D1_DASH_STYLE_SOLID,
    D2D1_EXTEND_MODE_CLAMP, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

pub const STATS_W: u32 = 376;
pub const STATS_H: u32 = 520;

const SHELL_PAD_X: f32 = 16.0;
#[cfg(test)]
const HEADER_BOTTOM_Y: f32 = 48.0;
const CONTENT_TOP_Y: f32 = 54.0;
const PLATE_RADIUS: f32 = 16.0;
const FOOTER_H: f32 = 36.0;
const FOOTER_BOTTOM_PAD: f32 = 14.0;
const DRIVE_ROW_STRIDE: f32 = 30.0;
const DRIVE_ROW_H: f32 = 25.5;
const DRIVE_TOP_PAD: f32 = 8.0;
const DRIVE_BOTTOM_PAD: f32 = 10.5;

// Liquid Glass palette matching Control Center (`audio_popup.rs`)
const INK_PRIMARY: (f32, f32, f32, f32) = (245.0 / 255.0, 247.0 / 255.0, 251.0 / 255.0, 0.98);
const INK_SECONDARY: (f32, f32, f32, f32) = (0.68, 0.72, 0.80, 0.88);
const LIGHT_GLASS_INK: (f32, f32, f32, f32) = (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, 0.98);
const APPLE_BLUE_RGBA: (f32, f32, f32, f32) = (38.0 / 255.0, 132.0 / 255.0, 1.0, 0.96);
const APPLE_BLUE_RGB: (f32, f32, f32) = (0.15, 0.52, 1.0);
const ACCENT_SKY: (f32, f32, f32, f32) = (0.34, 0.76, 1.0, 0.96);
const ACCENT_PLATINUM: (f32, f32, f32, f32) = (0.92, 0.94, 0.98, 0.94);
const TONE_EMERALD: (f32, f32, f32, f32) = (0.34, 0.86, 0.60, 0.96);
const TONE_AMBER: (f32, f32, f32, f32) = (0.96, 0.74, 0.28, 0.96);
const TONE_CORAL: (f32, f32, f32, f32) = (0.96, 0.42, 0.40, 0.96);
const TRACK_DARK: (f32, f32, f32, f32) = (0.04, 0.05, 0.08, 0.42);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatsTab {
    #[default]
    Monitor,
    Storage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatsAction {
    OpenTaskManager,
    OpenResourceMonitor,
    ClearPrintQueue,
    SelectTab(StatsTab),
    RefreshDrivesIcon,
    ScanStorageButton,
    ToggleCacheCategory(CacheCategory),
    CleanSelectedCaches,
    KillProcess(Vec<u32>),
    CancelKill,
}

#[derive(Debug, Clone, Copy)]
struct UnfoldTransform {
    scale: f32,
    offset_y: f32,
    pivot_x: f32,
    pivot_y: f32,
}

impl UnfoldTransform {
    fn identity(w: f32, h: f32) -> Self {
        Self {
            scale: 1.0,
            offset_y: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.5,
        }
    }

    fn is_active(&self) -> bool {
        self.scale < 0.999 || self.offset_y.abs() > 0.01
    }

    fn to_logical(self, x: f32, y: f32) -> (f32, f32) {
        if !self.is_active() || self.scale <= 0.01 {
            return (x, y);
        }
        (
            (x - self.pivot_x) / self.scale + self.pivot_x,
            (y - self.offset_y - self.pivot_y) / self.scale + self.pivot_y,
        )
    }

    #[cfg(test)]
    fn to_rendered(self, lx: f32, ly: f32) -> (f32, f32) {
        (
            (lx - self.pivot_x) * self.scale + self.pivot_x,
            (ly - self.pivot_y) * self.scale + self.pivot_y + self.offset_y,
        )
    }
}

#[derive(Debug, Clone, Copy)]
struct ToggleAnimState {
    pos: Spring,
    morph: Spring,
}

impl ToggleAnimState {
    fn new(initial: f32) -> Self {
        Self {
            pos: Spring::liquid_thumb(initial),
            morph: Spring::liquid_morph(0.0),
        }
    }

    fn step(&mut self, dt: f32) -> bool {
        let mut animating = false;
        if self.pos.step(dt) {
            animating = true;
        }
        let in_flight =
            (self.pos.value - self.pos.target).abs() > 0.045 || self.pos.velocity.abs() > 0.35;
        self.morph.target = if in_flight { 1.0 } else { 0.0 };
        if self.morph.step(dt) {
            animating = true;
        }
        animating
    }

    fn is_settled(&self) -> bool {
        self.pos.is_settled() && self.morph.is_settled()
    }
}

/// Computes popover unfold scale, vertical offset, and outer glass shell rect for `open_t` in `0..=1`.
fn open_unfold_layout(open_t: f32, w: f32, h: f32) -> (f32, f32, D2D_RECT_F) {
    let t = open_t.clamp(0.0, 1.0);
    let scale = 0.94 + 0.06 * t;
    let y_off = 12.0 * (1.0 - t);
    let sw = w * scale;
    let sh = h * scale;
    let left = (w - sw) * 0.5;
    let top = (h - sh) * 0.5 + y_off;
    (scale, y_off, rect_f(left, top, sw, sh))
}

/// Computes traveling `GlassTabs` lens rect and in-flight intensity (`0..=1`) from `tab_lens_x`.
fn glass_tabs_lens_geometry(seg_bg: D2D_RECT_F, tab_lens_x: &Spring) -> (D2D_RECT_F, f32) {
    let pad = 3.0;
    let inner_w = (seg_bg.right - seg_bg.left) - pad * 2.0;
    let tab_w = inner_w * 0.5;
    let tab_h = (seg_bg.bottom - seg_bg.top) - pad * 2.0;
    let t = tab_lens_x.value.clamp(-0.08, 1.08);
    let in_flight = (((tab_lens_x.value - tab_lens_x.target).abs() * 2.6)
        + (tab_lens_x.velocity.abs() * 0.14))
        .clamp(0.0, 1.0);

    let extra_w = 5.5 * in_flight;
    let extra_h = 3.0 * in_flight;
    let pill_w = tab_w + extra_w;
    let pill_h = tab_h + extra_h;
    let cx = seg_bg.left + pad + tab_w * 0.5 + t * tab_w;
    let cy = (seg_bg.top + seg_bg.bottom) * 0.5;
    let lens_rect = rect_f(cx - pill_w * 0.5, cy - pill_h * 0.5, pill_w, pill_h);
    (lens_rect, in_flight)
}

/// Shared split-button divider X and `(left_rect, right_rect)` for `GlassButtonGroup`.
fn split_button_bounds(rect: D2D_RECT_F, ratio: f32) -> (f32, D2D_RECT_F, D2D_RECT_F) {
    let w = (rect.right - rect.left).max(0.0);
    let h = (rect.bottom - rect.top).max(0.0);
    let split_x = (rect.left + w * ratio.clamp(0.0, 1.0)).round();
    let left_r = rect_f(rect.left, rect.top, (split_x - rect.left).max(0.0), h);
    let right_r = rect_f(split_x, rect.top, (rect.right - split_x).max(0.0), h);
    (split_x, left_r, right_r)
}

fn shell_corner_radius(cfg: &AppConfig) -> f32 {
    if cfg.acrylic_backdrop {
        12.0
    } else if cfg.is_liquid_glass() {
        24.0
    } else {
        16.0
    }
}

fn storage_switch_size(liquid_glass: bool) -> (f32, f32) {
    if liquid_glass {
        (32.0, 18.0)
    } else {
        (34.0, 19.0)
    }
}

fn apply_scroll_delta(scroll_y: f32, max_scroll: f32, delta: f32, step_px: f32) -> f32 {
    if !delta.is_finite() || max_scroll <= 0.0 {
        return 0.0;
    }
    (scroll_y - (delta / 120.0) * step_px).clamp(0.0, max_scroll)
}

fn lerp_rgba(
    a: (f32, f32, f32, f32),
    b: (f32, f32, f32, f32),
    t: f32,
) -> (f32, f32, f32, f32) {
    let t = t.clamp(0.0, 1.0);
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
        a.3 + (b.3 - a.3) * t,
    )
}

pub struct StatsPopupView {
    pub visible: bool,
    pub surface: CompositionSurface,
    d2d_factory: ID2D1Factory1,
    round_stroke: Option<ID2D1StrokeStyle>,
    pub w: f32,
    pub h: f32,
    tab: StatsTab,
    top_procs: Vec<ProcessMemoryRow>,
    pending_kill: Option<(Vec<u32>, String)>,
    mouse_pos: Option<(f32, f32)>,
    pressed_action: Option<StatsAction>,
    hits: Vec<(D2D_RECT_F, StatsAction)>,
    drive_scroll_y: f32,
    max_drive_scroll_y: f32,
    unfold_transform: UnfoldTransform,

    // Liquid Glass spring physics
    open_anim: Spring,
    needs_open_unfold: bool,
    tab_lens_x: Spring,
    tab_hover: Spring,
    metric_hover: [Spring; 3],
    monitor_footer_hover: Spring,
    monitor_footer_press: Spring,
    drives_refresh_hover: Spring,
    drives_refresh_press: Spring,
    storage_scan_hover: Spring,
    storage_scan_press: Spring,
    storage_clean_hover: Spring,
    storage_clean_press: Spring,
    switch_anims: HashMap<CacheCategory, ToggleAnimState>,

    // Typography
    fmt_hdr: IDWriteTextFormat,
    fmt_tab: IDWriteTextFormat,
    fmt_sec: IDWriteTextFormat,
    fmt_metric: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_sub_left: IDWriteTextFormat,
    fmt_tiny_left: IDWriteTextFormat,
    fmt_lbl: IDWriteTextFormat,
    fmt_center: IDWriteTextFormat,
    fmt_tiny_center: IDWriteTextFormat,
    fmt_proc: IDWriteTextFormat,
    fmt_btn_left: IDWriteTextFormat,
    fmt_cta: IDWriteTextFormat,
}

impl StatsPopupView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
        acrylic: bool,
    ) -> windows::core::Result<Self> {
        let pw = (STATS_W as f32 * dpi_scale).round() as u32;
        let ph = (STATS_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }

        let round_stroke = unsafe {
            let props = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
                transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
            };
            gfx.d2d_factory
                .CreateStrokeStyle(&props, None)
                .ok()
                .map(|s| s.into())
        };

        let hover_spring = || Spring::new(0.0, 380.0, 30.0);
        let press_spring = || Spring::new(0.0, 520.0, 34.0);

        Ok(Self {
            visible: false,
            surface,
            d2d_factory: gfx.d2d_factory.clone(),
            round_stroke,
            w: STATS_W as f32,
            h: STATS_H as f32,
            tab: StatsTab::default(),
            top_procs: Vec::new(),
            pending_kill: None,
            mouse_pos: None,
            pressed_action: None,
            hits: Vec::new(),
            drive_scroll_y: 0.0,
            max_drive_scroll_y: 0.0,
            unfold_transform: UnfoldTransform::identity(STATS_W as f32, STATS_H as f32),
            open_anim: Spring::new(1.0, 340.0, 36.0),
            needs_open_unfold: true,
            tab_lens_x: Spring::new(0.0, 360.0, 29.0),
            tab_hover: hover_spring(),
            metric_hover: [hover_spring(), hover_spring(), hover_spring()],
            monitor_footer_hover: hover_spring(),
            monitor_footer_press: press_spring(),
            drives_refresh_hover: hover_spring(),
            drives_refresh_press: press_spring(),
            storage_scan_hover: hover_spring(),
            storage_scan_press: press_spring(),
            storage_clean_hover: hover_spring(),
            storage_clean_press: press_spring(),
            switch_anims: HashMap::new(),
            fmt_hdr: gfx.create_text_format(15.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_tab: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_sec: gfx.create_text_format(10.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_metric: gfx.create_text_format(22.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_sub: gfx.create_text_format(11.0, FontWeight::SemiBold, TextAlign::Right, false)?,
            fmt_sub_left: gfx.create_text_format(
                10.5,
                FontWeight::Normal,
                TextAlign::Left,
                false,
            )?,
            fmt_tiny_left: gfx.create_text_format(
                9.8,
                FontWeight::Normal,
                TextAlign::Left,
                false,
            )?,
            fmt_lbl: gfx.create_text_format(11.8, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_center: gfx.create_text_format(
                11.0,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_tiny_center: gfx.create_text_format(
                9.8,
                FontWeight::SemiBold,
                TextAlign::Center,
                false,
            )?,
            fmt_proc: gfx.create_text_format(11.5, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_btn_left: gfx.create_text_format(
                11.5,
                FontWeight::SemiBold,
                TextAlign::Left,
                false,
            )?,
            fmt_cta: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
        })
    }

    /// Triggers smooth Popover spring unfold (`0.94 -> 1.0` scale, `12px -> 0px` Y).
    pub fn on_open(&mut self) {
        self.open_anim.value = 0.0;
        self.open_anim.velocity = 0.0;
        self.open_anim.target = 1.0;
        self.needs_open_unfold = false;
        let (scale, offset_y, _) = open_unfold_layout(0.0, self.w, self.h);
        self.unfold_transform = UnfoldTransform {
            scale,
            offset_y,
            pivot_x: self.w * 0.5,
            pivot_y: self.h * 0.5,
        };
        self.tab_lens_x
            .snap(if self.tab == StatsTab::Storage { 1.0 } else { 0.0 });
        self.tab_hover.snap(0.0);
        for sp in &mut self.metric_hover {
            sp.snap(0.0);
        }
        self.monitor_footer_hover.snap(0.0);
        self.monitor_footer_press.snap(0.0);
        self.drives_refresh_hover.snap(0.0);
        self.drives_refresh_press.snap(0.0);
        self.storage_scan_hover.snap(0.0);
        self.storage_scan_press.snap(0.0);
        self.storage_clean_hover.snap(0.0);
        self.storage_clean_press.snap(0.0);
        self.drive_scroll_y = 0.0;
        self.max_drive_scroll_y = 0.0;
    }

    pub fn set_tab(&mut self, tab: StatsTab) {
        self.tab = tab;
        self.tab_lens_x.target = if tab == StatsTab::Storage { 1.0 } else { 0.0 };
        self.pressed_action = None;
        self.drive_scroll_y = 0.0;
        self.max_drive_scroll_y = 0.0;
    }

    pub fn clear_input(&mut self) {
        self.pressed_action = None;
        self.mouse_pos = None;
        self.drive_scroll_y = 0.0;
        self.max_drive_scroll_y = 0.0;
        if !self.visible {
            self.needs_open_unfold = true;
        }
    }

    pub fn on_scroll(&mut self, delta: f32) -> bool {
        if self.tab != StatsTab::Storage {
            return false;
        }
        let next = apply_scroll_delta(
            self.drive_scroll_y,
            self.max_drive_scroll_y,
            delta,
            DRIVE_ROW_STRIDE,
        );
        if (next - self.drive_scroll_y).abs() > 0.01 {
            self.drive_scroll_y = next;
            true
        } else {
            false
        }
    }

    pub fn current_tab(&self) -> StatsTab {
        self.tab
    }

    pub fn set_processes(&mut self, procs: Vec<ProcessMemoryRow>) {
        self.top_procs = procs;
    }

    pub fn step_animations(&mut self, dt: f32) -> bool {
        if self.visible && self.needs_open_unfold {
            self.on_open();
        }
        let mut animating = false;

        if self.open_anim.step(dt) {
            animating = true;
        }
        if self.tab_lens_x.step(dt) {
            animating = true;
        }
        if self.tab_hover.step(dt) {
            animating = true;
        }
        for sp in &mut self.metric_hover {
            if sp.step(dt) {
                animating = true;
            }
        }
        for sp in [
            &mut self.monitor_footer_hover,
            &mut self.monitor_footer_press,
            &mut self.drives_refresh_hover,
            &mut self.drives_refresh_press,
            &mut self.storage_scan_hover,
            &mut self.storage_scan_press,
            &mut self.storage_clean_hover,
            &mut self.storage_clean_press,
        ] {
            if sp.step(dt) {
                animating = true;
            }
        }
        for anim in self.switch_anims.values_mut() {
            if anim.step(dt) {
                animating = true;
            }
        }
        animating
    }

    pub fn has_active_animations(&self) -> bool {
        !self.open_anim.is_settled()
            || !self.tab_lens_x.is_settled()
            || !self.tab_hover.is_settled()
            || self.metric_hover.iter().any(|s| !s.is_settled())
            || !self.monitor_footer_hover.is_settled()
            || !self.monitor_footer_press.is_settled()
            || !self.drives_refresh_hover.is_settled()
            || !self.drives_refresh_press.is_settled()
            || !self.storage_scan_hover.is_settled()
            || !self.storage_scan_press.is_settled()
            || !self.storage_clean_hover.is_settled()
            || !self.storage_clean_press.is_settled()
            || self.switch_anims.values().any(|a| !a.is_settled())
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        self.mouse_pos = pos;
        if pos.is_none() {
            self.pressed_action = None;
        }
    }

    pub fn on_mouse_down(&mut self, x: f32, y: f32) {
        self.mouse_pos = Some((x, y));
        let (lx, ly) = self.unfold_transform.to_logical(x, y);
        self.pressed_action = hit_test_rects(&self.hits, lx, ly);
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32) -> Option<StatsAction> {
        let (lx, ly) = self.unfold_transform.to_logical(x, y);
        let pressed = self.pressed_action.take();
        let act = resolve_release_action(pressed, &self.hits, lx, ly);
        match act {
            Some(StatsAction::KillProcess(pids)) => match &self.pending_kill {
                Some((cur_pids, _)) if cur_pids == &pids => {
                    self.pending_kill = None;
                    Some(StatsAction::KillProcess(pids))
                }
                _ => {
                    let name = self
                        .top_procs
                        .iter()
                        .find(|p| p.pids == pids)
                        .map(|p| p.name.clone())
                        .unwrap_or_default();
                    self.pending_kill = Some((pids, name));
                    None
                }
            },
            Some(StatsAction::CancelKill) => {
                self.pending_kill = None;
                None
            }
            other => other,
        }
    }

    /// 真正结束进程后由主流程调用，清掉待确认状态。
    pub fn clear_pending_kill(&mut self) {
        self.pending_kill = None;
    }

    #[allow(dead_code)]
    pub fn on_click(&self, x: f32, y: f32) -> Option<StatsAction> {
        let (lx, ly) = self.unfold_transform.to_logical(x, y);
        hit_test_rects(&self.hits, lx, ly)
    }

    fn is_hovered(&self, rect: D2D_RECT_F) -> bool {
        self.mouse_pos.is_some_and(|(mx, my)| {
            let (lx, ly) = self.unfold_transform.to_logical(mx, my);
            point_in_rect(lx, ly, rect)
        })
    }

    fn is_action_pressed(&self, action: StatsAction) -> bool {
        self.pressed_action == Some(action)
    }

    pub fn render(
        &mut self,
        cfg: &AppConfig,
        snap: &SystemSnapshot,
        battery: &BatteryHealth,
        storage: &StorageSnapshot,
    ) {
        if self.visible && self.needs_open_unfold {
            self.on_open();
        }

        self.hits.clear();
        self.surface.begin_draw();

        let open_t = self.open_anim.value.clamp(0.0, 1.0);
        let (unfold_scale, unfold_y_off, shell_rect) = open_unfold_layout(open_t, self.w, self.h);
        self.unfold_transform = UnfoldTransform {
            scale: unfold_scale,
            offset_y: unfold_y_off,
            pivot_x: self.w * 0.5,
            pivot_y: self.h * 0.5,
        };

        let alpha = if cfg.acrylic_backdrop {
            0.20
        } else {
            cfg.dock_opacity.clamp(0.42, 0.90)
        };
        let base_radius = shell_corner_radius(cfg);
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::ControlCenterTray,
            shell_rect,
            base_radius * unfold_scale,
            alpha,
            false,
        );

        let apply_transform = self.unfold_transform.is_active();
        if apply_transform {
            let mat = Matrix3x2 {
                M11: unfold_scale,
                M12: 0.0,
                M21: 0.0,
                M22: unfold_scale,
                M31: self.unfold_transform.pivot_x * (1.0 - unfold_scale),
                M32: self.unfold_transform.pivot_y * (1.0 - unfold_scale) + unfold_y_off,
            };
            unsafe {
                self.surface.dc.SetTransform(&mat);
            }
        }

        let header = HeaderLayout::new(self.w);
        self.render_header(cfg, &header);

        match self.tab {
            StatsTab::Monitor => self.render_monitor(cfg, snap, battery),
            StatsTab::Storage => self.render_storage(cfg, storage),
        }

        if apply_transform {
            unsafe {
                self.surface.dc.SetTransform(&Matrix3x2::identity());
            }
        }
        self.surface.end_draw();
    }

    /// Airy translucent smoked glass plate (zero harsh white box outlines).
    fn draw_glass_plate(&self, rect: D2D_RECT_F, radius: f32, hover_t: f32) -> D2D_RECT_F {
        let h = hover_t.clamp(0.0, 1.0);
        let draw_rect = if h > 0.002 {
            let scale = 1.0 + 0.018 * h;
            let cx = (rect.left + rect.right) * 0.5;
            let cy = (rect.top + rect.bottom) * 0.5;
            let sw = (rect.right - rect.left) * scale;
            let sh = (rect.bottom - rect.top) * scale;
            rect_f(cx - sw * 0.5, cy - sh * 0.5, sw, sh)
        } else {
            rect
        };

        // Low-contrast smoked dark glass fill: rgba(16, 18, 24, 0.18..0.24)
        self.surface.fill_rounded_rect(
            draw_rect,
            radius,
            (16.0 / 255.0, 18.0 / 255.0, 24.0 / 255.0, 0.18 + 0.06 * h),
        );
        // Whisper-subtle edge definition (never a harsh white card outline)
        self.surface.stroke_rounded_rect(
            draw_rect,
            radius,
            0.75,
            (1.0, 1.0, 1.0, 0.055 + 0.045 * h),
        );
        // Top inner specular hairline sheen (0.08..0.13)
        let sheen_l = draw_rect.left + radius * 0.75;
        let sheen_r = draw_rect.right - radius * 0.75;
        if sheen_r > sheen_l + 4.0 {
            self.surface.draw_line(
                sheen_l,
                draw_rect.top + 0.9,
                sheen_r,
                draw_rect.top + 0.9,
                0.8,
                (1.0, 1.0, 1.0, 0.085 + 0.055 * h),
            );
        }
        draw_rect
    }

    fn render_header(&mut self, cfg: &AppConfig, header: &HeaderLayout) {
        let tokens = ThemeTokens::from_config(cfg);
        let title_str = match self.tab {
            StatsTab::Monitor => "System Monitor",
            StatsTab::Storage => "Storage",
        };
        self.surface.draw_text_themed(
            cfg,
            title_str,
            &self.fmt_hdr,
            header.title,
            if tokens.is_liquid {
                tokens.text_primary
            } else {
                INK_PRIMARY
            },
        );

        let seg_bg = header.switcher_track;
        let seg_hov = self.is_hovered(seg_bg);
        self.tab_hover.target = if seg_hov { 1.0 } else { 0.0 };
        self.tab_lens_x.target = if self.tab == StatsTab::Storage {
            1.0
        } else {
            0.0
        };

        // DarkGlass track capsule matching Control Center's `GlassTabs`
        self.surface
            .fill_rounded_rect(seg_bg, 14.0, (0.06, 0.07, 0.10, 0.34));
        self.surface
            .stroke_rounded_rect(seg_bg, 14.0, 0.9, (1.0, 1.0, 1.0, 0.14));

        let (lens_rect, in_flight) = glass_tabs_lens_geometry(seg_bg, &self.tab_lens_x);
        let lens_r = ((lens_rect.bottom - lens_rect.top) * 0.5).max(1.0);

        // Resting LightGlass pill fades gently while the traveling HLSL lens takes over in flight
        let rest_pill_op = (1.0 - in_flight * 0.72).clamp(0.0, 1.0);
        if rest_pill_op > 0.02 {
            self.surface.draw_glass_button_capsule(
                cfg,
                lens_rect,
                lens_r,
                GlassButtonStyle::LightGlass,
                self.tab_hover.value * 0.7,
                0.0,
                rest_pill_op,
            );
        }

        for (tab, pill, label) in [
            (StatsTab::Monitor, header.tab_monitor, "Monitor"),
            (StatsTab::Storage, header.tab_storage, "Storage"),
        ] {
            let active = self.tab == tab;
            let hov = self.is_hovered(pill);
            if !active && hov {
                self.surface
                    .fill_rounded_rect(pill, 11.0, (1.0, 1.0, 1.0, 0.08));
            }
            let text_col = if active {
                lerp_rgba(LIGHT_GLASS_INK, (1.0, 1.0, 1.0, 0.96), in_flight * 0.75)
            } else if hov {
                (0.96, 0.98, 1.0, 0.94)
            } else {
                (0.84, 0.88, 0.95, 0.82)
            };
            self.surface.draw_text(label, &self.fmt_tab, pill, text_col);
            self.hits.push((pill, StatsAction::SelectTab(tab)));
        }

        // Physical HLSL refracting lens glides across the segmented pill while traveling
        if in_flight > 0.04 {
            self.surface.draw_liquid_lens_over_surface(
                cfg,
                LiquidDropletParams {
                    rect: lens_rect,
                    radius: lens_r,
                    opacity: in_flight,
                    accent_rgb: (0.86, 0.93, 1.0),
                    accent_strength: 0.36,
                    sheer_center: 1.0,
                },
            );
        }
    }

    fn render_monitor(
        &mut self,
        cfg: &AppConfig,
        snap: &SystemSnapshot,
        battery: &BatteryHealth,
    ) {
        self.drive_scroll_y = 0.0;
        self.max_drive_scroll_y = 0.0;
        let layout = MonitorLayout::new(self.w, self.h);

        // Update hover swell targets for CPU / MEMORY / GPU trio
        self.metric_hover[0].target = if self.is_hovered(layout.cpu_card) { 1.0 } else { 0.0 };
        self.metric_hover[1].target = if self.is_hovered(layout.mem_card) { 1.0 } else { 0.0 };
        self.metric_hover[2].target = if self.is_hovered(layout.gpu_card) { 1.0 } else { 0.0 };

        // Row 1: CPU / MEMORY / GPU smoked glass wells
        let ram_detail = if snap.ram_total_gb > 0.1 {
            format!("{:.1} / {:.1} GB", snap.ram_used_gb, snap.ram_total_gb)
        } else {
            "Memory".to_string()
        };

        self.draw_sparkline_card(
            cfg,
            layout.cpu_card,
            "CPU",
            snap.cpu_pct,
            &snap.cpu_history,
            self.metric_hover[0].value,
        );
        self.draw_memory_card(
            cfg,
            layout.mem_card,
            "MEMORY",
            snap.ram_pct,
            &ram_detail,
            self.metric_hover[1].value,
        );
        self.draw_sparkline_card(
            cfg,
            layout.gpu_card,
            "GPU",
            snap.gpu_pct,
            &snap.gpu_history,
            self.metric_hover[2].value,
        );

        // Row 2: Single Clean Battery & System Strip (sole home of uptime metadata)
        self.draw_power_card(cfg, layout.power_card, battery, &snap.uptime_text);

        // Row 3: Top Memory Plate (no duplicate uptime)
        self.draw_glass_plate(layout.proc_card, PLATE_RADIUS, 0.0);
        self.surface
            .draw_text("Top Memory", &self.fmt_lbl, layout.proc_title, INK_PRIMARY);
        self.surface.draw_line(
            layout.proc_card.left + 12.0,
            layout.proc_divider_y,
            layout.proc_card.right - 12.0,
            layout.proc_divider_y,
            0.8,
            (1.0, 1.0, 1.0, 0.065),
        );

        let max_mem = self
            .top_procs
            .iter()
            .take(5)
            .map(|p| p.mem_mb)
            .max()
            .unwrap_or(1)
            .max(1);
        let row_h = 35.0_f32;
        let card_inner_w = (layout.proc_card.right - layout.proc_card.left) - 24.0;
        for (i, proc) in self.top_procs.iter().take(5).enumerate() {
            let ry = layout.proc_rows_top + i as f32 * row_h;
            let row_rect = rect_f(
                layout.proc_card.left + 6.0,
                ry + 1.0,
                (layout.proc_card.right - layout.proc_card.left) - 12.0,
                row_h - 3.0,
            );
            let hov = self.is_hovered(row_rect);
            if hov {
                self.surface
                    .fill_rounded_rect(row_rect, 9.0, (1.0, 1.0, 1.0, 0.065));
            }

            self.surface.draw_text(
                &proc.name,
                &self.fmt_proc,
                rect_f(
                    layout.proc_card.left + 12.0,
                    ry + 4.0,
                    card_inner_w - 86.0,
                    18.0,
                ),
                if hov {
                    (1.0, 1.0, 1.0, 1.0)
                } else {
                    INK_PRIMARY
                },
            );
            let mem_lbl = if proc.mem_mb >= 1024 {
                format!("{:.2} GB", proc.mem_mb as f32 / 1024.0)
            } else {
                format!("{} MB", proc.mem_mb)
            };
            let is_heavy = proc.mem_mb > 600;
            let mem_col = if is_heavy {
                TONE_AMBER
            } else if hov {
                INK_PRIMARY
            } else {
                INK_SECONDARY
            };
            self.surface.draw_text(
                &mem_lbl,
                &self.fmt_sub,
                rect_f(layout.proc_card.right - 74.0, ry + 4.0, 60.0, 18.0),
                mem_col,
            );

            // Per-process stop button (×): terminates the listed PIDs on click.
            let kill_btn = rect_f(layout.proc_card.right - 32.0, ry + 4.0, 26.0, 18.0);
            let kill_hov = self.is_hovered(kill_btn);
            if kill_hov {
                self.surface
                    .fill_rounded_rect(kill_btn, 6.0, (1.0, 0.32, 0.32, 0.18));
            }
            self.surface.draw_text(
                "×",
                &self.fmt_sub,
                kill_btn,
                if kill_hov {
                    (1.0, 0.35, 0.35, 1.0)
                } else {
                    INK_SECONDARY
                },
            );
            self.hits
                .push((kill_btn, StatsAction::KillProcess(proc.pids.clone())));

            // Sleek 5px rounded glowing bar on translucent dark track
            let bar_y = ry + 24.5;
            let bar_x = layout.proc_card.left + 12.0;
            self.surface
                .fill_rounded_rect(rect_f(bar_x, bar_y, card_inner_w, 5.0), 2.5, TRACK_DARK);
            let frac = (proc.mem_mb as f32 / max_mem as f32).clamp(0.05, 1.0);
            let fill_w = (card_inner_w * frac).max(8.0);
            let bar_col = if is_heavy {
                TONE_AMBER
            } else {
                APPLE_BLUE_RGBA
            };
            // Soft subtle glow halo behind active fill
            self.surface.fill_rounded_rect(
                rect_f(bar_x, bar_y - 0.8, fill_w, 6.6),
                3.3,
                (bar_col.0, bar_col.1, bar_col.2, 0.22),
            );
            self.surface
                .fill_rounded_rect(rect_f(bar_x, bar_y, fill_w, 5.0), 2.5, bar_col);
        }

        // 结束进程二次确认条：首次点 × 后在此确认，防误删。
        if let Some((pids, name)) = &self.pending_kill {
            let bar_r = rect_f(
                layout.proc_card.left + 12.0,
                layout.proc_card.bottom - 28.0,
                card_inner_w,
                24.0,
            );
            self.surface
                .fill_rounded_rect(bar_r, 8.0, (1.0, 0.30, 0.30, 0.10));
            let label_w = (bar_r.right - bar_r.left) - 110.0;
            self.surface.draw_text(
                &format!("结束 {name}？"),
                &self.fmt_sub,
                rect_f(bar_r.left + 10.0, bar_r.top, label_w, bar_r.bottom - bar_r.top),
                (0.96, 0.90, 0.92, 0.96),
            );
            let cancel_r = rect_f(bar_r.right - 96.0, bar_r.top + 3.0, 42.0, 18.0);
            let cancel_hov = self.is_hovered(cancel_r);
            self.surface.fill_rounded_rect(
                cancel_r,
                6.0,
                if cancel_hov {
                    (1.0, 1.0, 1.0, 0.14)
                } else {
                    (1.0, 1.0, 1.0, 0.07)
                },
            );
            self.surface
                .draw_text(tr!("Cancel"), &self.fmt_sub, cancel_r, INK_SECONDARY);
            self.hits.push((cancel_r, StatsAction::CancelKill));

            let confirm_r = rect_f(bar_r.right - 48.0, bar_r.top + 3.0, 42.0, 18.0);
            let confirm_hov = self.is_hovered(confirm_r);
            self.surface.fill_rounded_rect(
                confirm_r,
                6.0,
                if confirm_hov {
                    (0.94, 0.26, 0.28, 0.95)
                } else {
                    (0.88, 0.24, 0.26, 0.78)
                },
            );
            self.surface.draw_text(
                tr!("End"),
                &self.fmt_sub,
                confirm_r,
                (1.0, 0.96, 0.96, 1.0),
            );
            self.hits
                .push((confirm_r, StatsAction::KillProcess(pids.clone())));
        }

        // Footer: Unified DarkGlass `GlassButtonGroup` ("Press & Swell") — Task Manager | Resource Monitor
        self.render_monitor_footer(cfg, &layout);
    }

    fn render_monitor_footer(&mut self, cfg: &AppConfig, layout: &MonitorLayout) {
        let group_r = layout.footer_group;
        let tm_r = layout.task_manager_btn;
        let rm_r = layout.resource_monitor_btn;
        let pq_r = layout.print_queue_btn;
        let group_w = group_r.right - group_r.left;
        let group_h = group_r.bottom - group_r.top;
        let btn_r = group_h * 0.5;

        let tm_hov = self.is_hovered(tm_r);
        let rm_hov = self.is_hovered(rm_r);
        let pq_hov = self.is_hovered(pq_r);
        let grp_hov = tm_hov || rm_hov || pq_hov;
        let grp_press = self.is_action_pressed(StatsAction::OpenTaskManager)
            || self.is_action_pressed(StatsAction::OpenResourceMonitor)
            || self.is_action_pressed(StatsAction::ClearPrintQueue);

        self.monitor_footer_hover.target = if grp_hov { 1.0 } else { 0.0 };
        self.monitor_footer_press.target = if grp_press { 1.0 } else { 0.0 };
        let hov_t = self.monitor_footer_hover.value.clamp(0.0, 1.0);
        let press_t = self.monitor_footer_press.value.clamp(0.0, 1.0);

        self.surface.draw_glass_button_capsule(
            cfg,
            group_r,
            btn_r,
            GlassButtonStyle::DarkGlass,
            hov_t,
            press_t,
            1.0,
        );

        let scale = 1.0 + 0.025 * hov_t - 0.020 * press_t;
        let gcx = (group_r.left + group_r.right) * 0.5;
        let gcy = (group_r.top + group_r.bottom) * 0.5;
        let sw = group_w * scale;
        let sh = group_h * scale;
        let scaled_grp = rect_f(gcx - sw * 0.5, gcy - sh * 0.5, sw, sh);
        let scaled_rad = (btn_r * scale).clamp(0.0, sh * 0.5);

        // Per-third subtle specular hover highlight inside unified GlassButtonGroup
        if hov_t > 0.02 && grp_hov {
            let clipped = self.surface.push_rounded_clip(scaled_grp, scaled_rad);
            for (r, hover) in [(tm_r, tm_hov), (rm_r, rm_hov), (pq_r, pq_hov)] {
                if !hover {
                    continue;
                }
                self.surface.fill_rounded_rect(
                    rect_f(r.left, scaled_grp.top, (r.right - r.left).max(0.0), sh),
                    0.0,
                    (1.0, 1.0, 1.0, 0.11 * hov_t),
                );
            }
            if clipped {
                self.surface.pop_rounded_clip();
            }
        }

        // Crisp 1px vertical inner glass hairlines separating thirds
        for x in [layout.footer_split_x, layout.footer_split_2_x] {
            self.surface.draw_line(
                x,
                scaled_grp.top + 8.0,
                x,
                scaled_grp.bottom - 8.0,
                1.0,
                (1.0, 1.0, 1.0, 0.18),
            );
        }

        let ic = (0.94, 0.96, 1.0, 0.96);
        let draw_third = |popup: &mut Self,
                          rect: D2D_RECT_F,
                          kind: u8,
                          label: &str,
                          action: StatsAction| {
            let bw = rect.right - rect.left;
            let label_w = label.chars().count() as f32 * 8.6;
            let content_w = 17.0 + label_w;
            let content_x = rect.left + ((bw - content_w) * 0.5).max(6.0);
            match kind {
                0 => popup.draw_grid_activity_icon(content_x + 5.0, gcy, ic),
                1 => popup.draw_gauge_icon(content_x + 6.0, gcy, ic),
                _ => popup.draw_clean_icon(content_x + 6.0, gcy, ic),
            }
            popup.surface.draw_text(
                label,
                &popup.fmt_btn_left,
                rect_f(
                    content_x + 17.0,
                    scaled_grp.top,
                    (rect.right - (content_x + 17.0) - 4.0).max(20.0),
                    sh,
                ),
                INK_PRIMARY,
            );
            popup.hits.push((rect, action));
        };

        draw_third(self, tm_r, 0, "Task Manager", StatsAction::OpenTaskManager);
        draw_third(self, rm_r, 1, "Resource Monitor", StatsAction::OpenResourceMonitor);
        draw_third(self, pq_r, 2, "Clear Print Queue", StatsAction::ClearPrintQueue);
    }

    fn draw_sparkline_card(
        &self,
        _cfg: &AppConfig,
        card: D2D_RECT_F,
        title: &str,
        pct: u32,
        history: &[u32],
        hover_t: f32,
    ) {
        let drawn = self.draw_glass_plate(card, PLATE_RADIUS, hover_t);
        let inner_w = (drawn.right - drawn.left) - 20.0;
        self.surface.draw_text(
            title,
            &self.fmt_sec,
            rect_f(drawn.left + 10.0, drawn.top + 9.0, inner_w, 14.0),
            INK_SECONDARY,
        );
        self.surface.draw_text(
            &format!("{pct}%"),
            &self.fmt_metric,
            rect_f(drawn.left + 10.0, drawn.top + 23.0, inner_w, 28.0),
            load_headline_color(pct),
        );

        let sx = drawn.left + 10.0;
        let sh = 28.0_f32;
        let sy = drawn.bottom - 10.0 - sh;
        let spark_rect = rect_f(sx, sy, inner_w, sh);
        let stroke_col = load_accent_color(pct, ACCENT_SKY);
        self.draw_filled_sparkline(spark_rect, pct, history, stroke_col);
    }

    /// Renders a smooth filled-area sparkline with a soft vertical translucent gradient
    /// underneath the crisp rounded curve stroke + luminous latest-sample dot.
    fn draw_filled_sparkline(
        &self,
        rect: D2D_RECT_F,
        pct: u32,
        history: &[u32],
        stroke_col: (f32, f32, f32, f32),
    ) {
        let w = (rect.right - rect.left).max(1.0);
        let h = (rect.bottom - rect.top).max(1.0);
        let base_y = rect.bottom;
        let usable_h = (h - 5.0).max(2.0);

        // Whisper baseline
        self.surface.draw_line(
            rect.left,
            base_y,
            rect.right,
            base_y,
            0.8,
            (1.0, 1.0, 1.0, 0.08),
        );

        let pts: Vec<D2D_POINT_2F> = if history.len() >= 2 {
            let step = w / (history.len() - 1) as f32;
            history
                .iter()
                .enumerate()
                .map(|(i, &v)| D2D_POINT_2F {
                    x: rect.left + i as f32 * step,
                    y: base_y - (v.min(100) as f32 / 100.0) * usable_h - 2.0,
                })
                .collect()
        } else {
            let y = base_y - (pct.min(100) as f32 / 100.0) * usable_h - 2.0;
            vec![
                D2D_POINT_2F { x: rect.left, y },
                D2D_POINT_2F { x: rect.right, y },
            ]
        };

        if pts.len() < 2 {
            return;
        }

        unsafe {
            // 1. Filled vertical translucent gradient area beneath curve
            if let Ok(area_path) = self.d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = area_path.Open() {
                    sink.BeginFigure(
                        D2D_POINT_2F {
                            x: pts[0].x,
                            y: base_y,
                        },
                        D2D1_FIGURE_BEGIN_FILLED,
                    );
                    sink.AddLine(pts[0]);
                    add_smooth_curve_segments(&sink, &pts);
                    let last = pts[pts.len() - 1];
                    sink.AddLine(D2D_POINT_2F {
                        x: last.x,
                        y: base_y,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    if sink.Close().is_ok() {
                        let stops = [
                            D2D1_GRADIENT_STOP {
                                position: 0.0,
                                color: D2D1_COLOR_F {
                                    r: stroke_col.0,
                                    g: stroke_col.1,
                                    b: stroke_col.2,
                                    a: 0.32,
                                },
                            },
                            D2D1_GRADIENT_STOP {
                                position: 0.72,
                                color: D2D1_COLOR_F {
                                    r: stroke_col.0,
                                    g: stroke_col.1,
                                    b: stroke_col.2,
                                    a: 0.08,
                                },
                            },
                            D2D1_GRADIENT_STOP {
                                position: 1.0,
                                color: D2D1_COLOR_F {
                                    r: stroke_col.0,
                                    g: stroke_col.1,
                                    b: stroke_col.2,
                                    a: 0.0,
                                },
                            },
                        ];
                        if let Ok(stop_col) = self.surface.dc.CreateGradientStopCollection(
                            &stops,
                            D2D1_COLOR_SPACE_SRGB,
                            D2D1_COLOR_SPACE_SRGB,
                            D2D1_BUFFER_PRECISION_8BPC_UNORM,
                            D2D1_EXTEND_MODE_CLAMP,
                            D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                        ) {
                            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                                startPoint: D2D_POINT_2F {
                                    x: rect.left,
                                    y: rect.top,
                                },
                                endPoint: D2D_POINT_2F {
                                    x: rect.left,
                                    y: base_y,
                                },
                            };
                            if let Ok(grad) = self.surface.dc.CreateLinearGradientBrush(
                                &props,
                                None,
                                &stop_col,
                            ) {
                                self.surface.dc.FillGeometry(&area_path, &grad, None);
                            }
                        }
                    }
                }
            }

            // 2. Crisp smooth curve stroke
            if let Ok(line_path) = self.d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = line_path.Open() {
                    sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
                    add_smooth_curve_segments(&sink, &pts);
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    if sink.Close().is_ok() {
                        if let Some(b) = self.surface.brush(
                            stroke_col.0,
                            stroke_col.1,
                            stroke_col.2,
                            stroke_col.3,
                        ) {
                            self.surface.dc.DrawGeometry(
                                &line_path,
                                &b,
                                1.7,
                                self.round_stroke.as_ref(),
                            );
                        }
                    }
                }
            }
        }

        // 3. Subtle luminous live-point halo on the latest sample
        if let Some(last) = pts.last() {
            self.surface.fill_ellipse(
                last.x,
                last.y,
                3.4,
                3.4,
                (stroke_col.0, stroke_col.1, stroke_col.2, 0.28),
            );
            self.surface
                .fill_ellipse(last.x, last.y, 1.8, 1.8, (1.0, 1.0, 1.0, 0.95));
        }
    }

    fn draw_memory_card(
        &self,
        _cfg: &AppConfig,
        card: D2D_RECT_F,
        title: &str,
        pct: u32,
        detail: &str,
        hover_t: f32,
    ) {
        let drawn = self.draw_glass_plate(card, PLATE_RADIUS, hover_t);
        let inner_w = (drawn.right - drawn.left) - 20.0;
        self.surface.draw_text(
            title,
            &self.fmt_sec,
            rect_f(drawn.left + 10.0, drawn.top + 9.0, inner_w, 14.0),
            INK_SECONDARY,
        );
        self.surface.draw_text(
            &format!("{pct}%"),
            &self.fmt_metric,
            rect_f(drawn.left + 10.0, drawn.top + 23.0, inner_w, 28.0),
            load_headline_color(pct),
        );

        let bar_h = 6.0_f32;
        let bar_y = drawn.bottom - 10.0 - bar_h;
        self.surface.draw_text(
            detail,
            &self.fmt_tiny_left,
            rect_f(drawn.left + 10.0, bar_y - 17.0, inner_w, 14.0),
            INK_SECONDARY,
        );

        let track = rect_f(drawn.left + 10.0, bar_y, inner_w, bar_h);
        self.surface.fill_rounded_rect(track, 3.0, TRACK_DARK);
        if pct > 0 {
            let fill_w = (inner_w * (pct.min(100) as f32 / 100.0)).max(6.0);
            let fill_col = load_accent_color(pct, ACCENT_SKY);
            self.surface.fill_rounded_rect(
                rect_f(track.left, track.top - 0.6, fill_w, bar_h + 1.2),
                3.6,
                (fill_col.0, fill_col.1, fill_col.2, 0.22),
            );
            self.surface
                .fill_rounded_rect(rect_f(track.left, track.top, fill_w, bar_h), 3.0, fill_col);
        }
    }

    fn draw_power_card(
        &self,
        _cfg: &AppConfig,
        card: D2D_RECT_F,
        battery: &BatteryHealth,
        uptime_text: &str,
    ) {
        self.draw_glass_plate(card, PLATE_RADIUS, 0.0);

        if !battery.has_battery {
            let mid_y = (card.top + card.bottom) * 0.5;
            self.draw_ac_plug_icon(card.left + 20.0, mid_y, ACCENT_PLATINUM);
            let (ac_rect, uptime_rect) = ac_power_label_rects(card);
            self.surface
                .draw_text("AC Power", &self.fmt_lbl, ac_rect, INK_PRIMARY);
            let right_label = if uptime_text.is_empty() {
                "System Uptime".to_string()
            } else {
                format!("Up {uptime_text}")
            };
            self.surface
                .draw_text(&right_label, &self.fmt_sub, uptime_rect, INK_SECONDARY);
            return;
        }

        let bar_col = if battery.percent <= 15 && !battery.charging && !battery.ac_online {
            TONE_CORAL
        } else if battery.percent <= 25 && !battery.charging && !battery.ac_online {
            TONE_AMBER
        } else if battery.charging {
            TONE_EMERALD
        } else {
            APPLE_BLUE_RGBA
        };

        // Top-left: Battery vector glyph + bold percentage + status
        let bx = card.left + 12.0;
        let by = card.top + 13.5;
        let icon_col = if battery.percent <= 15 && !battery.charging && !battery.ac_online {
            TONE_CORAL
        } else {
            INK_PRIMARY
        };
        self.surface
            .stroke_rounded_rect(rect_f(bx, by, 18.0, 10.5), 2.5, 1.3, icon_col);
        self.surface
            .fill_rounded_rect(rect_f(bx + 18.8, by + 3.0, 2.0, 4.5), 0.9, icon_col);
        let inner_fill = ((battery.percent.min(100) as f32 / 100.0) * 13.5).max(1.5);
        self.surface
            .fill_rounded_rect(rect_f(bx + 2.2, by + 2.2, inner_fill, 6.1), 1.2, bar_col);
        if battery.charging || battery.ac_online {
            let bolt = (0.98, 0.99, 1.0, 0.98);
            self.surface
                .draw_line(bx + 10.0, by - 1.5, bx + 7.5, by + 5.2, 1.35, bolt);
            self.surface
                .draw_line(bx + 7.5, by + 5.2, bx + 11.2, by + 5.2, 1.35, bolt);
            self.surface
                .draw_line(bx + 11.2, by + 5.2, bx + 8.8, by + 11.8, 1.35, bolt);
        }

        self.surface.draw_text(
            &format!("{}%", battery.percent),
            &self.fmt_lbl,
            rect_f(bx + 26.0, card.top + 9.5, 42.0, 18.0),
            INK_PRIMARY,
        );

        let status = if battery.charging {
            "Charging".to_string()
        } else if battery.ac_online {
            "Plugged In".to_string()
        } else if let Some(secs) = battery.life_secs {
            let mins = secs / 60;
            let h = mins / 60;
            let m = mins % 60;
            if h > 0 {
                format!("{h}h {m}m left")
            } else {
                format!("{m}m left")
            }
        } else {
            "On Battery".to_string()
        };
        self.surface.draw_text(
            &status,
            &self.fmt_sub_left,
            rect_f(bx + 68.0, card.top + 10.0, 120.0, 17.0),
            INK_SECONDARY,
        );

        // Top-right: sleek tinted glass health pill (soft translucent coral/amber/emerald glass)
        if let Some(hp) = battery.health_pct {
            let h_col = battery_health_color(hp);
            let (pill_w, text) = if battery.packs_partial {
                (106.0, format!("Pack 1 {hp}%"))
            } else {
                (84.0, format!("Health {hp}%"))
            };
            let pill = rect_f(card.right - 12.0 - pill_w, card.top + 9.5, pill_w, 19.0);
            self.surface
                .fill_rounded_rect(pill, 9.5, (h_col.0, h_col.1, h_col.2, 0.16));
            self.surface
                .stroke_rounded_rect(pill, 9.5, 0.8, (h_col.0, h_col.1, h_col.2, 0.30));
            self.surface
                .draw_text(&text, &self.fmt_tiny_center, pill, h_col);
        }

        // Middle metadata: cycles · Up ... (only shown here!)
        let meta = format_battery_meta(battery, uptime_text);
        if !meta.is_empty() {
            self.surface.draw_text(
                &meta,
                &self.fmt_tiny_left,
                rect_f(bx, card.top + 30.0, (card.right - card.left) - 24.0, 15.0),
                (INK_SECONDARY.0, INK_SECONDARY.1, INK_SECONDARY.2, 0.86),
            );
        }

        // Bottom: sleek 6px rounded charge bar
        let bar_x = card.left + 12.0;
        let bar_w = (card.right - card.left) - 24.0;
        let bar_y = card.bottom - 13.0;
        self.surface
            .fill_rounded_rect(rect_f(bar_x, bar_y, bar_w, 6.0), 3.0, TRACK_DARK);
        let fill_w = (bar_w * (battery.percent.min(100) as f32 / 100.0)).max(6.0);
        self.surface.fill_rounded_rect(
            rect_f(bar_x, bar_y - 0.6, fill_w, 7.2),
            3.6,
            (bar_col.0, bar_col.1, bar_col.2, 0.22),
        );
        self.surface
            .fill_rounded_rect(rect_f(bar_x, bar_y, fill_w, 6.0), 3.0, bar_col);
    }

    fn render_storage(&mut self, cfg: &AppConfig, storage: &StorageSnapshot) {
        let cat_count = storage.categories.len().min(5);
        let layout = StorageLayout::new(
            self.w,
            self.h,
            storage.drives.len(),
            cat_count,
            self.drive_scroll_y,
            cfg.is_liquid_glass(),
        );
        self.max_drive_scroll_y = layout.drives_max_scroll;
        self.drive_scroll_y = self.drive_scroll_y.clamp(0.0, self.max_drive_scroll_y);

        // 1. Drives Section Header + Icon-Only Refresh GlassButton (`26x26` circular DarkGlass)
        self.surface
            .draw_text("DRIVES", &self.fmt_sec, layout.drives_title, INK_SECONDARY);

        let refresh_hov = self.is_hovered(layout.refresh_btn);
        let refresh_press = self.is_action_pressed(StatsAction::RefreshDrivesIcon);
        self.drives_refresh_hover.target = if refresh_hov { 1.0 } else { 0.0 };
        self.drives_refresh_press.target = if refresh_press { 1.0 } else { 0.0 };
        self.surface.draw_glass_button_capsule(
            cfg,
            layout.refresh_btn,
            13.0,
            GlassButtonStyle::DarkGlass,
            self.drives_refresh_hover.value,
            self.drives_refresh_press.value,
            1.0,
        );
        let refresh_col = if storage.scanning {
            APPLE_BLUE_RGBA
        } else if refresh_hov {
            (1.0, 1.0, 1.0, 0.98)
        } else {
            (0.90, 0.93, 0.98, 0.92)
        };
        self.draw_refresh_icon(
            (layout.refresh_btn.left + layout.refresh_btn.right) * 0.5,
            (layout.refresh_btn.top + layout.refresh_btn.bottom) * 0.5,
            refresh_col,
        );
        self.hits
            .push((layout.refresh_btn, StatsAction::RefreshDrivesIcon));

        // Drives Unified Smoked Glass Plate
        self.draw_glass_plate(layout.drives_card, PLATE_RADIUS, 0.0);
        if storage.drives.is_empty() {
            let empty_msg = if storage.scanning {
                "Scanning drives..."
            } else {
                "Click Rescan to inspect drives"
            };
            self.surface
                .draw_text(empty_msg, &self.fmt_center, layout.drives_empty, INK_SECONDARY);
        } else {
            let clipped = self
                .surface
                .push_rounded_clip(layout.drives_card, PLATE_RADIUS);
            for (drive, row) in storage.drives.iter().zip(&layout.drive_rows) {
                if row.bar_track.bottom < layout.drives_card.top
                    || row.badge.top > layout.drives_card.bottom
                {
                    continue;
                }
                let badge_text = drive.letter.trim_end_matches('\\');
                self.surface
                    .fill_rounded_rect(row.badge, 5.5, (1.0, 1.0, 1.0, 0.10));
                self.surface
                    .stroke_rounded_rect(row.badge, 5.5, 0.7, (1.0, 1.0, 1.0, 0.14));
                self.surface
                    .draw_text(badge_text, &self.fmt_tiny_center, row.badge, INK_PRIMARY);

                let vol_name = if drive.label.is_empty() {
                    "Local Disk"
                } else {
                    &drive.label
                };
                self.surface.draw_text(
                    vol_name,
                    &self.fmt_sub_left,
                    row.label,
                    (0.90, 0.93, 0.98, 0.94),
                );

                let pct = drive.used_pct().min(100);
                let capacity = format!(
                    "{} free / {}",
                    format_bytes(drive.free_bytes),
                    format_bytes(drive.total_bytes)
                );
                self.surface
                    .draw_text(&capacity, &self.fmt_sub, row.capacity, INK_SECONDARY);

                self.surface
                    .fill_rounded_rect(row.bar_track, 3.0, TRACK_DARK);
                if pct > 0 {
                    let track_w = row.bar_track.right - row.bar_track.left;
                    let fill_w = (track_w * (pct as f32 / 100.0)).max(6.0);
                    let bar_col = drive_bar_color(pct);
                    self.surface.fill_rounded_rect(
                        rect_f(
                            row.bar_track.left,
                            row.bar_track.top - 0.6,
                            fill_w,
                            (row.bar_track.bottom - row.bar_track.top) + 1.2,
                        ),
                        3.6,
                        (bar_col.0, bar_col.1, bar_col.2, 0.22),
                    );
                    self.surface.fill_rounded_rect(
                        rect_f(
                            row.bar_track.left,
                            row.bar_track.top,
                            fill_w,
                            row.bar_track.bottom - row.bar_track.top,
                        ),
                        3.0,
                        bar_col,
                    );
                }
            }
            if clipped {
                self.surface.pop_rounded_clip();
            }
            if let Some(thumb) = layout.drive_scrollbar {
                self.surface.fill_rounded_rect(
                    thumb,
                    1.5,
                    (1.0, 1.0, 1.0, if cfg.is_liquid_glass() { 0.28 } else { 0.22 }),
                );
            }
        }

        // 2. Cleanable Caches Section Header + Live Total Reclaimable Pill
        self.surface.draw_text(
            "RECLAIMABLE CACHE",
            &self.fmt_sec,
            layout.caches_title,
            INK_SECONDARY,
        );

        let badge_text = format_reclaim_badge(storage);
        let (badge_fill, badge_rim, badge_ink) = if storage.last_freed_bytes.is_some()
            && !storage.cleaning
            && !storage.scanning
        {
            (
                (TONE_EMERALD.0, TONE_EMERALD.1, TONE_EMERALD.2, 0.16),
                (TONE_EMERALD.0, TONE_EMERALD.1, TONE_EMERALD.2, 0.30),
                TONE_EMERALD,
            )
        } else if storage.scanning || storage.cleaning {
            (
                (APPLE_BLUE_RGBA.0, APPLE_BLUE_RGBA.1, APPLE_BLUE_RGBA.2, 0.16),
                (APPLE_BLUE_RGBA.0, APPLE_BLUE_RGBA.1, APPLE_BLUE_RGBA.2, 0.30),
                ACCENT_SKY,
            )
        } else {
            (
                (16.0 / 255.0, 18.0 / 255.0, 24.0 / 255.0, 0.26),
                (1.0, 1.0, 1.0, 0.10),
                INK_PRIMARY,
            )
        };
        self.surface
            .fill_rounded_rect(layout.reclaim_badge, 10.0, badge_fill);
        self.surface
            .stroke_rounded_rect(layout.reclaim_badge, 10.0, 0.75, badge_rim);
        self.surface
            .draw_text(&badge_text, &self.fmt_tiny_center, layout.reclaim_badge, badge_ink);

        // Cleanable Caches Unified Smoked Glass Plate
        self.draw_glass_plate(layout.caches_card, PLATE_RADIUS, 0.0);
        if storage.categories.is_empty() {
            let empty_msg = if storage.scanning {
                "Scanning reclaimable caches..."
            } else {
                "Tap Rescan to inspect safe caches"
            };
            self.surface
                .draw_text(empty_msg, &self.fmt_center, layout.caches_empty, INK_SECONDARY);
        } else {
            for (i, (info, row)) in storage
                .categories
                .iter()
                .take(5)
                .zip(&layout.category_rows)
                .enumerate()
            {
                if i > 0 {
                    self.surface.draw_line(
                        layout.caches_card.left + 14.0,
                        row.bounds.top - 1.0,
                        layout.caches_card.right - 14.0,
                        row.bounds.top - 1.0,
                        0.75,
                        (1.0, 1.0, 1.0, 0.06),
                    );
                }

                let hov = !storage.cleaning && self.is_hovered(row.bounds);
                if hov {
                    self.surface
                        .fill_rounded_rect(row.bounds, 10.0, (1.0, 1.0, 1.0, 0.065));
                }

                // Liquid Glass `GlassSwitch` (`32x18px`) with spring knob + HLSL refracting droplet
                self.draw_glass_switch(cfg, row.switch, info.category, info.selected, hov);

                let label_alpha = if info.selected { 0.98 } else { 0.70 };
                let sub_alpha = if info.selected { 0.86 } else { 0.56 };
                self.surface.draw_text(
                    info.category.label(),
                    &self.fmt_lbl,
                    row.label,
                    (INK_PRIMARY.0, INK_PRIMARY.1, INK_PRIMARY.2, label_alpha),
                );
                let subtitle =
                    if info.category == CacheCategory::RecycleBin && info.item_count > 0 {
                        format!("{} · {} items", info.category.subtitle(), info.item_count)
                    } else {
                        info.category.subtitle().to_string()
                    };
                self.surface.draw_text(
                    &subtitle,
                    &self.fmt_tiny_left,
                    row.subtitle,
                    (INK_SECONDARY.0, INK_SECONDARY.1, INK_SECONDARY.2, sub_alpha),
                );

                let size_col = if info.bytes == 0 {
                    (0.70, 0.74, 0.82, 0.72)
                } else if info.selected {
                    INK_PRIMARY
                } else {
                    INK_SECONDARY
                };
                self.surface
                    .draw_text(&format_bytes(info.bytes), &self.fmt_sub, row.size, size_col);

                self.hits
                    .push((row.bounds, StatsAction::ToggleCacheCategory(info.category)));
            }
        }

        // 3. Storage Footer — Unified Action Row (Icon-Only Rescan + Luminous `Clean · XXX MB` CTA)
        let selected_bytes = storage_selected_bytes(storage);
        let scan_enabled = !storage.scanning && !storage.cleaning;
        let scan_hov = scan_enabled && self.is_hovered(layout.scan_btn);
        let scan_press = scan_enabled && self.is_action_pressed(StatsAction::ScanStorageButton);
        self.storage_scan_hover.target = if scan_hov { 1.0 } else { 0.0 };
        self.storage_scan_press.target = if scan_press { 1.0 } else { 0.0 };

        let scan_r = (layout.scan_btn.bottom - layout.scan_btn.top) * 0.5;
        self.surface.draw_glass_button_capsule(
            cfg,
            layout.scan_btn,
            scan_r,
            GlassButtonStyle::DarkGlass,
            self.storage_scan_hover.value,
            self.storage_scan_press.value,
            if scan_enabled { 1.0 } else { 0.55 },
        );
        let scan_icon_col = if storage.scanning {
            APPLE_BLUE_RGBA
        } else if scan_enabled {
            (0.95, 0.97, 1.0, 0.96)
        } else {
            (0.68, 0.72, 0.80, 0.52)
        };
        self.draw_radar_rescan_icon(
            (layout.scan_btn.left + layout.scan_btn.right) * 0.5,
            (layout.scan_btn.top + layout.scan_btn.bottom) * 0.5,
            scan_icon_col,
        );
        if scan_enabled {
            self.hits
                .push((layout.scan_btn, StatsAction::ScanStorageButton));
        }

        let clean_enabled = can_clean_storage(storage, selected_bytes);
        let clean_hov = clean_enabled && self.is_hovered(layout.clean_btn);
        let clean_press =
            clean_enabled && self.is_action_pressed(StatsAction::CleanSelectedCaches);
        self.storage_clean_hover.target = if clean_hov { 1.0 } else { 0.0 };
        self.storage_clean_press.target = if clean_press { 1.0 } else { 0.0 };

        let clean_r = (layout.clean_btn.bottom - layout.clean_btn.top) * 0.5;
        let (clean_style, clean_op, clean_ink) = if clean_enabled {
            (
                GlassButtonStyle::TintedGlass {
                    r: 28,
                    g: 132,
                    b: 255,
                },
                1.0,
                (1.0, 1.0, 1.0, 0.99),
            )
        } else {
            (
                GlassButtonStyle::DarkGlass,
                0.62,
                (0.72, 0.76, 0.84, 0.58),
            )
        };
        self.surface.draw_glass_button_capsule(
            cfg,
            layout.clean_btn,
            clean_r,
            clean_style,
            self.storage_clean_hover.value,
            self.storage_clean_press.value,
            clean_op,
        );

        let cta_label = format_clean_cta_label(storage, selected_bytes);
        let cta_w = layout.clean_btn.right - layout.clean_btn.left;
        let cta_h = layout.clean_btn.bottom - layout.clean_btn.top;
        let est_text_w = (cta_label.chars().count() as f32 * 6.5).min(cta_w - 44.0);
        let group_start_x =
            layout.clean_btn.left + ((cta_w - (16.0 + est_text_w)) * 0.5).max(16.0);
        let cta_cy = (layout.clean_btn.top + layout.clean_btn.bottom) * 0.5;
        self.draw_clean_icon(group_start_x + 5.0, cta_cy, clean_ink);
        self.surface.draw_text(
            &cta_label,
            &self.fmt_cta,
            rect_f(
                group_start_x + 17.0,
                layout.clean_btn.top,
                (layout.clean_btn.right - (group_start_x + 17.0) - 10.0).max(24.0),
                cta_h,
            ),
            clean_ink,
        );
        if clean_enabled {
            self.hits
                .push((layout.clean_btn, StatsAction::CleanSelectedCaches));
        }
    }

    /// Renders a theme-aware switch: `liquidglass.onemorethink.dev` `GlassSwitch` (`32x18px`) with
    /// spring knob glide + HLSL refracting crystal droplet in Liquid Glass, or a `34x19px`
    /// monochrome obsidian/brushed-platinum switch (`DESIGN.md`) in Smoked Obsidian.
    fn draw_glass_switch(
        &mut self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        category: CacheCategory,
        selected: bool,
        hovered: bool,
    ) {
        let target = if selected { 1.0 } else { 0.0 };
        let anim = self
            .switch_anims
            .entry(category)
            .or_insert_with(|| ToggleAnimState::new(target));
        if (anim.pos.target - target).abs() > 0.5 {
            anim.morph.target = 1.0;
        }
        anim.pos.target = target;

        let t = anim.pos.value.clamp(0.0, 1.0);
        let morph = anim.morph.value.clamp(0.0, 1.0);
        let stretch_x = ((anim.pos.velocity * 14.0).abs() / 260.0).clamp(0.0, 0.30);

        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        let is_liquid = cfg.is_liquid_glass();

        if !is_liquid {
            let pill_r = h * 0.5;
            let off_col = if hovered {
                (0.075, 0.080, 0.100, 0.90)
            } else {
                (0.045, 0.050, 0.068, 0.84)
            };
            let on_col = (0.62, 0.65, 0.71, 0.94);
            self.surface
                .fill_rounded_rect(rect, pill_r, lerp_rgba(off_col, on_col, t));
            if t > 0.02 {
                self.surface.draw_line(
                    rect.left + pill_r * 0.75,
                    rect.top + 1.1,
                    rect.right - pill_r * 0.75,
                    rect.top + 1.1,
                    0.8,
                    (1.0, 1.0, 1.0, 0.26 * t),
                );
            }
            self.surface.stroke_rounded_rect(
                rect,
                pill_r,
                0.85,
                (0.88, 0.91, 0.96, 0.24 + 0.16 * t + 0.10 * morph),
            );

            let knob_r = (h * 0.5 - 2.6).max(5.5);
            let knob_cx = rect.left + h * 0.5 + t * (w - h);
            let knob_cy = (rect.top + rect.bottom) * 0.5;
            self.surface.fill_ellipse(
                knob_cx,
                knob_cy + 0.7,
                knob_r + 0.2,
                knob_r + 0.2,
                (0.02, 0.025, 0.04, 0.30),
            );
            self.surface.fill_ellipse(
                knob_cx,
                knob_cy,
                knob_r,
                knob_r,
                lerp_rgba((0.82, 0.85, 0.90, 0.96), (0.98, 0.99, 1.0, 0.99), t),
            );
            return;
        }

        let swell = morph * 0.9;
        let pill = rect_f(
            rect.left - swell * 0.5,
            rect.top - swell * 0.5,
            w + swell,
            h + swell,
        );
        let pill_r = (h + swell) * 0.5;

        let off_col = if hovered {
            (1.0, 1.0, 1.0, 0.22)
        } else {
            (1.0, 1.0, 1.0, 0.14)
        };
        self.surface
            .fill_rounded_rect(pill, pill_r, lerp_rgba(off_col, APPLE_BLUE_RGBA, t));
        self.surface.stroke_rounded_rect(
            pill,
            pill_r,
            0.8,
            (1.0, 1.0, 1.0, 0.16 + 0.18 * morph),
        );

        let knob_cx = rect.left + 9.0 + t * (w - 18.0);
        let knob_cy = (rect.top + rect.bottom) * 0.5;
        let disc_a = (1.0 - morph * 1.15).clamp(0.0, 1.0);
        if disc_a > 0.01 {
            self.surface.fill_ellipse(
                knob_cx,
                knob_cy + 0.7,
                6.6,
                6.6,
                (0.0, 0.0, 0.02, 0.22 * disc_a),
            );
            self.surface.fill_ellipse(
                knob_cx,
                knob_cy,
                6.5,
                6.5,
                (0.98, 0.99, 1.0, 0.98 * disc_a),
            );
        }

        if morph > 0.04 {
            let rx = (6.8 + morph * 4.2) * (1.0 + stretch_x);
            let ry = (6.8 + morph * 2.5) / (1.0 + stretch_x * 0.55);
            let drop_rect = rect_f(knob_cx - rx, knob_cy - ry, rx * 2.0, ry * 2.0);
            self.surface.draw_liquid_lens_over_surface(
                cfg,
                LiquidDropletParams {
                    rect: drop_rect,
                    radius: ry.min(rx),
                    opacity: morph,
                    accent_rgb: APPLE_BLUE_RGB,
                    accent_strength: 0.44 * morph,
                    sheer_center: 1.0,
                },
            );
        }
    }

    fn draw_grid_activity_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        let s = 4.2_f32;
        let g = 1.6_f32;
        for (dx, dy) in [
            (-s - g * 0.5, -s - g * 0.5),
            (g * 0.5, -s - g * 0.5),
            (-s - g * 0.5, g * 0.5),
            (g * 0.5, g * 0.5),
        ] {
            self.surface
                .stroke_rounded_rect(rect_f(cx + dx, cy + dy, s, s), 1.0, 1.2, rgba);
        }
    }

    fn draw_gauge_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        self.surface
            .draw_arc(cx, cy + 1.5, 5.6, 165.0, 210.0, 1.4, rgba);
        self.surface
            .draw_line(cx, cy + 1.5, cx + 3.1, cy - 2.3, 1.4, rgba);
        self.surface.fill_ellipse(cx, cy + 1.5, 1.25, 1.25, rgba);
    }

    fn draw_ac_plug_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 2.0, cy - 4.5, cx - 2.0, cy - 1.5, 1.3, rgba);
        self.surface
            .draw_line(cx + 2.0, cy - 4.5, cx + 2.0, cy - 1.5, 1.3, rgba);
        self.surface
            .stroke_rounded_rect(rect_f(cx - 3.8, cy - 1.5, 7.6, 4.8), 1.5, 1.3, rgba);
        self.surface
            .draw_line(cx, cy + 3.3, cx, cy + 6.0, 1.3, rgba);
    }

    fn draw_refresh_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        let r = 5.0_f32;
        self.surface.draw_arc(cx, cy, r, 25.0, 285.0, 1.45, rgba);

        let end_rad = (-50.0_f32).to_radians();
        let px = cx + r * end_rad.cos();
        let py = cy + r * end_rad.sin();
        let tx = -end_rad.sin();
        let ty = end_rad.cos();
        let rx = end_rad.cos();
        let ry = end_rad.sin();

        let tip = (px + tx * 2.2, py + ty * 2.2);
        let wing_a = (px - tx * 1.4 + rx * 2.2, py - ty * 1.4 + ry * 2.2);
        let wing_b = (px - tx * 1.4 - rx * 2.2, py - ty * 1.4 - ry * 2.2);
        self.surface.fill_triangle(tip, wing_a, wing_b, rgba);
    }

    fn draw_radar_rescan_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        let r = 6.2_f32;
        self.surface.draw_arc(cx, cy, r, -50.0, 278.0, 1.45, rgba);
        let tip_x = cx + r * (-50.0_f32).to_radians().cos();
        let tip_y = cy + r * (-50.0_f32).to_radians().sin();
        self.surface
            .draw_line(tip_x - 3.6, tip_y + 0.5, tip_x + 0.3, tip_y + 0.2, 1.4, rgba);
        self.surface
            .draw_line(tip_x + 0.3, tip_y - 3.4, tip_x + 0.3, tip_y + 0.2, 1.4, rgba);
        self.surface.fill_ellipse(cx, cy, 1.5, 1.5, rgba);
    }

    fn draw_clean_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 2.0, cy - 4.8, cx + 2.0, cy - 4.8, 1.25, rgba);
        self.surface
            .draw_line(cx - 4.5, cy - 3.0, cx + 4.5, cy - 3.0, 1.3, rgba);
        self.surface.stroke_rounded_rect(
            rect_f(cx - 3.6, cy - 3.0, 7.2, 8.0),
            1.5,
            1.25,
            rgba,
        );
        self.surface
            .draw_line(cx - 1.3, cy - 0.8, cx - 1.3, cy + 2.8, 1.1, rgba);
        self.surface
            .draw_line(cx + 1.3, cy - 0.8, cx + 1.3, cy + 2.8, 1.1, rgba);
    }
}

/// Appends smooth cubic Bezier segments through `pts` (Catmull-Rom tangent interpolation)
/// clamped in Y so sparkline curves never overshoot outside `[min_y, max_y]`.
unsafe fn add_smooth_curve_segments(
    sink: &windows::Win32::Graphics::Direct2D::ID2D1GeometrySink,
    pts: &[D2D_POINT_2F],
) {
    if pts.len() < 2 {
        return;
    }
    if pts.len() == 2 {
        sink.AddLine(pts[1]);
        return;
    }
    let min_y = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let max_y = pts.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    for i in 0..(pts.len() - 1) {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(pts.len() - 1)];

        let c1x = p1.x + (p2.x - p0.x) / 6.0;
        let c1y = (p1.y + (p2.y - p0.y) / 6.0).clamp(min_y, max_y);
        let c2x = p2.x - (p3.x - p1.x) / 6.0;
        let c2y = (p2.y - (p3.y - p1.y) / 6.0).clamp(min_y, max_y);

        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: c1x, y: c1y },
            point2: D2D_POINT_2F { x: c2x, y: c2y },
            point3: p2,
        });
    }
}

struct HeaderLayout {
    title: D2D_RECT_F,
    switcher_track: D2D_RECT_F,
    tab_monitor: D2D_RECT_F,
    tab_storage: D2D_RECT_F,
}

impl HeaderLayout {
    fn new(w: f32) -> Self {
        let track_w = 150.0;
        let track_x = w - SHELL_PAD_X - track_w;
        Self {
            title: rect_f(SHELL_PAD_X + 2.0, 14.0, track_x - SHELL_PAD_X - 10.0, 26.0),
            switcher_track: rect_f(track_x, 13.0, track_w, 28.0),
            tab_monitor: rect_f(track_x + 3.0, 16.0, 72.0, 22.0),
            tab_storage: rect_f(track_x + 75.0, 16.0, 72.0, 22.0),
        }
    }
}

struct MonitorLayout {
    cpu_card: D2D_RECT_F,
    mem_card: D2D_RECT_F,
    gpu_card: D2D_RECT_F,
    power_card: D2D_RECT_F,
    proc_card: D2D_RECT_F,
    proc_title: D2D_RECT_F,
    proc_divider_y: f32,
    proc_rows_top: f32,
    footer_group: D2D_RECT_F,
    footer_split_x: f32,
    footer_split_2_x: f32,
    task_manager_btn: D2D_RECT_F,
    resource_monitor_btn: D2D_RECT_F,
    print_queue_btn: D2D_RECT_F,
}

impl MonitorLayout {
    fn new(w: f32, h: f32) -> Self {
        let inner_w = w - SHELL_PAD_X * 2.0;
        let gap = 8.0;
        let card_w = (inner_w - gap * 2.0) / 3.0;
        let row1_y = CONTENT_TOP_Y;
        let row1_h = 98.0;
        let power_y = row1_y + row1_h + 10.0;
        let power_h = 66.0;
        let proc_y = power_y + power_h + 10.0;
        let footer_y = h - FOOTER_BOTTOM_PAD - FOOTER_H;
        let proc_h = (footer_y - 12.0) - proc_y;

        let footer_group = rect_f(SHELL_PAD_X, footer_y, inner_w, FOOTER_H);
        let third_w = inner_w / 3.0;
        let footer_split_x = (footer_group.left + third_w).round();
        let footer_split_2_x = (footer_group.left + third_w * 2.0).round();
        let task_manager_btn = rect_f(
            footer_group.left,
            footer_group.top,
            footer_split_x - footer_group.left,
            FOOTER_H,
        );
        let resource_monitor_btn = rect_f(
            footer_split_x,
            footer_group.top,
            footer_split_2_x - footer_split_x,
            FOOTER_H,
        );
        let print_queue_btn = rect_f(
            footer_split_2_x,
            footer_group.top,
            footer_group.right - footer_split_2_x,
            FOOTER_H,
        );

        Self {
            cpu_card: rect_f(SHELL_PAD_X, row1_y, card_w, row1_h),
            mem_card: rect_f(SHELL_PAD_X + card_w + gap, row1_y, card_w, row1_h),
            gpu_card: rect_f(SHELL_PAD_X + (card_w + gap) * 2.0, row1_y, card_w, row1_h),
            power_card: rect_f(SHELL_PAD_X, power_y, inner_w, power_h),
            proc_card: rect_f(SHELL_PAD_X, proc_y, inner_w, proc_h),
            proc_title: rect_f(SHELL_PAD_X + 12.0, proc_y + 10.0, 140.0, 18.0),
            proc_divider_y: proc_y + 34.0,
            proc_rows_top: proc_y + 39.0,
            footer_group,
            footer_split_x,
            footer_split_2_x,
            task_manager_btn,
            resource_monitor_btn,
            print_queue_btn,
        }
    }
}

struct DriveRowLayout {
    badge: D2D_RECT_F,
    label: D2D_RECT_F,
    capacity: D2D_RECT_F,
    bar_track: D2D_RECT_F,
}

struct CategoryRowLayout {
    bounds: D2D_RECT_F,
    switch: D2D_RECT_F,
    label: D2D_RECT_F,
    subtitle: D2D_RECT_F,
    size: D2D_RECT_F,
}

struct StorageLayout {
    drives_title: D2D_RECT_F,
    refresh_btn: D2D_RECT_F,
    drives_card: D2D_RECT_F,
    drives_empty: D2D_RECT_F,
    drive_rows: Vec<DriveRowLayout>,
    drives_max_scroll: f32,
    drive_scrollbar: Option<D2D_RECT_F>,
    caches_title: D2D_RECT_F,
    reclaim_badge: D2D_RECT_F,
    caches_card: D2D_RECT_F,
    caches_empty: D2D_RECT_F,
    category_rows: Vec<CategoryRowLayout>,
    scan_btn: D2D_RECT_F,
    clean_btn: D2D_RECT_F,
}

impl StorageLayout {
    fn new(
        w: f32,
        h: f32,
        drive_count: usize,
        category_count: usize,
        drive_scroll_y: f32,
        liquid_glass: bool,
    ) -> Self {
        let inner_w = w - SHELL_PAD_X * 2.0;
        let drives_title = rect_f(SHELL_PAD_X + 2.0, CONTENT_TOP_Y + 5.0, 140.0, 16.0);
        let refresh_btn = rect_f(w - SHELL_PAD_X - 26.0, CONTENT_TOP_Y, 26.0, 26.0);
        let drives_h = 104.0;
        let drives_card = rect_f(SHELL_PAD_X, CONTENT_TOP_Y + 30.0, inner_w, drives_h);
        let drives_content_h = if drive_count == 0 {
            0.0
        } else {
            DRIVE_TOP_PAD
                + (drive_count.saturating_sub(1) as f32) * DRIVE_ROW_STRIDE
                + DRIVE_ROW_H
                + DRIVE_BOTTOM_PAD
        };
        let drives_max_scroll = (drives_content_h - drives_h).max(0.0);
        let clamped_scroll = if drive_scroll_y.is_finite() {
            drive_scroll_y.clamp(0.0, drives_max_scroll)
        } else {
            0.0
        };
        let has_drive_scrollbar = drive_count > 3 && drives_max_scroll > 0.0;
        let row_inner_w = if has_drive_scrollbar {
            inner_w - 30.0
        } else {
            inner_w - 24.0
        };

        let mut drive_rows = Vec::with_capacity(drive_count);
        for i in 0..drive_count {
            let ry = drives_card.top + DRIVE_TOP_PAD + i as f32 * DRIVE_ROW_STRIDE - clamped_scroll;
            drive_rows.push(DriveRowLayout {
                badge: rect_f(drives_card.left + 12.0, ry, 26.0, 16.0),
                label: rect_f(drives_card.left + 44.0, ry, 114.0, 16.0),
                capacity: rect_f(drives_card.left + 162.0, ry, row_inner_w - 150.0, 16.0),
                bar_track: rect_f(drives_card.left + 12.0, ry + 19.5, row_inner_w, 6.0),
            });
        }

        let drive_scrollbar = if has_drive_scrollbar {
            let track_top = drives_card.top + 8.0;
            let track_h = (drives_h - 16.0).max(16.0);
            let thumb_h = ((drives_h / drives_content_h) * track_h).clamp(18.0, track_h);
            let frac = (clamped_scroll / drives_max_scroll).clamp(0.0, 1.0);
            let thumb_y = track_top + frac * (track_h - thumb_h);
            Some(rect_f(drives_card.right - 6.5, thumb_y, 3.0, thumb_h))
        } else {
            None
        };

        let footer_y = h - FOOTER_BOTTOM_PAD - FOOTER_H;
        let caches_hdr_y = drives_card.bottom + 10.0;
        let caches_title = rect_f(SHELL_PAD_X + 2.0, caches_hdr_y + 3.0, 180.0, 16.0);
        let reclaim_badge = rect_f(w - SHELL_PAD_X - 102.0, caches_hdr_y, 102.0, 20.0);

        let caches_y = caches_hdr_y + 25.0;
        let caches_h = (footer_y - 12.0) - caches_y;
        let caches_card = rect_f(SHELL_PAD_X, caches_y, inner_w, caches_h);

        let (switch_w, switch_h) = storage_switch_size(liquid_glass);
        let mut category_rows = Vec::with_capacity(category_count.min(5));
        for i in 0..category_count.min(5) {
            let ry = caches_card.top + 6.0 + i as f32 * 45.0;
            let bounds = rect_f(caches_card.left + 6.0, ry, inner_w - 12.0, 43.0);
            let switch = rect_f(
                bounds.left + 8.0,
                ry + (43.0 - switch_h) * 0.5,
                switch_w,
                switch_h,
            );
            let text_left = switch.right + 10.0;
            let size_w = 74.0;
            let size_left = bounds.right - 8.0 - size_w;
            let text_w = (size_left - 6.0 - text_left).max(20.0);
            category_rows.push(CategoryRowLayout {
                bounds,
                switch,
                label: rect_f(text_left, ry + 5.0, text_w, 16.0),
                subtitle: rect_f(text_left, ry + 22.0, text_w, 15.0),
                size: rect_f(size_left, ry + 12.5, size_w, 18.0),
            });
        }

        let scan_btn = rect_f(SHELL_PAD_X, footer_y, FOOTER_H, FOOTER_H);
        let clean_btn = rect_f(
            scan_btn.right + 10.0,
            footer_y,
            inner_w - FOOTER_H - 10.0,
            FOOTER_H,
        );

        Self {
            drives_title,
            refresh_btn,
            drives_card,
            drives_empty: rect_f(
                drives_card.left + 12.0,
                drives_card.top + 12.0,
                inner_w - 24.0,
                80.0,
            ),
            drive_rows,
            drives_max_scroll,
            drive_scrollbar,
            caches_title,
            reclaim_badge,
            caches_card,
            caches_empty: rect_f(
                caches_card.left + 12.0,
                caches_card.top + 12.0,
                inner_w - 24.0,
                (caches_h - 24.0).max(20.0),
            ),
            category_rows,
            scan_btn,
            clean_btn,
        }
    }
}

fn hit_test_rects(hits: &[(D2D_RECT_F, StatsAction)], x: f32, y: f32) -> Option<StatsAction> {
    for (r, act) in hits.iter().rev() {
        if point_in_rect(x, y, *r) {
            return Some(act.clone());
        }
    }
    None
}

fn resolve_release_action(
    pressed: Option<StatsAction>,
    hits: &[(D2D_RECT_F, StatsAction)],
    x: f32,
    y: f32,
) -> Option<StatsAction> {
    let pressed_act = pressed?;
    let released_act = hit_test_rects(hits, x, y)?;
    (released_act == pressed_act).then_some(released_act)
}

fn storage_selected_bytes(storage: &StorageSnapshot) -> u64 {
    storage
        .categories
        .iter()
        .filter(|c| c.selected)
        .fold(0_u64, |acc, c| acc.saturating_add(c.bytes))
}

fn can_clean_storage(storage: &StorageSnapshot, selected_bytes: u64) -> bool {
    selected_bytes > 0 && !storage.scanning && !storage.cleaning
}

fn format_reclaim_badge(storage: &StorageSnapshot) -> String {
    if storage.cleaning {
        "Cleaning...".to_string()
    } else if storage.scanning {
        "Scanning...".to_string()
    } else if let Some(freed) = storage.last_freed_bytes {
        format!("Freed {}", format_bytes(freed))
    } else if storage.categories.is_empty() {
        "Not scanned".to_string()
    } else {
        format_bytes(storage.total_reclaimable)
    }
}

fn format_clean_cta_label(storage: &StorageSnapshot, selected_bytes: u64) -> String {
    if storage.cleaning {
        "Cleaning...".to_string()
    } else if storage.scanning && storage.categories.is_empty() {
        "Scanning...".to_string()
    } else if selected_bytes > 0 {
        format!("Clean · {}", format_bytes(selected_bytes))
    } else {
        "Clean".to_string()
    }
}

#[cfg(test)]
fn format_storage_summary(storage: &StorageSnapshot, selected_bytes: u64) -> String {
    if storage.cleaning {
        "Cleaning...".to_string()
    } else if storage.scanning && storage.categories.is_empty() {
        "Scanning...".to_string()
    } else if storage.categories.is_empty() {
        "Ready to scan".to_string()
    } else if let Some(freed) = storage.last_freed_bytes {
        if selected_bytes == 0 {
            format!("Freed {}", format_bytes(freed))
        } else {
            format!(
                "Freed {} · {} selected",
                format_bytes(freed),
                format_bytes(selected_bytes)
            )
        }
    } else {
        format!("{} selected", format_bytes(selected_bytes))
    }
}

fn load_headline_color(pct: u32) -> (f32, f32, f32, f32) {
    if pct >= 90 {
        TONE_CORAL
    } else if pct >= 80 {
        TONE_AMBER
    } else {
        INK_PRIMARY
    }
}

fn load_accent_color(pct: u32, normal: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    if pct >= 90 {
        TONE_CORAL
    } else if pct >= 80 {
        TONE_AMBER
    } else {
        normal
    }
}

fn drive_bar_color(used_pct: u32) -> (f32, f32, f32, f32) {
    load_accent_color(used_pct, APPLE_BLUE_RGBA)
}

fn battery_health_color(health_pct: u8) -> (f32, f32, f32, f32) {
    if health_pct < 50 {
        TONE_CORAL
    } else if health_pct < 65 {
        TONE_AMBER
    } else {
        TONE_EMERALD
    }
}

fn format_battery_meta(battery: &BatteryHealth, uptime_text: &str) -> String {
    let cap = if !battery.capacity_is_relative
        && !battery.packs_partial
        && battery.full_charge_mwh > 0
        && battery.design_capacity_mwh > 0
    {
        Some(format!(
            "{:.1} / {:.1} Wh",
            battery.full_charge_mwh as f64 / 1000.0,
            battery.design_capacity_mwh as f64 / 1000.0
        ))
    } else {
        None
    };
    let cyc = battery.cycle_count.map(|c| format!("{c} cycles"));
    let up = (!uptime_text.is_empty()).then(|| uptime_text.to_string());
    let mut parts = Vec::with_capacity(3);
    if let Some(k) = cyc {
        parts.push(k);
    } else if let Some(c) = cap {
        parts.push(c);
    }
    if let Some(u) = up {
        parts.push(u);
    }
    parts.join(" · ")
}

fn ac_power_label_rects(card: D2D_RECT_F) -> (D2D_RECT_F, D2D_RECT_F) {
    let h = card.bottom - card.top;
    let ac_rect = rect_f(card.left + 34.0, card.top, 90.0, h);
    let uptime_left = ac_rect.right + 8.0;
    let uptime_w = (card.right - 12.0 - uptime_left).max(0.0);
    let uptime_rect = rect_f(uptime_left, card.top, uptime_w, h);
    (ac_rect, uptime_rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::storage::{CacheCategoryInfo, DriveUsage};

    fn rect_center(r: D2D_RECT_F) -> (f32, f32) {
        ((r.left + r.right) * 0.5, (r.top + r.bottom) * 0.5)
    }

    fn assert_inside_window(r: D2D_RECT_F, name: &str) {
        assert!(
            r.left >= 0.0 && r.top >= 0.0 && r.right <= STATS_W as f32 && r.bottom <= STATS_H as f32,
            "{name} out of bounds: {r:?}"
        );
        assert!(
            r.right > r.left && r.bottom > r.top,
            "{name} has non-positive area: {r:?}"
        );
    }

    fn rects_overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    fn sample_storage() -> StorageSnapshot {
        StorageSnapshot {
            drives: vec![
                DriveUsage {
                    letter: "C:".into(),
                    label: "Windows".into(),
                    total_bytes: 500 << 30,
                    free_bytes: 180 << 30,
                },
                DriveUsage {
                    letter: "D:".into(),
                    label: "Projects".into(),
                    total_bytes: 1000 << 30,
                    free_bytes: 150 << 30,
                },
                DriveUsage {
                    letter: "E:".into(),
                    label: "Media".into(),
                    total_bytes: 2000 << 30,
                    free_bytes: 100 << 30,
                },
            ],
            categories: CacheCategory::ALL
                .into_iter()
                .enumerate()
                .map(|(i, category)| CacheCategoryInfo {
                    category,
                    bytes: ((i as u64) + 1) * (64 << 20),
                    item_count: (i as u32 + 1) * 10,
                    selected: true,
                })
                .collect(),
            total_reclaimable: 15 * (64 << 20),
            scanning: false,
            cleaning: false,
            last_freed_bytes: None,
            version: 1,
        }
    }

    fn storage_hits_for_test(
        layout: &StorageLayout,
        storage: &StorageSnapshot,
    ) -> Vec<(D2D_RECT_F, StatsAction)> {
        let mut hits = vec![(layout.refresh_btn, StatsAction::RefreshDrivesIcon)];
        if !storage.scanning && !storage.cleaning {
            hits.push((layout.scan_btn, StatsAction::ScanStorageButton));
        }
        for (info, row) in storage.categories.iter().take(5).zip(&layout.category_rows) {
            hits.push((row.bounds, StatsAction::ToggleCacheCategory(info.category)));
        }
        let selected_bytes = storage_selected_bytes(storage);
        if can_clean_storage(storage, selected_bytes) {
            hits.push((layout.clean_btn, StatsAction::CleanSelectedCaches));
        }
        hits
    }

    #[test]
    fn header_switcher_hits_and_bounds_do_not_overlap() {
        let header = HeaderLayout::new(STATS_W as f32);
        for (r, name) in [
            (header.title, "header.title"),
            (header.switcher_track, "header.switcher_track"),
            (header.tab_monitor, "header.tab_monitor"),
            (header.tab_storage, "header.tab_storage"),
        ] {
            assert_inside_window(r, name);
            assert!(
                r.bottom <= HEADER_BOTTOM_Y,
                "{name} crosses header bottom: {r:?}"
            );
        }
        assert!(!rects_overlap(header.title, header.switcher_track));
        assert!(!rects_overlap(header.tab_monitor, header.tab_storage));

        let hits = vec![
            (header.tab_monitor, StatsAction::SelectTab(StatsTab::Monitor)),
            (header.tab_storage, StatsAction::SelectTab(StatsTab::Storage)),
        ];
        let (mx, my) = rect_center(header.tab_monitor);
        assert_eq!(
            hit_test_rects(&hits, mx, my),
            Some(StatsAction::SelectTab(StatsTab::Monitor))
        );
        let (sx, sy) = rect_center(header.tab_storage);
        assert_eq!(
            hit_test_rects(&hits, sx, sy),
            Some(StatsAction::SelectTab(StatsTab::Storage))
        );
    }

    #[test]
    fn monitor_layout_stays_within_window_bounds() {
        let layout = MonitorLayout::new(STATS_W as f32, STATS_H as f32);
        for (r, name) in [
            (layout.cpu_card, "monitor.cpu_card"),
            (layout.mem_card, "monitor.mem_card"),
            (layout.gpu_card, "monitor.gpu_card"),
            (layout.power_card, "monitor.power_card"),
            (layout.proc_card, "monitor.proc_card"),
            (layout.proc_title, "monitor.proc_title"),
            (layout.footer_group, "monitor.footer_group"),
            (layout.task_manager_btn, "monitor.task_manager_btn"),
            (layout.resource_monitor_btn, "monitor.resource_monitor_btn"),
            (layout.print_queue_btn, "monitor.print_queue_btn"),
        ] {
            assert_inside_window(r, name);
            assert!(
                r.top >= HEADER_BOTTOM_Y,
                "{name} overlaps header: {r:?}"
            );
        }
        assert!(!rects_overlap(layout.cpu_card, layout.mem_card));
        assert!(!rects_overlap(layout.mem_card, layout.gpu_card));
        assert!(!rects_overlap(layout.cpu_card, layout.power_card));
        assert!(!rects_overlap(layout.power_card, layout.proc_card));
        assert!(!rects_overlap(layout.proc_card, layout.footer_group));
        assert!(!rects_overlap(
            layout.task_manager_btn,
            layout.resource_monitor_btn
        ));
        assert!(!rects_overlap(
            layout.resource_monitor_btn,
            layout.print_queue_btn
        ));
        assert_eq!(layout.task_manager_btn.right, layout.footer_split_x);
        assert_eq!(layout.resource_monitor_btn.left, layout.footer_split_x);
        assert_eq!(layout.resource_monitor_btn.right, layout.footer_split_2_x);
        assert_eq!(layout.print_queue_btn.left, layout.footer_split_2_x);
        assert!(layout.proc_rows_top + 5.0 * 35.0 <= layout.proc_card.bottom);
    }

    #[test]
    fn storage_layout_bounds_and_disjoint_rows() {
        let layout = StorageLayout::new(STATS_W as f32, STATS_H as f32, 3, 5, 0.0, true);
        for (r, name) in [
            (layout.drives_title, "storage.drives_title"),
            (layout.refresh_btn, "storage.refresh_btn"),
            (layout.drives_card, "storage.drives_card"),
            (layout.drives_empty, "storage.drives_empty"),
            (layout.caches_title, "storage.caches_title"),
            (layout.reclaim_badge, "storage.reclaim_badge"),
            (layout.caches_card, "storage.caches_card"),
            (layout.caches_empty, "storage.caches_empty"),
            (layout.scan_btn, "storage.scan_btn"),
            (layout.clean_btn, "storage.clean_btn"),
        ] {
            assert_inside_window(r, name);
            assert!(
                r.top >= HEADER_BOTTOM_Y,
                "{name} overlaps header: {r:?}"
            );
        }

        assert!(!rects_overlap(layout.drives_title, layout.refresh_btn));
        assert!(!rects_overlap(layout.drives_title, layout.drives_card));
        assert!(!rects_overlap(layout.refresh_btn, layout.drives_card));
        assert!(!rects_overlap(layout.drives_card, layout.caches_title));
        assert!(!rects_overlap(layout.drives_card, layout.reclaim_badge));
        assert!(!rects_overlap(layout.caches_title, layout.reclaim_badge));
        assert!(!rects_overlap(layout.caches_title, layout.caches_card));
        assert!(!rects_overlap(layout.reclaim_badge, layout.caches_card));
        assert!(!rects_overlap(layout.drives_card, layout.caches_card));
        assert!(!rects_overlap(layout.caches_card, layout.scan_btn));
        assert!(!rects_overlap(layout.caches_card, layout.clean_btn));
        assert!(!rects_overlap(layout.scan_btn, layout.clean_btn));

        for (i, row) in layout.drive_rows.iter().enumerate() {
            for (r, suffix) in [
                (row.badge, "badge"),
                (row.label, "label"),
                (row.capacity, "capacity"),
                (row.bar_track, "bar_track"),
            ] {
                assert_inside_window(r, &format!("drive[{i}].{suffix}"));
                assert!(
                    r.left >= layout.drives_card.left
                        && r.right <= layout.drives_card.right
                        && r.top >= layout.drives_card.top
                        && r.bottom <= layout.drives_card.bottom,
                    "drive[{i}].{suffix} escapes drives_card: {r:?}"
                );
            }
            assert!(!rects_overlap(row.badge, row.label));
            assert!(!rects_overlap(row.label, row.capacity));
        }

        for (i, row) in layout.category_rows.iter().enumerate() {
            for (r, suffix) in [
                (row.bounds, "bounds"),
                (row.switch, "switch"),
                (row.label, "label"),
                (row.subtitle, "subtitle"),
                (row.size, "size"),
            ] {
                assert_inside_window(r, &format!("cat[{i}].{suffix}"));
                assert!(
                    r.left >= layout.caches_card.left
                        && r.right <= layout.caches_card.right
                        && r.top >= layout.caches_card.top
                        && r.bottom <= layout.caches_card.bottom,
                    "cat[{i}].{suffix} escapes caches_card: {r:?}"
                );
            }
            assert!(!rects_overlap(row.switch, row.label));
            assert!(!rects_overlap(row.switch, row.subtitle));
            assert!(!rects_overlap(row.label, row.size));
            assert!(!rects_overlap(row.subtitle, row.size));
            if i > 0 {
                assert!(!rects_overlap(
                    layout.category_rows[i - 1].bounds,
                    row.bounds
                ));
            }
        }
    }

    #[test]
    fn storage_hit_targets_toggle_categories_refresh_and_clean() {
        let mut storage = sample_storage();
        let layout = StorageLayout::new(
            STATS_W as f32,
            STATS_H as f32,
            storage.drives.len(),
            storage.categories.len(),
            0.0,
            true,
        );
        let hits = storage_hits_for_test(&layout, &storage);

        let (rx, ry) = rect_center(layout.refresh_btn);
        assert_eq!(
            hit_test_rects(&hits, rx, ry),
            Some(StatsAction::RefreshDrivesIcon)
        );

        for (cat, row) in CacheCategory::ALL.into_iter().zip(&layout.category_rows) {
            let (cx, cy) = rect_center(row.bounds);
            assert_eq!(
                hit_test_rects(&hits, cx, cy),
                Some(StatsAction::ToggleCacheCategory(cat))
            );
        }

        let (clx, cly) = rect_center(layout.clean_btn);
        assert_eq!(
            hit_test_rects(&hits, clx, cly),
            Some(StatsAction::CleanSelectedCaches)
        );

        storage.scanning = true;
        assert_eq!(
            hit_test_rects(&storage_hits_for_test(&layout, &storage), clx, cly),
            None
        );
        storage.scanning = false;
        storage.cleaning = true;
        assert_eq!(
            hit_test_rects(&storage_hits_for_test(&layout, &storage), clx, cly),
            None
        );
        storage.cleaning = false;
        for info in &mut storage.categories {
            info.selected = false;
        }
        assert_eq!(
            hit_test_rects(&storage_hits_for_test(&layout, &storage), clx, cly),
            None
        );

        let unscanned = StorageSnapshot::default();
        assert_eq!(format_storage_summary(&unscanned, 0), "Ready to scan");
        let (scx, scy) = rect_center(layout.scan_btn);
        let unscanned_hits = storage_hits_for_test(&layout, &unscanned);
        assert_eq!(
            hit_test_rects(&unscanned_hits, scx, scy),
            Some(StatsAction::ScanStorageButton)
        );
        // Dragging from Scan button to Drives Refresh icon must NOT fire!
        assert_eq!(
            resolve_release_action(Some(StatsAction::ScanStorageButton), &unscanned_hits, rx, ry),
            None
        );
        assert_eq!(hit_test_rects(&unscanned_hits, clx, cly), None);
    }

    #[test]
    fn desktop_ac_power_and_uptime_rects_have_clean_gap() {
        let layout = MonitorLayout::new(STATS_W as f32, STATS_H as f32);
        let (ac_rect, uptime_rect) = ac_power_label_rects(layout.power_card);
        assert!(
            ac_rect.right + 8.0 <= uptime_rect.left,
            "AC Power ({}..{}) and Uptime ({}..{}) must have >= 8px gap",
            ac_rect.left,
            ac_rect.right,
            uptime_rect.left,
            uptime_rect.right
        );
        assert!(uptime_rect.right <= layout.power_card.right - 12.0 + 0.01);
    }

    #[test]
    fn press_release_requires_matching_action_identity() {
        let layout = MonitorLayout::new(STATS_W as f32, STATS_H as f32);
        let hits = vec![
            (layout.task_manager_btn, StatsAction::OpenTaskManager),
            (
                layout.resource_monitor_btn,
                StatsAction::OpenResourceMonitor,
            ),
            (
                layout.print_queue_btn,
                StatsAction::ClearPrintQueue,
            ),
        ];
        let (tx, ty) = rect_center(layout.task_manager_btn);
        let (rx, ry) = rect_center(layout.resource_monitor_btn);

        assert_eq!(
            resolve_release_action(Some(StatsAction::OpenTaskManager), &hits, tx, ty),
            Some(StatsAction::OpenTaskManager)
        );
        assert_eq!(
            resolve_release_action(Some(StatsAction::OpenTaskManager), &hits, rx, ry),
            None
        );
        assert_eq!(resolve_release_action(None, &hits, tx, ty), None);
    }

    #[test]
    fn storage_summary_and_threshold_colors_reflect_state() {
        let mut storage = sample_storage();
        assert_eq!(
            format_storage_summary(&storage, storage_selected_bytes(&storage)),
            "960 MB selected"
        );
        assert_eq!(
            format_clean_cta_label(&storage, storage_selected_bytes(&storage)),
            "Clean · 960 MB"
        );
        assert_eq!(format_reclaim_badge(&storage), "960 MB");

        for info in &mut storage.categories {
            info.selected = false;
        }
        storage.last_freed_bytes = Some(428 << 20);
        assert_eq!(format_storage_summary(&storage, 0), "Freed 428 MB");
        assert_eq!(format_reclaim_badge(&storage), "Freed 428 MB");
        assert_eq!(format_clean_cta_label(&storage, 0), "Clean");

        storage.cleaning = true;
        assert_eq!(format_storage_summary(&storage, 0), "Cleaning...");
        assert_eq!(format_reclaim_badge(&storage), "Cleaning...");
        assert_eq!(format_clean_cta_label(&storage, 0), "Cleaning...");

        assert_eq!(drive_bar_color(79), APPLE_BLUE_RGBA);
        assert_eq!(drive_bar_color(80), TONE_AMBER);
        assert_eq!(drive_bar_color(90), TONE_CORAL);

        assert_eq!(load_headline_color(79), INK_PRIMARY);
        assert_eq!(load_headline_color(80), TONE_AMBER);
        assert_eq!(load_headline_color(90), TONE_CORAL);

        assert_eq!(battery_health_color(65), TONE_EMERALD);
        assert_eq!(battery_health_color(64), TONE_AMBER);
        assert_eq!(battery_health_color(49), TONE_CORAL);
    }

    #[test]
    fn glass_tabs_travel_and_open_unfold_inverse_hit_mapping_settle_cleanly() {
        let header = HeaderLayout::new(STATS_W as f32);
        let mut tab_lens_x = Spring::new(0.0, 360.0, 29.0);
        tab_lens_x.target = 1.0;

        let mut peak_flight = 0.0_f32;
        let mut peak_w = 0.0_f32;
        for _ in 0..180 {
            tab_lens_x.step(1.0 / 60.0);
            let (rect, in_flight) = glass_tabs_lens_geometry(header.switcher_track, &tab_lens_x);
            peak_flight = peak_flight.max(in_flight);
            peak_w = peak_w.max(rect.right - rect.left);
        }
        assert!(peak_flight > 0.6, "expected traveling lens in-flight > 0.6, got {peak_flight}");
        assert!(peak_w > 74.0, "expected lens to expand slightly in flight, got {peak_w}");
        assert!(tab_lens_x.is_settled());
        let (settled_rect, settled_flight) =
            glass_tabs_lens_geometry(header.switcher_track, &tab_lens_x);
        assert!(settled_flight < 0.01);
        assert!(((settled_rect.left - header.tab_storage.left).abs()) < 0.5);

        // Travel back Storage -> Monitor
        tab_lens_x.target = 0.0;
        for _ in 0..180 {
            tab_lens_x.step(1.0 / 60.0);
        }
        assert!(tab_lens_x.is_settled());
        let (rest_monitor, _) = glass_tabs_lens_geometry(header.switcher_track, &tab_lens_x);
        assert!(((rest_monitor.left - header.tab_monitor.left).abs()) < 0.5);

        // Open unfold spring + inverse pointer mapping round-trip mid-flight
        let mut open_anim = Spring::new(0.0, 340.0, 36.0);
        open_anim.target = 1.0;
        open_anim.step(1.0 / 60.0);
        open_anim.step(1.0 / 60.0);
        let (scale, offset_y, _) =
            open_unfold_layout(open_anim.value, STATS_W as f32, STATS_H as f32);
        let xf = UnfoldTransform {
            scale,
            offset_y,
            pivot_x: STATS_W as f32 * 0.5,
            pivot_y: STATS_H as f32 * 0.5,
        };
        assert!(xf.is_active());
        let (lx, ly) = rect_center(header.tab_storage);
        let (rx, ry) = xf.to_rendered(lx, ly);
        let (back_x, back_y) = xf.to_logical(rx, ry);
        assert!((back_x - lx).abs() < 0.01);
        assert!((back_y - ly).abs() < 0.01);

        // Unfold settles cleanly to identity (0% idle GPU)
        for _ in 0..200 {
            open_anim.step(1.0 / 60.0);
        }
        assert!(open_anim.is_settled());
        let (final_scale, final_y, _) =
            open_unfold_layout(open_anim.value, STATS_W as f32, STATS_H as f32);
        assert!((final_scale - 1.0).abs() < 1e-4);
        assert!(final_y.abs() < 1e-4);
    }

    #[test]
    fn storage_cache_switch_springs_morph_and_settle_cleanly() {
        let mut sw = ToggleAnimState::new(0.0);
        assert!(sw.is_settled());

        // Toggle ON -> expands droplet mid-flight then settles cleanly
        sw.pos.target = 1.0;
        sw.morph.target = 1.0;
        let mut peak_morph = 0.0_f32;
        for _ in 0..180 {
            sw.step(1.0 / 60.0);
            peak_morph = peak_morph.max(sw.morph.value);
        }
        assert!(
            peak_morph > 0.35,
            "expected GlassSwitch droplet morph to activate in flight, got {peak_morph}"
        );
        assert!(sw.is_settled());
        assert_eq!(sw.pos.value, 1.0);
        assert_eq!(sw.morph.value, 0.0);

        // Toggle OFF -> morphs and settles back to 0.0
        sw.pos.target = 0.0;
        sw.morph.target = 1.0;
        for _ in 0..180 {
            sw.step(1.0 / 60.0);
        }
        assert!(sw.is_settled());
        assert_eq!(sw.pos.value, 0.0);
        assert_eq!(sw.morph.value, 0.0);
    }

    #[test]
    fn storage_drives_scroll_clip_and_reclaim_badge_clears_stale_freed() {
        // <= 3 drives never enables scrolling or scrollbar thumb
        let three = StorageLayout::new(STATS_W as f32, STATS_H as f32, 3, 5, 0.0, true);
        assert_eq!(three.drive_rows.len(), 3);
        assert_eq!(three.drives_max_scroll, 0.0);
        assert!(three.drive_scrollbar.is_none());

        // > 3 drives exposes all rows clipped to drives_card with scrollbar thumb
        let top = StorageLayout::new(STATS_W as f32, STATS_H as f32, 5, 5, 0.0, true);
        assert_eq!(top.drive_rows.len(), 5);
        assert!((top.drives_max_scroll - 60.0).abs() < 0.01);
        let top_thumb = top
            .drive_scrollbar
            .expect("scrollbar thumb required for >3 drives");
        assert!(
            top_thumb.left >= top.drives_card.left
                && top_thumb.right <= top.drives_card.right
                && top_thumb.top >= top.drives_card.top
                && top_thumb.bottom <= top.drives_card.bottom
        );
        // First 3 rows fit inside viewport; 4th & 5th start below viewport bottom (clipped by push_rounded_clip)
        assert!(top.drive_rows[2].bar_track.bottom <= top.drives_card.bottom);
        assert!(top.drive_rows[3].bar_track.bottom > top.drives_card.bottom);
        assert!(top.drive_rows[4].badge.top > top.drives_card.bottom);

        // Two wheel notches down scroll to bottom cleanly and clamp there
        let s1 = apply_scroll_delta(0.0, top.drives_max_scroll, -120.0, DRIVE_ROW_STRIDE);
        assert!((s1 - DRIVE_ROW_STRIDE).abs() < 0.01);
        let s2 = apply_scroll_delta(s1, top.drives_max_scroll, -120.0, DRIVE_ROW_STRIDE);
        assert!((s2 - top.drives_max_scroll).abs() < 0.01);
        let clamped_bottom =
            apply_scroll_delta(s2, top.drives_max_scroll, -120.0, DRIVE_ROW_STRIDE);
        assert!((clamped_bottom - top.drives_max_scroll).abs() < 0.01);

        let bottom = StorageLayout::new(STATS_W as f32, STATS_H as f32, 5, 5, s2, true);
        let bottom_thumb = bottom.drive_scrollbar.expect("scrollbar thumb at bottom");
        assert!(bottom_thumb.top > top_thumb.top);
        assert!(bottom_thumb.bottom <= bottom.drives_card.bottom);
        // Last 3 drives (indices 2..5) are inside viewport; drives 0 & 1 scrolled above top
        assert!(bottom.drive_rows[0].bar_track.bottom < bottom.drives_card.top);
        for row in &bottom.drive_rows[2..5] {
            assert!(row.badge.top >= bottom.drives_card.top);
            assert!(row.bar_track.bottom <= bottom.drives_card.bottom);
            assert!(!rects_overlap(row.bar_track, bottom_thumb));
            assert!(!rects_overlap(row.capacity, bottom_thumb));
        }

        // Scrolling back up clamps at 0.0
        let back_top = apply_scroll_delta(s2, top.drives_max_scroll, 360.0, DRIVE_ROW_STRIDE);
        assert_eq!(back_top, 0.0);

        // Stale "Freed" badge must not mask scanning or live reclaimable total after rescan
        let mut storage = sample_storage();
        storage.last_freed_bytes = Some(428 << 20);
        assert_eq!(format_reclaim_badge(&storage), "Freed 428 MB");

        // During rescan, scanning takes precedence even before last_freed_bytes is cleared
        storage.scanning = true;
        assert_eq!(format_reclaim_badge(&storage), "Scanning...");

        // Once rescan clears last_freed_bytes and finishes, live total_reclaimable shows
        storage.last_freed_bytes = None;
        storage.scanning = false;
        assert_eq!(format_reclaim_badge(&storage), "960 MB");
    }

    #[test]
    fn theme_aware_shell_radius_and_switch_sizing() {
        let mut cfg = AppConfig {
            acrylic_backdrop: false,
            theme: crate::config::ThemePreset::LiquidGlass,
            ..Default::default()
        };
        assert_eq!(shell_corner_radius(&cfg), 24.0);
        assert_eq!(storage_switch_size(cfg.is_liquid_glass()), (32.0, 18.0));

        cfg.theme = crate::config::ThemePreset::SmokedObsidian;
        assert_eq!(shell_corner_radius(&cfg), 16.0);
        assert_eq!(storage_switch_size(cfg.is_liquid_glass()), (34.0, 19.0));

        let obsidian_layout = StorageLayout::new(STATS_W as f32, STATS_H as f32, 3, 5, 0.0, false);
        for row in &obsidian_layout.category_rows {
            assert!(((row.switch.right - row.switch.left) - 34.0).abs() < 0.01);
            assert!(((row.switch.bottom - row.switch.top) - 19.0).abs() < 0.01);
            assert!(!rects_overlap(row.switch, row.label));
            assert!(!rects_overlap(row.switch, row.subtitle));
            assert!(row.switch.top >= row.bounds.top && row.switch.bottom <= row.bounds.bottom);
        }

        cfg.acrylic_backdrop = true;
        assert_eq!(shell_corner_radius(&cfg), 12.0);
    }
}
