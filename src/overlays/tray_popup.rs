use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::shell::tray::{enumerate_running_tray_apps, NativeTrayTarget, TrayAppItem};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

pub const TRAY_W: u32 = 248;
pub const TRAY_H: u32 = 258;

const GRID_COLS: usize = 4;
const MAX_VISIBLE_ROWS: usize = 3;
const MAX_VISIBLE_TILES: usize = GRID_COLS * MAX_VISIBLE_ROWS;
const TILE_SIZE: f32 = 48.0;
const TILE_GAP: f32 = 8.0;
const SIDE_PAD: f32 = 16.0;
const HEADER_H: f32 = 34.0;
const GRID_TOP_PAD: f32 = 8.0;
const FOOTER_H: f32 = 30.0;
const BOTTOM_PAD: f32 = 8.0;

const MENU_HEADER_H: f32 = 40.0;
const MENU_TOP_PAD: f32 = 8.0;
const MENU_ROW_H: f32 = 36.0;
const MENU_ROW_GAP: f32 = 6.0;
const MENU_SIDE_PAD: f32 = 10.0;
const MENU_BOTTOM_PAD: f32 = 10.0;
const CONFIRM_STOP_ARM_DELAY: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    OpenApp(String),
    InvokeNativeContextMenu {
        target: NativeTrayTarget,
        exe_path: String,
        app_idx: usize,
    },
    ForceStopApp(String, String),
    OpenNativeOverflow,
    Dismiss,
}

#[derive(Default)]
struct TrayPopupState {
    apps: Vec<TrayAppItem>,
    scroll_row: usize,
    context_menu_idx: Option<usize>,
    confirm_stop: bool,
    confirm_stop_armed_at: Option<Instant>,
}

impl TrayPopupState {
    fn arm_confirm_stop_at(&mut self, now: Instant) {
        self.confirm_stop = true;
        self.confirm_stop_armed_at = Some(now);
    }

    fn clear_confirm_stop(&mut self) {
        self.confirm_stop = false;
        self.confirm_stop_armed_at = None;
    }

    fn is_confirm_stop_ready(&self, now: Instant) -> bool {
        self.confirm_stop
            && self
                .confirm_stop_armed_at
                .is_some_and(|armed_at| now.saturating_duration_since(armed_at) >= CONFIRM_STOP_ARM_DELAY)
    }

    fn set_apps(&mut self, apps: Vec<TrayAppItem>) {
        self.apps = apps;
        self.context_menu_idx = None;
        self.clear_confirm_stop();
        let total_rows = self.apps.len().div_ceil(GRID_COLS);
        let max_scroll = total_rows.saturating_sub(MAX_VISIBLE_ROWS);
        if self.scroll_row > max_scroll {
            self.scroll_row = max_scroll;
        }
    }

    fn active_context_idx(&self) -> Option<usize> {
        self.context_menu_idx.filter(|&i| i < self.apps.len())
    }

    fn desired_height(&self) -> f32 {
        TrayLayout::card_height(self.apps.len(), self.active_context_idx().is_some())
    }

    fn open_context_menu(&mut self, app_idx: usize) -> bool {
        if app_idx < self.apps.len() {
            self.context_menu_idx = Some(app_idx);
            self.clear_confirm_stop();
            true
        } else {
            self.context_menu_idx = None;
            self.clear_confirm_stop();
            false
        }
    }

    fn reset_context_menu(&mut self) {
        self.context_menu_idx = None;
        self.clear_confirm_stop();
    }

    fn on_wheel(&mut self, delta: i32) {
        if self.active_context_idx().is_some() {
            return;
        }
        let total_rows = self.apps.len().div_ceil(GRID_COLS);
        let max_scroll = total_rows.saturating_sub(MAX_VISIBLE_ROWS);
        if delta < 0 && self.scroll_row < max_scroll {
            self.scroll_row += 1;
        } else if delta > 0 && self.scroll_row > 0 {
            self.scroll_row -= 1;
        }
    }

    fn on_click(&mut self, w: f32, h: f32, x: f32, y: f32) -> (Option<TrayAction>, bool) {
        self.on_click_at(w, h, x, y, Instant::now())
    }

    fn on_click_at(
        &mut self,
        w: f32,
        h: f32,
        x: f32,
        y: f32,
        now: Instant,
    ) -> (Option<TrayAction>, bool) {
        if !point_in_rect(x, y, rect_f(0.0, 0.0, w, h)) {
            return (Some(TrayAction::Dismiss), false);
        }

        if let Some(idx) = self.active_context_idx() {
            let layout = ContextMenuLayout::new(w, h);
            if !point_in_rect(x, y, layout.card_rect) {
                return (Some(TrayAction::Dismiss), false);
            }
            if point_in_rect(x, y, layout.back_btn) {
                self.context_menu_idx = None;
                self.clear_confirm_stop();
                return (None, true);
            }
            if point_in_rect(x, y, layout.open_row) {
                return (Some(TrayAction::OpenApp(self.apps[idx].exe_path.clone())), false);
            }
            if point_in_rect(x, y, layout.overflow_row) {
                return (Some(TrayAction::OpenNativeOverflow), false);
            }
            if point_in_rect(x, y, layout.quit_row) {
                if self.confirm_stop {
                    if point_in_rect(x, y, layout.confirm_stop_btn) {
                        if !self.is_confirm_stop_ready(now) {
                            return (None, false);
                        }
                        let app = &self.apps[idx];
                        return (
                            Some(TrayAction::ForceStopApp(
                                app.exe_path.clone(),
                                app.name.clone(),
                            )),
                            false,
                        );
                    }
                    if point_in_rect(x, y, layout.cancel_stop_btn) {
                        self.clear_confirm_stop();
                    }
                } else {
                    self.arm_confirm_stop_at(now);
                }
                return (None, false);
            }
            if self.confirm_stop {
                self.clear_confirm_stop();
            }
            return (None, false);
        }

        let layout = TrayLayout::new(w, h, self.apps.len());
        if !point_in_rect(x, y, layout.card_rect) {
            return (Some(TrayAction::Dismiss), false);
        }
        if point_in_rect(x, y, layout.overflow_btn) {
            return (Some(TrayAction::OpenNativeOverflow), false);
        }

        let start = self.scroll_row * GRID_COLS;
        let end = (start + MAX_VISIBLE_TILES).min(self.apps.len());
        for (slot, idx) in (start..end).enumerate() {
            let Some(&tile_r) = layout.tiles.get(slot) else {
                break;
            };
            if point_in_rect(x, y, tile_r) {
                return (Some(TrayAction::OpenApp(self.apps[idx].exe_path.clone())), false);
            }
        }
        (None, false)
    }

    fn on_right_click(&mut self, w: f32, h: f32, x: f32, y: f32) -> (Option<TrayAction>, bool) {
        if self.active_context_idx().is_some() {
            return (None, false);
        }

        let layout = TrayLayout::new(w, h, self.apps.len());
        let start = self.scroll_row * GRID_COLS;
        let end = (start + MAX_VISIBLE_TILES).min(self.apps.len());
        for (slot, idx) in (start..end).enumerate() {
            let Some(&tile_r) = layout.tiles.get(slot) else {
                break;
            };
            if point_in_rect(x, y, tile_r) {
                let app = &self.apps[idx];
                if let Some(target) = app.native_target.clone() {
                    return (
                        Some(TrayAction::InvokeNativeContextMenu {
                            target,
                            exe_path: app.exe_path.clone(),
                            app_idx: idx,
                        }),
                        false,
                    );
                }
                self.context_menu_idx = Some(idx);
                self.clear_confirm_stop();
                return (None, true);
            }
        }
        (None, false)
    }

    fn on_key_down(&mut self, vk: u16) -> (Option<TrayAction>, bool) {
        if vk != VK_ESCAPE.0 {
            return (None, false);
        }
        if self.confirm_stop {
            self.clear_confirm_stop();
            return (None, false);
        }
        if self.context_menu_idx.is_some() {
            self.context_menu_idx = None;
            return (None, true);
        }
        (Some(TrayAction::Dismiss), false)
    }
}

pub struct TrayPopupView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    state: TrayPopupState,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
    mouse_pos: Option<(f32, f32)>,
    fmt_hdr: IDWriteTextFormat,
    fmt_muted: IDWriteTextFormat,
    fmt_footer: IDWriteTextFormat,
    fmt_badge: IDWriteTextFormat,
}

impl TrayPopupView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
        acrylic: bool,
    ) -> windows::core::Result<Self> {
        let pw = (TRAY_W as f32 * dpi_scale).round() as u32;
        let ph = (TRAY_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }

        Ok(Self {
            visible: false,
            surface,
            w: TRAY_W as f32,
            h: TRAY_H as f32,
            state: TrayPopupState::default(),
            gpu_icons: HashMap::new(),
            mouse_pos: None,
            fmt_hdr: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_muted: gfx.create_text_format(10.5, FontWeight::Normal, TextAlign::Center, false)?,
            fmt_footer: gfx.create_text_format(11.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_badge: gfx.create_text_format(10.5, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }

    pub fn desired_height(&self) -> f32 {
        self.state.desired_height()
    }

    /// Synchronizes both logical height and backing DirectComposition swapchain height to
    /// fit the current view (tray grid or context menu) snugly with zero empty Acrylic overhang.
    pub fn sync_surface_height(&mut self, dpi_scale: f32) -> f32 {
        let target_h = self.desired_height();
        self.h = target_h;
        let pw = (self.w * dpi_scale).round() as u32;
        let ph = (target_h * dpi_scale).round() as u32;
        let _ = self.surface.resize(pw, ph, dpi_scale);
        target_h
    }

    pub fn refresh(&mut self) {
        self.state.set_apps(enumerate_running_tray_apps());
    }

    pub fn open_context_menu(&mut self, app_idx: usize) {
        if self.state.open_context_menu(app_idx) {
            self.mouse_pos = None;
        }
    }

    pub fn reset_context_menu(&mut self) {
        self.state.reset_context_menu();
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        self.mouse_pos = pos;
    }

    pub fn on_wheel(&mut self, delta: i32) {
        self.state.on_wheel(delta);
    }

    pub fn on_click(&mut self, x: f32, y: f32) -> Option<TrayAction> {
        let (action, view_switched) = self.state.on_click(self.w, self.h, x, y);
        if view_switched {
            self.mouse_pos = None;
        }
        action
    }

    pub fn on_right_click(&mut self, x: f32, y: f32) -> Option<TrayAction> {
        let (action, view_switched) = self.state.on_right_click(self.w, self.h, x, y);
        if view_switched {
            self.mouse_pos = None;
        }
        action
    }

    pub fn on_key_down(&mut self, vk: u16) -> Option<TrayAction> {
        let (action, view_switched) = self.state.on_key_down(vk);
        if view_switched {
            self.mouse_pos = None;
        }
        action
    }

    pub fn render(&mut self, gfx: &GfxContext, cfg: &AppConfig) {
        for app in &self.state.apps {
            if !self.gpu_icons.contains_key(&app.id) {
                let bmp = app
                    .icon_png
                    .as_deref()
                    .and_then(|b| gfx.load_bitmap_from_bytes(&self.surface.dc, b).ok())
                    .or_else(|| {
                        app.icon_raw.as_ref().and_then(|raw| {
                            gfx.load_bitmap_from_bgra(
                                &self.surface.dc,
                                raw.width,
                                raw.height,
                                &raw.bgra,
                            )
                            .ok()
                        })
                    });
                if let Some(b) = bmp {
                    self.gpu_icons.insert(app.id.clone(), b);
                }
            }
        }

        self.surface.begin_draw();

        if let Some(ctx_idx) = self.state.active_context_idx() {
            self.render_context_menu(cfg, ctx_idx);
        } else {
            self.render_grid(cfg);
        }

        self.surface.end_draw();
    }

    fn render_grid(&self, cfg: &AppConfig) {
        let layout = TrayLayout::new(self.w, self.h, self.state.apps.len());
        let tokens = ThemeTokens::from_config(cfg);
        let alpha = if cfg.acrylic_backdrop {
            0.22
        } else {
            cfg.dock_opacity.clamp(0.46, 0.90)
        };
        let radius = if cfg.acrylic_backdrop { 10.0 } else { 14.0 };
        let y0 = layout.card_rect.top;
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::DenseOverlay,
            layout.card_rect,
            radius,
            alpha,
            false,
        );

        // Minimalist header: "Tray" + count pill on left, icon-only native overflow on right
        self.surface.draw_text_themed(
            cfg,
            "Tray",
            &self.fmt_hdr,
            layout.title_rect,
            tokens.text_primary,
        );
        if !self.state.apps.is_empty() {
            self.surface.fill_rounded_rect(
                layout.count_pill,
                8.0,
                (1.0, 1.0, 1.0, if tokens.is_liquid { 0.16 } else { 0.08 }),
            );
            self.surface.draw_text_themed(
                cfg,
                &format!("{}", self.state.apps.len()),
                &self.fmt_badge,
                layout.count_pill,
                tokens.text_secondary,
            );
        }

        let ov_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.overflow_btn));
        if tokens.is_liquid {
            self.surface
                .draw_themed_card(cfg, layout.overflow_btn, 7.0, ov_hov);
        } else {
            self.surface.fill_rounded_rect(
                layout.overflow_btn,
                7.0,
                (1.0, 1.0, 1.0, if ov_hov { 0.14 } else { 0.06 }),
            );
            self.surface.stroke_rounded_rect(
                layout.overflow_btn,
                7.0,
                0.8,
                (1.0, 1.0, 1.0, if ov_hov { 0.18 } else { 0.09 }),
            );
        }
        self.draw_overflow_grid_icon(
            (layout.overflow_btn.left + layout.overflow_btn.right) * 0.5,
            (layout.overflow_btn.top + layout.overflow_btn.bottom) * 0.5,
            if ov_hov {
                tokens.text_primary
            } else {
                tokens.text_secondary
            },
        );

        self.surface.draw_line(
            12.0,
            y0 + HEADER_H,
            self.w - 12.0,
            y0 + HEADER_H,
            1.0,
            tokens.divider,
        );

        let mut hovered_app_name: Option<String> = None;

        if self.state.apps.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                "No background apps",
                &self.fmt_muted,
                layout.grid_empty,
                tokens.text_muted,
            );
        } else {
            let start = self.state.scroll_row * GRID_COLS;
            let end = (start + MAX_VISIBLE_TILES).min(self.state.apps.len());
            for (slot, idx) in (start..end).enumerate() {
                let Some(&tile_r) = layout.tiles.get(slot) else {
                    break;
                };
                let app = &self.state.apps[idx];
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, tile_r));

                if hov {
                    hovered_app_name = Some(app.name.clone());
                }

                if tokens.is_liquid {
                    self.surface.draw_themed_card(cfg, tile_r, 11.0, hov);
                } else {
                    self.surface.fill_rounded_rect(
                        tile_r,
                        11.0,
                        (1.0, 1.0, 1.0, if hov { 0.14 } else { 0.055 }),
                    );
                    self.surface.stroke_rounded_rect(
                        tile_r,
                        11.0,
                        0.85,
                        (1.0, 1.0, 1.0, if hov { 0.22 } else { 0.085 }),
                    );
                }

                let icon_s = 24.0;
                let ix = tile_r.left + (TILE_SIZE - icon_s) * 0.5;
                let iy = tile_r.top + (TILE_SIZE - icon_s) * 0.5;
                self.draw_app_icon(app, rect_f(ix, iy, icon_s, icon_s), 7.0);
            }

            let total_rows = self.state.apps.len().div_ceil(GRID_COLS);
            if total_rows > MAX_VISIBLE_ROWS {
                let grid_h = MAX_VISIBLE_ROWS as f32 * TILE_SIZE
                    + (MAX_VISIBLE_ROWS - 1) as f32 * TILE_GAP;
                let thumb_h = (grid_h * MAX_VISIBLE_ROWS as f32 / total_rows as f32).max(20.0);
                let max_s = (total_rows - MAX_VISIBLE_ROWS) as f32;
                let frac = self.state.scroll_row as f32 / max_s;
                let thumb_y = layout.grid_top + (grid_h - thumb_h) * frac;
                self.surface.fill_rounded_rect(
                    rect_f(self.w - 5.5, thumb_y, 2.5, thumb_h),
                    1.25,
                    (1.0, 1.0, 1.0, 0.26),
                );
            }
        }

        // Quiet minimal footer: hovered app name or running app count
        self.surface.draw_line(
            12.0,
            layout.footer_rect.top - 2.0,
            self.w - 12.0,
            layout.footer_rect.top - 2.0,
            1.0,
            tokens.divider,
        );

        if let Some(name) = hovered_app_name {
            self.surface.draw_text_themed(
                cfg,
                &name,
                &self.fmt_footer,
                layout.footer_rect,
                tokens.text_primary,
            );
        } else {
            let idle = if self.state.apps.is_empty() {
                "Tray clear".to_string()
            } else {
                format!(
                    "{} app{} running",
                    self.state.apps.len(),
                    if self.state.apps.len() == 1 { "" } else { "s" }
                )
            };
            self.surface.draw_text_themed(
                cfg,
                &idle,
                &self.fmt_muted,
                layout.footer_rect,
                tokens.text_muted,
            );
        }
    }

    fn render_context_menu(&self, cfg: &AppConfig, idx: usize) {
        let app = &self.state.apps[idx];
        let layout = ContextMenuLayout::new(self.w, self.h);
        let tokens = ThemeTokens::from_config(cfg);
        let alpha = if cfg.acrylic_backdrop {
            0.22
        } else {
            cfg.dock_opacity.clamp(0.46, 0.90)
        };
        let radius = if cfg.acrylic_backdrop { 10.0 } else { 14.0 };
        let y0 = layout.card_rect.top;

        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::DenseOverlay,
            layout.card_rect,
            radius,
            alpha,
            false,
        );

        // Header: icon-only circular Back chevron + 20x20 app icon + truncated app name
        let back_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.back_btn));
        if tokens.is_liquid && back_hov {
            self.surface
                .draw_themed_card(cfg, layout.back_btn, 12.0, true);
        } else {
            self.surface.fill_rounded_rect(
                layout.back_btn,
                12.0,
                (
                    1.0,
                    1.0,
                    1.0,
                    if back_hov {
                        0.15
                    } else if tokens.is_liquid {
                        0.10
                    } else {
                        0.055
                    },
                ),
            );
            self.surface.stroke_rounded_rect(
                layout.back_btn,
                12.0,
                0.85,
                (1.0, 1.0, 1.0, if back_hov { 0.22 } else { 0.10 }),
            );
        }
        self.draw_back_chevron_icon(
            (layout.back_btn.left + layout.back_btn.right) * 0.5,
            (layout.back_btn.top + layout.back_btn.bottom) * 0.5,
            if back_hov {
                tokens.text_primary
            } else {
                tokens.text_secondary
            },
        );

        self.draw_app_icon(app, layout.app_icon_rect, 5.5);
        self.surface.draw_text_themed(
            cfg,
            &app.name,
            &self.fmt_hdr,
            layout.app_title_rect,
            tokens.text_primary,
        );

        self.surface.draw_line(
            12.0,
            y0 + MENU_HEADER_H,
            self.w - 12.0,
            y0 + MENU_HEADER_H,
            1.0,
            tokens.divider,
        );

        // Row 1: Open App
        let open_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.open_row));
        self.draw_menu_row_bg(cfg, &tokens, layout.open_row, open_hov, false);
        let open_icon_col = if open_hov {
            tokens.text_primary
        } else {
            tokens.text_secondary
        };
        self.draw_open_app_icon(
            layout.open_row.left + 12.0,
            layout.open_row.top + (MENU_ROW_H - 14.0) * 0.5,
            open_icon_col,
        );
        self.surface.draw_text_themed(
            cfg,
            "Open App",
            &self.fmt_hdr,
            rect_f(
                layout.open_row.left + 36.0,
                layout.open_row.top,
                layout.open_row.right - layout.open_row.left - 46.0,
                MENU_ROW_H,
            ),
            tokens.text_primary,
        );

        // Row 2: Windows Tray Menu
        let ov_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.overflow_row));
        self.draw_menu_row_bg(cfg, &tokens, layout.overflow_row, ov_hov, false);
        let ov_icon_col = if ov_hov {
            tokens.text_primary
        } else {
            tokens.text_secondary
        };
        self.draw_overflow_grid_icon(
            layout.overflow_row.left + 19.0,
            layout.overflow_row.top + MENU_ROW_H * 0.5,
            ov_icon_col,
        );
        self.surface.draw_text_themed(
            cfg,
            "Windows Tray Menu",
            &self.fmt_hdr,
            rect_f(
                layout.overflow_row.left + 36.0,
                layout.overflow_row.top,
                layout.overflow_row.right - layout.overflow_row.left - 46.0,
                MENU_ROW_H,
            ),
            tokens.text_primary,
        );

        // Row 3: Quit App OR Inline Stop Confirmation (only after clicking Quit App)
        if self.state.confirm_stop {
            self.surface
                .fill_rounded_rect(layout.quit_row, 10.0, (0.90, 0.24, 0.26, 0.15));
            self.surface
                .stroke_rounded_rect(layout.quit_row, 10.0, 0.9, (0.96, 0.42, 0.44, 0.34));
            self.surface.draw_text_themed(
                cfg,
                "Force stop?",
                &self.fmt_footer,
                layout.confirm_label_rect,
                (0.98, 0.90, 0.92, 0.96),
            );

            let cancel_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.cancel_stop_btn));
            self.surface.fill_rounded_rect(
                layout.cancel_stop_btn,
                7.0,
                (1.0, 1.0, 1.0, if cancel_hov { 0.16 } else { 0.08 }),
            );
            self.surface.stroke_rounded_rect(
                layout.cancel_stop_btn,
                7.0,
                0.8,
                (1.0, 1.0, 1.0, if cancel_hov { 0.24 } else { 0.12 }),
            );
            self.draw_close_x_icon(
                (layout.cancel_stop_btn.left + layout.cancel_stop_btn.right) * 0.5,
                (layout.cancel_stop_btn.top + layout.cancel_stop_btn.bottom) * 0.5,
                if cancel_hov {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                },
            );

            let stop_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.confirm_stop_btn));
            self.surface.fill_rounded_rect(
                layout.confirm_stop_btn,
                7.0,
                if stop_hov {
                    (0.94, 0.26, 0.28, 0.96)
                } else {
                    (0.88, 0.24, 0.26, 0.82)
                },
            );
            self.surface.draw_text(
                "Stop",
                &self.fmt_badge,
                layout.confirm_stop_btn,
                (1.0, 0.97, 0.97, 1.0),
            );
        } else {
            let quit_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.quit_row));
            self.draw_menu_row_bg(cfg, &tokens, layout.quit_row, quit_hov, true);
            let quit_col = if quit_hov {
                (1.0, 0.74, 0.76, 0.98)
            } else {
                (0.96, 0.62, 0.64, 0.92)
            };
            self.draw_power_icon(
                layout.quit_row.left + 12.0,
                layout.quit_row.top + (MENU_ROW_H - 14.0) * 0.5,
                quit_col,
            );
            self.surface.draw_text_themed(
                cfg,
                "Quit App",
                &self.fmt_hdr,
                rect_f(
                    layout.quit_row.left + 36.0,
                    layout.quit_row.top,
                    layout.quit_row.right - layout.quit_row.left - 46.0,
                    MENU_ROW_H,
                ),
                quit_col,
            );
        }
    }

    fn draw_menu_row_bg(
        &self,
        cfg: &AppConfig,
        tokens: &ThemeTokens,
        r: D2D_RECT_F,
        hovered: bool,
        danger: bool,
    ) {
        if !hovered {
            return;
        }
        if danger {
            self.surface
                .fill_rounded_rect(r, 10.0, (0.90, 0.24, 0.26, 0.22));
            self.surface
                .stroke_rounded_rect(r, 10.0, 0.85, (0.96, 0.42, 0.44, 0.34));
        } else if tokens.is_liquid {
            self.surface.draw_themed_card(cfg, r, 10.0, true);
        } else {
            self.surface.fill_rounded_rect(r, 10.0, tokens.hover_fill);
            self.surface
                .stroke_rounded_rect(r, 10.0, 0.85, tokens.hover_rim);
        }
    }

    fn draw_app_icon(&self, app: &TrayAppItem, dest: D2D_RECT_F, fallback_radius: f32) {
        if let Some(bmp) = self.gpu_icons.get(&app.id) {
            self.surface.draw_bitmap(bmp, dest, 1.0);
        } else {
            self.surface
                .fill_rounded_rect(dest, fallback_radius, (1.0, 1.0, 1.0, 0.12));
            let init = app.name.chars().next().unwrap_or('A').to_string();
            self.surface
                .draw_text(&init, &self.fmt_badge, dest, (0.94, 0.96, 1.0, 0.96));
        }
    }

    fn draw_overflow_grid_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        // Minimal 2x2 rounded square grid glyph for Windows native tray overflow
        let s = 3.6f32;
        let gap = 2.2f32;
        for dx in [-s - gap * 0.5, gap * 0.5] {
            for dy in [-s - gap * 0.5, gap * 0.5] {
                self.surface
                    .stroke_rounded_rect(rect_f(cx + dx, cy + dy, s, s), 1.0, 1.2, rgba);
            }
        }
    }

    fn draw_back_chevron_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx + 1.8, cy - 4.0, cx - 2.2, cy, 1.45, rgba);
        self.surface
            .draw_line(cx - 2.2, cy, cx + 1.8, cy + 4.0, 1.45, rgba);
    }

    fn draw_close_x_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 3.2, cy - 3.2, cx + 3.2, cy + 3.2, 1.35, rgba);
        self.surface
            .draw_line(cx + 3.2, cy - 3.2, cx - 3.2, cy + 3.2, 1.35, rgba);
    }

    fn draw_open_app_icon(&self, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        let s = 1.35;
        // Open window frame (left, bottom, partial top & right)
        self.surface.draw_line(x + 2.0, y + 3.5, x + 2.0, y + 12.0, s, col);
        self.surface
            .draw_line(x + 2.0, y + 12.0, x + 10.5, y + 12.0, s, col);
        self.surface.draw_line(x + 2.0, y + 3.5, x + 6.5, y + 3.5, s, col);
        self.surface
            .draw_line(x + 10.5, y + 12.0, x + 10.5, y + 7.5, s, col);
        // External launch arrow up-right
        self.surface.draw_line(x + 6.2, y + 7.8, x + 12.2, y + 1.8, s, col);
        self.surface.draw_line(x + 8.4, y + 1.8, x + 12.2, y + 1.8, s, col);
        self.surface.draw_line(x + 12.2, y + 1.8, x + 12.2, y + 5.6, s, col);
    }

    fn draw_power_icon(&self, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        let s = 1.35;
        let cx = x + 7.0;
        let cy = y + 7.6;
        let rad = 4.6;
        let start = -0.78f32;
        let end = 3.92f32;
        let steps = 14usize;
        for i in 0..steps {
            let t0 = start + (end - start) * (i as f32 / steps as f32);
            let t1 = start + (end - start) * ((i + 1) as f32 / steps as f32);
            self.surface.draw_line(
                cx + t0.cos() * rad,
                cy + t0.sin() * rad,
                cx + t1.cos() * rad,
                cy + t1.sin() * rad,
                s,
                col,
            );
        }
        self.surface.draw_line(cx, y + 1.6, cx, cy - 1.0, s, col);
    }
}

struct TrayLayout {
    card_rect: D2D_RECT_F,
    title_rect: D2D_RECT_F,
    count_pill: D2D_RECT_F,
    overflow_btn: D2D_RECT_F,
    grid_top: f32,
    grid_empty: D2D_RECT_F,
    tiles: Vec<D2D_RECT_F>,
    footer_rect: D2D_RECT_F,
}

impl TrayLayout {
    fn grid_height(app_count: usize) -> f32 {
        let rows = app_count.div_ceil(GRID_COLS).clamp(1, MAX_VISIBLE_ROWS);
        let grid_h = rows as f32 * TILE_SIZE + rows.saturating_sub(1) as f32 * TILE_GAP;
        (HEADER_H + GRID_TOP_PAD + grid_h + 8.0 + FOOTER_H + BOTTOM_PAD).min(TRAY_H as f32)
    }

    fn context_menu_height() -> f32 {
        (MENU_HEADER_H
            + MENU_TOP_PAD
            + MENU_ROW_H * 3.0
            + MENU_ROW_GAP * 2.0
            + MENU_BOTTOM_PAD)
            .min(TRAY_H as f32)
    }

    fn card_height(app_count: usize, in_context_menu: bool) -> f32 {
        if in_context_menu {
            Self::context_menu_height()
        } else {
            Self::grid_height(app_count)
        }
    }

    fn new(w: f32, h: f32, app_count: usize) -> Self {
        let rows = app_count.div_ceil(GRID_COLS).clamp(1, MAX_VISIBLE_ROWS);
        let grid_h = rows as f32 * TILE_SIZE + rows.saturating_sub(1) as f32 * TILE_GAP;
        let card_h = Self::grid_height(app_count).min(h);
        let y0 = (h - card_h).max(0.0);
        let card_rect = rect_f(0.0, y0, w, card_h);

        let title_rect = rect_f(14.0, y0 + 8.0, 32.0, 18.0);
        let count_pill = rect_f(52.0, y0 + 9.0, 24.0, 16.0);
        let overflow_btn = rect_f(w - 34.0, y0 + 6.0, 22.0, 22.0);
        let grid_top = y0 + HEADER_H + GRID_TOP_PAD;

        let visible_slots = app_count.min(MAX_VISIBLE_TILES);
        let mut tiles = Vec::with_capacity(visible_slots);
        for slot in 0..visible_slots {
            let col = slot % GRID_COLS;
            let row = slot / GRID_COLS;
            let tx = SIDE_PAD + col as f32 * (TILE_SIZE + TILE_GAP);
            let ty = grid_top + row as f32 * (TILE_SIZE + TILE_GAP);
            tiles.push(rect_f(tx, ty, TILE_SIZE, TILE_SIZE));
        }

        let footer_y = grid_top + grid_h + 8.0;
        let footer_rect = rect_f(14.0, footer_y, w - 28.0, FOOTER_H - 4.0);

        Self {
            card_rect,
            title_rect,
            count_pill,
            overflow_btn,
            grid_top,
            grid_empty: rect_f(14.0, grid_top, w - 28.0, TILE_SIZE),
            tiles,
            footer_rect,
        }
    }
}

struct ContextMenuLayout {
    card_rect: D2D_RECT_F,
    back_btn: D2D_RECT_F,
    app_icon_rect: D2D_RECT_F,
    app_title_rect: D2D_RECT_F,
    open_row: D2D_RECT_F,
    overflow_row: D2D_RECT_F,
    quit_row: D2D_RECT_F,
    confirm_label_rect: D2D_RECT_F,
    cancel_stop_btn: D2D_RECT_F,
    confirm_stop_btn: D2D_RECT_F,
}

impl ContextMenuLayout {
    fn new(w: f32, h: f32) -> Self {
        let card_h = TrayLayout::context_menu_height().min(h);
        let y0 = (h - card_h).max(0.0);
        let card_rect = rect_f(0.0, y0, w, card_h);

        let back_btn = rect_f(10.0, y0 + 8.0, 24.0, 24.0);
        let app_icon_rect = rect_f(42.0, y0 + 10.0, 20.0, 20.0);
        let app_title_rect = rect_f(68.0, y0 + 10.0, w - 80.0, 20.0);

        let row_w = w - MENU_SIDE_PAD * 2.0;
        let row0_y = y0 + MENU_HEADER_H + MENU_TOP_PAD;
        let row1_y = row0_y + MENU_ROW_H + MENU_ROW_GAP;
        let row2_y = row1_y + MENU_ROW_H + MENU_ROW_GAP;

        let open_row = rect_f(MENU_SIDE_PAD, row0_y, row_w, MENU_ROW_H);
        let overflow_row = rect_f(MENU_SIDE_PAD, row1_y, row_w, MENU_ROW_H);
        let quit_row = rect_f(MENU_SIDE_PAD, row2_y, row_w, MENU_ROW_H);

        let btn_y = quit_row.top + 6.0;
        let btn_h = 24.0;
        let confirm_stop_btn = rect_f(quit_row.right - 54.0, btn_y, 48.0, btn_h);
        let cancel_stop_btn = rect_f(confirm_stop_btn.left - 30.0, btn_y, 24.0, btn_h);
        let confirm_label_rect = rect_f(
            quit_row.left + 12.0,
            btn_y,
            cancel_stop_btn.left - quit_row.left - 20.0,
            btn_h,
        );

        Self {
            card_rect,
            back_btn,
            app_icon_rect,
            app_title_rect,
            open_row,
            overflow_row,
            quit_row,
            confirm_label_rect,
            cancel_stop_btn,
            confirm_stop_btn,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    fn rect_center(r: D2D_RECT_F) -> (f32, f32) {
        ((r.left + r.right) * 0.5, (r.top + r.bottom) * 0.5)
    }

    fn sample_app(name: &str, exe: &str, native_target: Option<NativeTrayTarget>) -> TrayAppItem {
        TrayAppItem {
            id: exe.to_ascii_lowercase(),
            name: name.to_string(),
            exe_path: exe.to_string(),
            icon_png: None,
            icon_raw: None,
            native_target,
        }
    }

    fn is_emoji(c: char) -> bool {
        let u = c as u32;
        (0x1F300..=0x1FAFF).contains(&u)
            || (0x2600..=0x27BF).contains(&u)
            || u == 0xFE0F
            || (0x1F1E6..=0x1F1FF).contains(&u)
    }

    #[test]
    fn tray_grid_layout_fits_compactly_and_tiles_are_disjoint() {
        for count in [0usize, 1, 5, 12, 16] {
            let layout = TrayLayout::new(TRAY_W as f32, TRAY_H as f32, count);
            assert!(layout.card_rect.top >= 0.0);
            assert!((layout.card_rect.bottom - TRAY_H as f32).abs() < 0.01);
            assert!(layout.overflow_btn.right <= TRAY_W as f32 - 8.0);
            assert!(layout.footer_rect.bottom <= layout.card_rect.bottom);
            assert!(layout.title_rect.right + 6.0 <= layout.count_pill.left);
            assert!(layout.count_pill.right + 6.0 <= layout.overflow_btn.left);
            assert!(!rects_overlap(layout.title_rect, layout.count_pill));
            assert!(!rects_overlap(layout.title_rect, layout.overflow_btn));
            assert!(!rects_overlap(layout.count_pill, layout.overflow_btn));

            for (i, &t) in layout.tiles.iter().enumerate() {
                assert!(t.left >= layout.card_rect.left && t.right <= layout.card_rect.right);
                assert!(t.top >= layout.grid_top && t.bottom < layout.footer_rect.top);
                for (j, &other) in layout.tiles.iter().enumerate() {
                    if i != j {
                        assert!(!rects_overlap(t, other), "tile {i} overlaps tile {j}");
                    }
                }
            }
        }
        let l5 = TrayLayout::new(TRAY_W as f32, TRAY_H as f32, 5);
        let l12 = TrayLayout::new(TRAY_W as f32, TRAY_H as f32, 12);
        assert!(l5.card_rect.top > l12.card_rect.top);
        let snug_h = TrayLayout::card_height(5, false);
        let snug = TrayLayout::new(TRAY_W as f32, snug_h, 5);
        assert!(snug.card_rect.top.abs() < 0.01);
        assert!((snug.card_rect.bottom - snug_h).abs() < 0.01);
    }

    #[test]
    fn context_menu_layout_is_snug_and_disjoint() {
        let snug_h = TrayLayout::card_height(4, true);
        let layout = ContextMenuLayout::new(TRAY_W as f32, snug_h);
        assert!(layout.card_rect.top.abs() < 0.01);
        assert!((layout.card_rect.bottom - snug_h).abs() < 0.01);

        let header_rects = [layout.back_btn, layout.app_icon_rect, layout.app_title_rect];
        for (i, &a) in header_rects.iter().enumerate() {
            assert!(a.left >= layout.card_rect.left && a.right <= layout.card_rect.right);
            assert!(a.top >= layout.card_rect.top && a.bottom <= layout.card_rect.top + MENU_HEADER_H);
            for (j, &b) in header_rects.iter().enumerate() {
                if i != j {
                    assert!(!rects_overlap(a, b), "header rect {i} overlaps {j}");
                }
            }
        }

        let row_rects = [layout.open_row, layout.overflow_row, layout.quit_row];
        for (i, &a) in row_rects.iter().enumerate() {
            assert!(a.left >= layout.card_rect.left && a.right <= layout.card_rect.right);
            assert!(a.top > layout.card_rect.top + MENU_HEADER_H);
            assert!(a.bottom <= layout.card_rect.bottom);
            for (j, &b) in row_rects.iter().enumerate() {
                if i != j {
                    assert!(!rects_overlap(a, b), "row rect {i} overlaps {j}");
                }
            }
        }

        let confirm_rects = [
            layout.confirm_label_rect,
            layout.cancel_stop_btn,
            layout.confirm_stop_btn,
        ];
        for (i, &a) in confirm_rects.iter().enumerate() {
            assert!(a.left >= layout.quit_row.left && a.right <= layout.quit_row.right);
            assert!(a.top >= layout.quit_row.top && a.bottom <= layout.quit_row.bottom);
            for (j, &b) in confirm_rects.iter().enumerate() {
                if i != j {
                    assert!(!rects_overlap(a, b), "confirm rect {i} overlaps {j}");
                }
            }
        }
    }

    #[test]
    fn right_click_with_native_target_emits_invoke_and_never_confirms_stop() {
        let target = NativeTrayTarget {
            hwnd: 0x1234,
            u_id: 7,
            callback_msg: 0x0401,
            version: 0,
        };
        let mut state = TrayPopupState::default();
        state.set_apps(vec![sample_app(
            "Discord",
            r"C:\Apps\Discord.exe",
            Some(target.clone()),
        )]);

        let h = state.desired_height();
        let layout = TrayLayout::new(TRAY_W as f32, h, state.apps.len());
        let (cx, cy) = rect_center(layout.tiles[0]);

        let (action, switched) = state.on_right_click(TRAY_W as f32, h, cx, cy);
        assert!(!switched);
        assert_eq!(
            action,
            Some(TrayAction::InvokeNativeContextMenu {
                target,
                exe_path: r"C:\Apps\Discord.exe".to_string(),
                app_idx: 0,
            })
        );
        assert_eq!(state.context_menu_idx, None);
        assert!(!state.confirm_stop);
    }

    #[test]
    fn right_click_without_native_target_opens_context_menu_without_confirm_stop() {
        let mut state = TrayPopupState::default();
        state.set_apps(vec![
            sample_app("Spotify", r"C:\Apps\Spotify.exe", None),
            sample_app("Steam", r"C:\Apps\Steam.exe", None),
        ]);

        let h = state.desired_height();
        let layout = TrayLayout::new(TRAY_W as f32, h, state.apps.len());
        let (cx, cy) = rect_center(layout.tiles[1]);

        let (action, switched) = state.on_right_click(TRAY_W as f32, h, cx, cy);
        assert_eq!(action, None);
        assert!(switched);
        assert_eq!(state.context_menu_idx, Some(1));
        assert!(!state.confirm_stop);

        // Left-clicking the top-right corner of a tile in grid view opens the app (no instant-kill corner badge).
        state.reset_context_menu();
        let tile = layout.tiles[0];
        let (click_act, _) = state.on_click(TRAY_W as f32, h, tile.right - 4.0, tile.top + 4.0);
        assert_eq!(
            click_act,
            Some(TrayAction::OpenApp(r"C:\Apps\Spotify.exe".to_string()))
        );
    }

    #[test]
    fn context_menu_actions_and_two_step_quit_confirmation_flow() {
        let mut state = TrayPopupState::default();
        state.set_apps(vec![sample_app("Slack", r"C:\Apps\Slack.exe", None)]);
        assert!(state.open_context_menu(0));
        assert!(!state.confirm_stop);

        let h = state.desired_height();
        let layout = ContextMenuLayout::new(TRAY_W as f32, h);

        // Open App
        let (ox, oy) = rect_center(layout.open_row);
        assert_eq!(
            state.on_click(TRAY_W as f32, h, ox, oy).0,
            Some(TrayAction::OpenApp(r"C:\Apps\Slack.exe".to_string()))
        );

        // Windows Tray Menu
        let (vx, vy) = rect_center(layout.overflow_row);
        assert_eq!(
            state.on_click(TRAY_W as f32, h, vx, vy).0,
            Some(TrayAction::OpenNativeOverflow)
        );

        // Step 1: clicking Quit App arms confirm_stop without killing
        let t0 = Instant::now();
        let (qx, qy) = rect_center(layout.quit_row);
        assert_eq!(state.on_click_at(TRAY_W as f32, h, qx, qy, t0).0, None);
        assert!(state.confirm_stop);
        assert_eq!(state.confirm_stop_armed_at, Some(t0));

        // Clicking Cancel resets confirm_stop and its arm timestamp
        let (cx, cy) = rect_center(layout.cancel_stop_btn);
        assert_eq!(
            state
                .on_click_at(TRAY_W as f32, h, cx, cy, t0 + Duration::from_millis(50))
                .0,
            None
        );
        assert!(!state.confirm_stop);
        assert_eq!(state.confirm_stop_armed_at, None);
        assert_eq!(state.context_menu_idx, Some(0));

        // Step 1 again + Step 2 Stop after arm delay emits ForceStopApp
        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(state.on_click_at(TRAY_W as f32, h, qx, qy, t1).0, None);
        assert!(state.confirm_stop);
        let (sx, sy) = rect_center(layout.confirm_stop_btn);
        assert_eq!(
            state
                .on_click_at(TRAY_W as f32, h, sx, sy, t1 + CONFIRM_STOP_ARM_DELAY)
                .0,
            Some(TrayAction::ForceStopApp(
                r"C:\Apps\Slack.exe".to_string(),
                "Slack".to_string()
            ))
        );

        // Clicking Back returns to tray grid and clears confirm_stop
        let (bx, by) = rect_center(layout.back_btn);
        let (back_act, switched) =
            state.on_click_at(TRAY_W as f32, h, bx, by, t1 + CONFIRM_STOP_ARM_DELAY);
        assert_eq!(back_act, None);
        assert!(switched);
        assert_eq!(state.context_menu_idx, None);
        assert!(!state.confirm_stop);
        assert_eq!(state.confirm_stop_armed_at, None);
    }

    #[test]
    fn double_click_on_quit_app_is_ignored_until_arm_delay_elapses() {
        let mut state = TrayPopupState::default();
        state.set_apps(vec![sample_app("Discord", r"C:\Apps\Discord.exe", None)]);
        assert!(state.open_context_menu(0));

        let h = state.desired_height();
        let layout = ContextMenuLayout::new(TRAY_W as f32, h);
        // Simulate double-clicking directly over where the Stop button appears on row 3.
        let (sx, sy) = rect_center(layout.confirm_stop_btn);
        let t0 = Instant::now();

        // First click arms confirm_stop without terminating.
        assert_eq!(state.on_click_at(TRAY_W as f32, h, sx, sy, t0).0, None);
        assert!(state.confirm_stop);
        assert_eq!(state.confirm_stop_armed_at, Some(t0));

        // Immediate second click (+50ms) on Stop is ignored and keeps confirm_stop armed.
        assert_eq!(
            state
                .on_click_at(TRAY_W as f32, h, sx, sy, t0 + Duration::from_millis(50))
                .0,
            None
        );
        assert!(state.confirm_stop);

        // Just before threshold (+349ms) is still ignored.
        assert_eq!(
            state
                .on_click_at(TRAY_W as f32, h, sx, sy, t0 + Duration::from_millis(349))
                .0,
            None
        );
        assert!(state.confirm_stop);

        // Deliberate click at >= 350ms emits ForceStopApp.
        assert_eq!(
            state
                .on_click_at(TRAY_W as f32, h, sx, sy, t0 + Duration::from_millis(350))
                .0,
            Some(TrayAction::ForceStopApp(
                r"C:\Apps\Discord.exe".to_string(),
                "Discord".to_string()
            ))
        );
    }

    #[test]
    fn escape_unwinds_confirm_stop_then_context_menu_then_dismisses() {
        let mut state = TrayPopupState::default();
        state.set_apps(vec![sample_app("Obsidian", r"C:\Apps\Obsidian.exe", None)]);
        assert!(state.open_context_menu(0));
        state.arm_confirm_stop_at(Instant::now());

        // First Esc: exits confirm_stop, stays in context menu
        let (act1, switched1) = state.on_key_down(VK_ESCAPE.0);
        assert_eq!(act1, None);
        assert!(!switched1);
        assert!(!state.confirm_stop);
        assert_eq!(state.confirm_stop_armed_at, None);
        assert_eq!(state.context_menu_idx, Some(0));

        // Second Esc: exits context menu back to grid
        let (act2, switched2) = state.on_key_down(VK_ESCAPE.0);
        assert_eq!(act2, None);
        assert!(switched2);
        assert_eq!(state.context_menu_idx, None);
        assert!(!state.confirm_stop);

        // Third Esc: dismisses tray popup
        let (act3, switched3) = state.on_key_down(VK_ESCAPE.0);
        assert_eq!(act3, Some(TrayAction::Dismiss));
        assert!(!switched3);
    }

    #[test]
    fn tray_popup_production_code_contains_zero_emojis() {
        let src = include_str!("tray_popup.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        for (line_idx, line) in prod.lines().enumerate() {
            for ch in line.chars() {
                assert!(
                    !is_emoji(ch),
                    "found emoji {:?} (U+{:04X}) in tray_popup.rs line {}",
                    ch,
                    ch as u32,
                    line_idx + 1
                );
            }
        }
    }
}
