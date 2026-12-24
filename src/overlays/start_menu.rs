use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::overlays::catalog::{AppCatalog, AppEntry};
use std::collections::HashMap;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_OPTIONS1_NONE,
    D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

pub const START_W: u32 = 560;
pub const START_H: u32 = 510;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartMenuAction {
    Launch(String, String),
    LockPc,
    SleepPc,
    RestartPc,
    ShutDownPc,
    UpdateAndRestartPc,
    UpdateAndShutDownPc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartTab {
    Pinned,
    AllApps,
}

struct HitItem {
    rect: D2D_RECT_F,
    action: StartMenuAction,
}

pub struct StartMenuView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    open_anim: f32,
    tab: StartTab,
    query: String,
    cached_items: Vec<AppEntry>,
    cached_query: String,
    cached_tab: StartTab,
    cached_entries_ver: u64,
    scroll_y: f32,
    target_scroll_y: f32,
    max_scroll_px: f32,
    mouse_pos: Option<(f32, f32)>,
    hits: Vec<HitItem>,
    app_hits: Vec<(D2D_RECT_F, AppEntry)>,
    tab_hits: Vec<(D2D_RECT_F, StartTab)>,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
    username: String,
    fmt_search: IDWriteTextFormat,
    fmt_tab: IDWriteTextFormat,
    fmt_app: IDWriteTextFormat,
    fmt_user: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
}

impl StartMenuView {
    pub fn new(gfx: &GfxContext, hwnd: HWND, dpi_scale: f32, acrylic: bool) -> windows::core::Result<Self> {
        let pw = (START_W as f32 * dpi_scale).round() as u32;
        let ph = (START_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }
        let username = std::env::var("USERNAME").unwrap_or_else(|_| "User".to_string());

        Ok(Self {
            visible: false,
            surface,
            w: START_W as f32,
            h: START_H as f32,
            open_anim: 1.0,
            tab: StartTab::Pinned,
            query: String::new(),
            cached_items: Vec::new(),
            cached_query: String::new(),
            cached_tab: StartTab::Pinned,
            cached_entries_ver: u64::MAX,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            max_scroll_px: 0.0,
            mouse_pos: None,
            hits: Vec::new(),
            app_hits: Vec::new(),
            tab_hits: Vec::new(),
            gpu_icons: HashMap::new(),
            username,
            fmt_search: gfx.create_text_format(13.5, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_tab: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_app: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Center, false)?,
            fmt_user: gfx.create_text_format(12.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_btn: gfx.create_text_format(11.0, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }

    pub fn reset_open(&mut self) {
        self.query.clear();
        self.cached_entries_ver = u64::MAX;
        self.scroll_y = 0.0;
        self.target_scroll_y = 0.0;
        self.max_scroll_px = 0.0;
        self.tab = StartTab::Pinned;
        self.mouse_pos = None;
        self.app_hits.clear();
        self.open_anim = 0.0;
        self.visible = true;
    }

    pub fn invalidate_catalog(&mut self) {
        self.cached_entries_ver = u64::MAX;
    }

    fn hovered_state(&self) -> (Option<usize>, Option<usize>) {
        let Some((mx, my)) = self.hover_point() else {
            return (None, None);
        };
        let tab_idx = self
            .tab_hits
            .iter()
            .position(|(r, _)| point_in_rect(mx, my, *r));
        let hit_idx = self.hits.iter().position(|h| point_in_rect(mx, my, h.rect));
        (tab_idx, hit_idx)
    }

    fn hover_point(&self) -> Option<(f32, f32)> {
        self.mouse_pos.map(|(x, y)| self.inverse_open_point(x, y))
    }

    fn inverse_open_point(&self, x: f32, y: f32) -> (f32, f32) {
        inverse_start_open_point(x, y, self.w, self.h, self.open_anim)
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) -> bool {
        let old = self.hovered_state();
        self.mouse_pos = pos;
        let new = self.hovered_state();
        old != new
    }

    pub fn on_char(&mut self, ch: char) {
        if ch == '\x08' {
            self.query.pop();
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
        } else if !ch.is_control() && self.query.len() < 48 {
            self.query.push(ch);
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
        }
    }

    pub fn on_wheel(&mut self, delta: i32) {
        let step = (delta as f32 / 120.0) * (84.0 * 0.85);
        self.target_scroll_y = (self.target_scroll_y - step).clamp(0.0, self.max_scroll_px);
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        let mut active = step_open_anim(&mut self.open_anim, dt, 24.0);
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, self.max_scroll_px);
        let diff = self.target_scroll_y - self.scroll_y;
        if diff.abs() < 0.35 {
            if self.scroll_y != self.target_scroll_y {
                self.scroll_y = self.target_scroll_y;
                active = true;
            }
        } else {
            let alpha = 1.0 - (-18.0 * dt.clamp(0.0, 0.05)).exp();
            self.scroll_y += diff * alpha;
            active = true;
        }
        active
    }

    pub fn on_enter(&mut self, catalog: &AppCatalog) -> Option<StartMenuAction> {
        self.ensure_cached_items(catalog);
        self.cached_items
            .first()
            .map(|e| StartMenuAction::Launch(e.target.clone(), e.name.clone()))
    }

    pub fn on_click(&mut self, x: f32, y: f32) -> Option<StartMenuAction> {
        let (x, y) = self.inverse_open_point(x, y);
        for (r, t) in &self.tab_hits {
            if point_in_rect(x, y, *r) {
                self.tab = *t;
                self.scroll_y = 0.0;
                self.target_scroll_y = 0.0;
                return None;
            }
        }
        for h in &self.hits {
            if point_in_rect(x, y, h.rect) {
                return Some(h.action.clone());
            }
        }
        None
    }

    pub fn app_entry_at(&self, x: f32, y: f32) -> Option<AppEntry> {
        start_app_entry_at_hits(&self.app_hits, x, y, self.w, self.h, self.open_anim)
    }

    fn ensure_cached_items(&mut self, catalog: &AppCatalog) {
        let entries_ver = catalog.entries_version();
        if self.query != self.cached_query
            || self.tab != self.cached_tab
            || entries_ver != self.cached_entries_ver
        {
            self.cached_items = self.filtered_items(catalog);
            self.cached_query = self.query.clone();
            self.cached_tab = self.tab;
            self.cached_entries_ver = entries_ver;
        }
    }

    fn filtered_items(&self, catalog: &AppCatalog) -> Vec<AppEntry> {
        if !self.query.trim().is_empty() {
            catalog.search(&self.query, 20)
        } else if self.tab == StartTab::Pinned {
            catalog.pinned_entries()
        } else {
            catalog.snapshot()
        }
    }

    pub fn render(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        catalog: &mut AppCatalog,
        windows_update_pending: bool,
    ) {
        self.ensure_cached_items(catalog);
        let cols = 5usize;
        let grid_x = 20.0;
        let grid_y = 108.0;
        let cell_w = (self.w - 40.0) / cols as f32;
        let cell_h = 84.0;
        let foot_y = self.h - 54.0;
        let viewport_bottom = foot_y - 6.0;
        let viewport_h = viewport_bottom - grid_y;

        let total_rows = self.cached_items.len().div_ceil(cols);
        let total_h = total_rows as f32 * cell_h;
        self.max_scroll_px = (total_h - viewport_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_px);
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, self.max_scroll_px);

        let first_row = (self.scroll_y / cell_h).floor().max(0.0) as usize;
        let last_row = ((self.scroll_y + viewport_h) / cell_h).ceil().max(0.0) as usize;
        let start_idx = (first_row * cols).min(self.cached_items.len());
        let visible_end = (last_row * cols).min(self.cached_items.len());
        let prefetch_end = (visible_end + cols).min(self.cached_items.len());

        // Non-blocking GPU icon upload for visible items
        for item in &self.cached_items[start_idx..visible_end] {
            if !self.gpu_icons.contains_key(&item.target) {
                if let Some(raw) = catalog.get_icon_async(&item.target) {
                    if let Ok(bmp) =
                        gfx.load_bitmap_from_bgra(&self.surface.dc, raw.width, raw.height, &raw.bgra)
                    {
                        self.gpu_icons.insert(item.target.clone(), bmp);
                    }
                }
            }
        }
        // Asynchronous prefetch for the next 1 row below the viewport
        for item in &self.cached_items[visible_end..prefetch_end] {
            if !self.gpu_icons.contains_key(&item.target) {
                let _ = catalog.get_icon_async(&item.target);
            }
        }

        let hover_pos = self.hover_point();
        self.hits.clear();
        self.app_hits.clear();
        self.tab_hits.clear();
        self.surface.begin_draw();

        let animating_open = self.open_anim < 0.999;
        if animating_open {
            let t = self.open_anim.clamp(0.0, 1.0);
            let scale = 0.955 + 0.045 * t;
            let slide_y = (1.0 - t) * 14.0;
            let opacity = (t * 1.15).clamp(0.0, 1.0);
            let cx = self.w * 0.5;
            let cy = self.h;
            let m = Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: cx * (1.0 - scale),
                M32: cy * (1.0 - scale) + slide_y,
            };
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect_f(0.0, 0.0, self.w, self.h),
                geometricMask: std::mem::ManuallyDrop::new(None),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            unsafe {
                self.surface.dc.SetTransform(&m);
                self.surface.dc.PushLayer(&params, None);
            }
        }

        let tokens = ThemeTokens::from_config(cfg);
        let alpha = if cfg.acrylic_backdrop { 0.20 } else { cfg.dock_opacity.clamp(0.42, 0.90) };
        let radius = if cfg.acrylic_backdrop { 10.0 } else { 16.0 };
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::DenseOverlay,
            rect_f(0.0, 0.0, self.w, self.h),
            radius,
            alpha,
            false,
        );

        // Top search bar
        let search_r = rect_f(20.0, 18.0, self.w - 40.0, 38.0);
        if tokens.is_liquid {
            self.surface.draw_themed_card(cfg, search_r, 11.0, false);
        } else {
            self.surface
                .fill_rounded_rect(search_r, 11.0, (1.0, 1.0, 1.0, 0.08));
            self.surface
                .stroke_rounded_rect(search_r, 11.0, 1.0, (1.0, 1.0, 1.0, 0.14));
        }

        // Search magnifier glyph
        let glass_col = if tokens.is_liquid {
            tokens.text_secondary
        } else {
            (0.72, 0.76, 0.84, 0.9)
        };
        self.surface.stroke_ellipse(36.0, 36.0, 5.5, 5.5, 1.5, glass_col);
        self.surface
            .draw_line(40.2, 40.2, 44.0, 44.0, 1.6, glass_col);

        let search_text = if self.query.is_empty() {
            "Search apps, settings, or tools..."
        } else {
            &self.query
        };
        let text_col = if self.query.is_empty() {
            tokens.text_muted
        } else {
            tokens.text_primary
        };
        self.surface.draw_text_themed(
            cfg,
            search_text,
            &self.fmt_search,
            rect_f(54.0, 18.0, self.w - 82.0, 38.0),
            text_col,
        );

        // Unified pill segmented switcher (Pinned | All Apps) matching Settings & Audio
        let tab_y = 66.0;
        let seg = rect_f(20.0, tab_y, 166.0, 26.0);
        if tokens.is_liquid {
            self.surface.draw_themed_card(cfg, seg, 13.0, false);
        } else {
            self.surface
                .fill_rounded_rect(seg, 13.0, (1.0, 1.0, 1.0, 0.06));
            self.surface
                .stroke_rounded_rect(seg, 13.0, 0.8, (1.0, 1.0, 1.0, 0.08));
        }
        let pinned_r = rect_f(seg.left + 2.0, seg.top + 2.0, 79.0, 22.0);
        let all_r = rect_f(seg.left + 85.0, seg.top + 2.0, 79.0, 22.0);
        for (r, label, tab_kind) in [
            (pinned_r, "Pinned", StartTab::Pinned),
            (all_r, "All Apps", StartTab::AllApps),
        ] {
            let active = self.tab == tab_kind && self.query.is_empty();
            let hov = hover_pos
                .map(|(mx, my)| point_in_rect(mx, my, r))
                .unwrap_or(false);
            if active {
                self.surface
                    .fill_rounded_rect(r, 11.0, tokens.active_pill_fill);
                if tokens.is_liquid {
                    self.surface
                        .stroke_rounded_rect(r, 11.0, 0.8, tokens.active_pill_rim);
                }
            } else if hov {
                self.surface
                    .fill_rounded_rect(r, 11.0, tokens.hover_fill);
            }
            self.surface.draw_text_themed(
                cfg,
                label,
                &self.fmt_tab,
                r,
                if active {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                },
            );
            self.tab_hits.push((r, tab_kind));
        }

        // 5-column crisp app icon grid (sub-pixel scrolled & clipped cleanly to viewport)
        let clip_rect = rect_f(0.0, grid_y, self.w, viewport_bottom - grid_y);
        unsafe {
            self.surface
                .dc
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        for (rel_idx, item) in self.cached_items[start_idx..visible_end].iter().enumerate() {
            let abs_idx = start_idx + rel_idx;
            let row = abs_idx / cols;
            let col = abs_idx % cols;
            let cx = grid_x + col as f32 * cell_w;
            let cy = grid_y + row as f32 * cell_h - self.scroll_y;
            let tile = rect_f(cx + 4.0, cy + 2.0, cell_w - 8.0, cell_h - 6.0);

            let hovered = hover_pos
                .map(|(mx, my)| point_in_rect(mx, my, tile) && my >= grid_y && my <= viewport_bottom)
                .unwrap_or(false);
            if hovered {
                if tokens.is_liquid {
                    self.surface.draw_themed_card(cfg, tile, 12.0, true);
                } else {
                    self.surface
                        .fill_rounded_rect(tile, 12.0, (1.0, 1.0, 1.0, 0.11));
                    self.surface
                        .stroke_rounded_rect(tile, 12.0, 1.0, (1.0, 1.0, 1.0, 0.14));
                }
            }

            let icon_s = 36.0;
            let ix = tile.left + (tile.right - tile.left - icon_s) * 0.5;
            let iy = tile.top + 10.0;
            if let Some(bmp) = self.gpu_icons.get(&item.target) {
                self.surface
                    .draw_bitmap(bmp, rect_f(ix, iy, icon_s, icon_s), 1.0);
            } else {
                self.surface.fill_rounded_rect(
                    rect_f(ix, iy, icon_s, icon_s),
                    9.0,
                    (1.0, 1.0, 1.0, 0.12),
                );
                let first = item.name.chars().next().unwrap_or('A').to_string();
                self.surface.draw_text_themed(
                    cfg,
                    &first,
                    &self.fmt_tab,
                    rect_f(ix, iy, icon_s, icon_s),
                    tokens.text_primary,
                );
            }

            self.surface.draw_text_themed(
                cfg,
                &item.name,
                &self.fmt_app,
                rect_f(tile.left + 4.0, iy + icon_s + 6.0, tile.right - tile.left - 8.0, 22.0),
                if tokens.is_liquid {
                    tokens.text_primary
                } else {
                    (0.90, 0.92, 0.96, 0.96)
                },
            );

            let hit_top = tile.top.max(grid_y);
            let hit_bottom = tile.bottom.min(viewport_bottom);
            if hit_bottom > hit_top {
                let hit_rect = D2D_RECT_F {
                    left: tile.left,
                    top: hit_top,
                    right: tile.right,
                    bottom: hit_bottom,
                };
                self.hits.push(HitItem {
                    rect: hit_rect,
                    action: StartMenuAction::Launch(item.target.clone(), item.name.clone()),
                });
                if is_launchable_start_app_target(&item.target) {
                    self.app_hits.push((hit_rect, item.clone()));
                }
            }
        }

        unsafe {
            self.surface.dc.PopAxisAlignedClip();
        }

        // Subtle vertical pill scrollbar indicator when scrollable
        if self.max_scroll_px > 1.0 && total_h > 0.0 {
            let track_h = viewport_h - 8.0;
            let thumb_h = ((viewport_h / total_h) * track_h).clamp(24.0, track_h);
            let thumb_y = grid_y + 4.0 + (self.scroll_y / self.max_scroll_px) * (track_h - thumb_h);
            self.surface.fill_rounded_rect(
                rect_f(self.w - 9.0, thumb_y, 3.5, thumb_h),
                1.75,
                (1.0, 1.0, 1.0, 0.28),
            );
        }

        // Bottom user & power footer
        self.surface
            .draw_line(18.0, foot_y, self.w - 18.0, foot_y, 1.0, tokens.divider);

        // User avatar badge
        let av = rect_f(22.0, foot_y + 12.0, 28.0, 28.0);
        self.surface
            .fill_rounded_rect(av, 14.0, (0.35, 0.55, 0.96, 0.35));
        let init = self
            .username
            .chars()
            .next()
            .unwrap_or('U')
            .to_ascii_uppercase()
            .to_string();
        self.surface
            .draw_text_themed(cfg, &init, &self.fmt_tab, av, tokens.text_primary);
        self.surface.draw_text_themed(
            cfg,
            &self.username,
            &self.fmt_user,
            rect_f(58.0, foot_y + 12.0, 150.0, 28.0),
            tokens.text_primary,
        );

        let footer_btns = footer_buttons(windows_update_pending);
        let btn_rects = footer_button_rects(self.w, self.h);
        let mut hovered_tip: Option<(&'static str, f32)> = None;

        for ((label, icon_kind, act), r) in footer_btns.into_iter().zip(btn_rects) {
            let hov = hover_pos
                .map(|(mx, my)| point_in_rect(mx, my, r))
                .unwrap_or(false);
            let is_power = icon_kind == 4;
            let icx = r.left + FOOTER_BTN_SIZE * 0.5;
            let icy = r.top + FOOTER_BTN_SIZE * 0.5;

            if hov {
                hovered_tip = Some((label, icx));
            }

            self.surface.fill_rounded_rect(
                r,
                16.0,
                if hov {
                    if is_power {
                        (0.92, 0.28, 0.30, 0.28)
                    } else {
                        (1.0, 1.0, 1.0, 0.16)
                    }
                } else {
                    (1.0, 1.0, 1.0, 0.07)
                },
            );
            if hov {
                self.surface.stroke_rounded_rect(
                    r,
                    16.0,
                    0.9,
                    if is_power {
                        (0.98, 0.42, 0.44, 0.42)
                    } else {
                        (1.0, 1.0, 1.0, 0.18)
                    },
                );
            }

            let ic = if hov && is_power {
                (1.0, 0.64, 0.66, 1.0)
            } else if hov {
                (0.98, 0.99, 1.0, 1.0)
            } else {
                (0.86, 0.89, 0.95, 0.92)
            };

            match icon_kind {
                0 => {
                    // Files: clean modern folder icon
                    self.surface
                        .fill_rounded_rect(rect_f(icx - 6.6, icy - 5.2, 5.4, 2.8), 1.1, ic);
                    self.surface.fill_rounded_rect(
                        rect_f(icx - 6.6, icy - 3.4, 13.2, 9.0),
                        2.1,
                        (ic.0, ic.1, ic.2, 0.16),
                    );
                    self.surface
                        .stroke_rounded_rect(rect_f(icx - 6.6, icy - 3.4, 13.2, 9.0), 2.1, 1.45, ic);
                }
                1 => {
                    // Settings: crisp modern gear icon (inner ring + outer ring + 8 radial teeth)
                    self.surface.stroke_ellipse(icx, icy, 2.3, 2.3, 1.4, ic);
                    self.surface.stroke_ellipse(icx, icy, 5.1, 5.1, 1.5, ic);
                    for i in 0..8 {
                        let a = (i as f32 * 45.0).to_radians();
                        self.surface.draw_line(
                            icx + 5.1 * a.cos(),
                            icy + 5.1 * a.sin(),
                            icx + 7.1 * a.cos(),
                            icy + 7.1 * a.sin(),
                            1.55,
                            ic,
                        );
                    }
                }
                2 => {
                    // Lock: U-shackle via draw_arc + rounded padlock body + keyhole dot
                    self.surface
                        .draw_arc(icx, icy - 2.3, 3.2, 180.0, 180.0, 1.5, ic);
                    self.surface
                        .draw_line(icx - 3.2, icy - 2.3, icx - 3.2, icy - 0.6, 1.5, ic);
                    self.surface
                        .draw_line(icx + 3.2, icy - 2.3, icx + 3.2, icy - 0.6, 1.5, ic);
                    self.surface
                        .fill_rounded_rect(rect_f(icx - 5.3, icy - 0.8, 10.6, 7.2), 2.1, ic);
                    self.surface
                        .fill_ellipse(icx, icy + 2.7, 1.2, 1.2, (0.08, 0.09, 0.12, 0.95));
                }
                3 => {
                    // Restart: curved circular arrow via draw_arc + clean arrowhead
                    self.surface
                        .draw_arc(icx, icy, 5.6, -50.0, 275.0, 1.55, ic);
                    let tip_x = icx + 5.6 * (-50.0f32).to_radians().cos();
                    let tip_y = icy + 5.6 * (-50.0f32).to_radians().sin();
                    self.surface.fill_triangle(
                        (tip_x - 2.6, tip_y + 1.0),
                        (tip_x + 2.2, tip_y + 1.9),
                        (tip_x + 0.9, tip_y - 2.6),
                        ic,
                    );
                }
                5 => {
                    // Sleep: crisp crescent moon via two joined draw_arc curves
                    self.surface
                        .draw_arc(icx, icy, 5.8, 10.0, 250.0, 1.55, ic);
                    self.surface
                        .draw_arc(icx + 2.546, icy - 2.546, 4.759, 48.29, 173.42, 1.55, ic);
                }
                6 => {
                    // Windows Update: twin circular sync arcs with arrowheads
                    let sync_r = 5.4;
                    for (start_deg, end_deg) in [(-150.0f32, -30.0f32), (30.0f32, 150.0f32)] {
                        self.surface
                            .draw_arc(icx, icy, sync_r, start_deg, 120.0, 1.5, ic);
                        let rad = end_deg.to_radians();
                        let (cos_a, sin_a) = (rad.cos(), rad.sin());
                        let ex = icx + sync_r * cos_a;
                        let ey = icy + sync_r * sin_a;
                        let (tx, ty) = (-sin_a, cos_a);
                        let (rx, ry) = (cos_a, sin_a);
                        self.surface.fill_triangle(
                            (ex + tx * 1.4, ey + ty * 1.4),
                            (ex - tx * 1.9 + rx * 2.1, ey - ty * 1.9 + ry * 2.1),
                            (ex - tx * 1.9 - rx * 2.1, ey - ty * 1.9 - ry * 2.1),
                            ic,
                        );
                    }
                }
                _ => {
                    // Power: open-top arc via draw_arc + vertical top stem
                    self.surface
                        .draw_arc(icx, icy + 0.6, 5.5, -50.0, 280.0, 1.6, ic);
                    self.surface
                        .draw_line(icx, icy - 6.5, icx, icy - 1.0, 1.65, ic);
                }
            }

            if windows_update_pending && (icon_kind == 6 || icon_kind == 3 || icon_kind == 4) {
                let dot_x = r.right - 5.5;
                let dot_y = r.top + 5.5;
                self.surface
                    .fill_ellipse(dot_x, dot_y, 3.8, 3.8, (0.96, 0.62, 0.04, 0.28));
                self.surface
                    .fill_ellipse(dot_x, dot_y, 2.3, 2.3, (0.96, 0.62, 0.04, 1.0));
            }

            self.hits.push(HitItem { rect: r, action: act });
        }

        // Floating smoked-glass micro-tooltip pill above hovered footer icon button
        if let Some((tip_label, tip_cx)) = hovered_tip {
            let tip_w = footer_tooltip_width(tip_label);
            let tip_x = (tip_cx - tip_w * 0.5).clamp(12.0, self.w - tip_w - 12.0);
            let tip_r = rect_f(tip_x, foot_y - 24.0, tip_w, 22.0);
            self.surface
                .fill_rounded_rect(tip_r, 7.0, (0.06, 0.065, 0.075, 0.95));
            self.surface
                .stroke_rounded_rect(tip_r, 7.0, 0.9, (1.0, 1.0, 1.0, 0.16));
            self.surface
                .draw_text(tip_label, &self.fmt_btn, tip_r, (0.96, 0.97, 1.0, 0.98));
        }

        if animating_open {
            unsafe {
                self.surface.dc.PopLayer();
                self.surface.dc.SetTransform(&Matrix3x2::identity());
            }
        }

        self.surface.end_draw();
    }
}

const FOOTER_BTN_SIZE: f32 = 32.0;
const FOOTER_BTN_GAP: f32 = 8.0;

fn footer_buttons(windows_update_pending: bool) -> [(&'static str, u8, StartMenuAction); 7] {
    [
        (
            "Files",
            0,
            StartMenuAction::Launch("explorer.exe".into(), "File Explorer".into()),
        ),
        (
            "Settings",
            1,
            StartMenuAction::Launch("ms-settings:".into(), "Windows Settings".into()),
        ),
        (
            if windows_update_pending {
                "Update Ready"
            } else {
                "Update"
            },
            6,
            StartMenuAction::Launch("ms-settings:windowsupdate".into(), "Windows Update".into()),
        ),
        ("Lock", 2, StartMenuAction::LockPc),
        ("Sleep", 5, StartMenuAction::SleepPc),
        (
            if windows_update_pending {
                "Update & Restart"
            } else {
                "Restart"
            },
            3,
            if windows_update_pending {
                StartMenuAction::UpdateAndRestartPc
            } else {
                StartMenuAction::RestartPc
            },
        ),
        (
            if windows_update_pending {
                "Update & Shut Down"
            } else {
                "Shut Down"
            },
            4,
            if windows_update_pending {
                StartMenuAction::UpdateAndShutDownPc
            } else {
                StartMenuAction::ShutDownPc
            },
        ),
    ]
}

fn footer_button_rects(w: f32, h: f32) -> [D2D_RECT_F; 7] {
    let foot_y = h - 54.0;
    let btn_y = foot_y + 11.0;
    let total_w = 7.0 * FOOTER_BTN_SIZE + 6.0 * FOOTER_BTN_GAP;
    let start_x = w - 20.0 - total_w;
    std::array::from_fn(|i| {
        let x = start_x + i as f32 * (FOOTER_BTN_SIZE + FOOTER_BTN_GAP);
        rect_f(x, btn_y, FOOTER_BTN_SIZE, FOOTER_BTN_SIZE)
    })
}

fn footer_tooltip_width(label: &str) -> f32 {
    (label.len() as f32 * 6.8 + 18.0).clamp(48.0, 148.0)
}

fn is_launchable_start_app_target(target: &str) -> bool {
    let trimmed = target.trim();
    !trimmed.is_empty() && !trimmed.to_ascii_lowercase().starts_with("action:")
}

fn inverse_start_open_point(x: f32, y: f32, w: f32, h: f32, open_anim: f32) -> (f32, f32) {
    if open_anim >= 0.999 {
        return (x, y);
    }
    let t = open_anim.clamp(0.0, 1.0);
    let scale = 0.955 + 0.045 * t;
    let slide_y = (1.0 - t) * 14.0;
    let cx = w * 0.5;
    let cy = h;
    (cx + (x - cx) / scale, cy + (y - slide_y - cy) / scale)
}

#[cfg(test)]
fn compute_start_app_hit_rects(
    items: &[AppEntry],
    w: f32,
    h: f32,
    scroll_y: f32,
) -> Vec<(D2D_RECT_F, AppEntry)> {
    let cols = 5usize;
    let grid_x = 20.0;
    let grid_y = 108.0;
    let cell_w = (w - 40.0) / cols as f32;
    let cell_h = 84.0;
    let foot_y = h - 54.0;
    let viewport_bottom = foot_y - 6.0;

    let mut out = Vec::new();
    for (abs_idx, item) in items.iter().enumerate() {
        if !is_launchable_start_app_target(&item.target) {
            continue;
        }
        let row = abs_idx / cols;
        let col = abs_idx % cols;
        let cx = grid_x + col as f32 * cell_w;
        let cy = grid_y + row as f32 * cell_h - scroll_y;
        let tile = rect_f(cx + 4.0, cy + 2.0, cell_w - 8.0, cell_h - 6.0);
        let hit_top = tile.top.max(grid_y);
        let hit_bottom = tile.bottom.min(viewport_bottom);
        if hit_bottom > hit_top {
            out.push((
                D2D_RECT_F {
                    left: tile.left,
                    top: hit_top,
                    right: tile.right,
                    bottom: hit_bottom,
                },
                item.clone(),
            ));
        }
    }
    out
}

fn start_app_entry_at_hits(
    hits: &[(D2D_RECT_F, AppEntry)],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    open_anim: f32,
) -> Option<AppEntry> {
    let (x, y) = inverse_start_open_point(x, y, w, h, open_anim);
    for (r, entry) in hits {
        if point_in_rect(x, y, *r) {
            return Some(entry.clone());
        }
    }
    None
}

fn step_open_anim(open_anim: &mut f32, dt: f32, rate: f32) -> bool {
    if *open_anim >= 1.0 {
        return false;
    }
    let dt_c = dt.clamp(0.0, 0.05);
    *open_anim += (1.0 - *open_anim) * (1.0 - (-rate * dt_c).exp());
    if *open_anim >= 0.996 {
        *open_anim = 1.0;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{
        compute_start_app_hit_rects, footer_button_rects, footer_buttons, footer_tooltip_width,
        start_app_entry_at_hits, step_open_anim, StartMenuAction, START_H, START_W,
    };
    use crate::overlays::catalog::AppCatalog;
    use crate::shell::windows::DockAppItem;

    #[test]
    fn start_menu_open_anim_settles_to_idle() {
        let mut anim = 0.0f32;
        let mut frames = 0;
        while step_open_anim(&mut anim, 1.0 / 60.0, 24.0) {
            frames += 1;
            assert!(frames < 60, "open_anim should settle well under 1s");
        }
        assert_eq!(anim, 1.0);
        assert!((10..=20).contains(&frames), "expected ~180-210ms (10-20 frames at 60fps), got {frames}");
        assert!(!step_open_anim(&mut anim, 1.0 / 60.0, 24.0));
    }

    #[test]
    fn footer_buttons_fit_inside_start_w_with_margin_from_username_and_tooltip_fits() {
        let rects = footer_button_rects(START_W as f32, START_H as f32);
        assert_eq!(rects.len(), 7);
        // Username occupies x = 58..208; 7 buttons should start at 268 (> 208) and end at 540
        assert_eq!(rects[0].left, 268.0);
        assert!(rects[0].left > 208.0);
        assert_eq!(rects[6].right, START_W as f32 - 20.0);
        for pair in rects.windows(2) {
            assert_eq!(pair[1].left - pair[0].right, 8.0);
        }

        let tip = "Update & Shut Down";
        let tip_w = footer_tooltip_width(tip);
        assert!(tip_w >= tip.len() as f32 * 6.8 + 18.0 - 0.01);
        assert!(tip_w <= 148.0);

        let idle = footer_buttons(false);
        assert_eq!(idle[2].0, "Update");
        assert_eq!(
            idle[2].2,
            StartMenuAction::Launch("ms-settings:windowsupdate".into(), "Windows Update".into())
        );
        assert_eq!(idle[5], ("Restart", 3, StartMenuAction::RestartPc));
        assert_eq!(idle[6], ("Shut Down", 4, StartMenuAction::ShutDownPc));

        let pending = footer_buttons(true);
        assert_eq!(pending[2].0, "Update Ready");
        assert_eq!(
            pending[2].2,
            StartMenuAction::Launch("ms-settings:windowsupdate".into(), "Windows Update".into())
        );
        assert_eq!(
            pending[5],
            ("Update & Restart", 3, StartMenuAction::UpdateAndRestartPc)
        );
        assert_eq!(
            pending[6],
            ("Update & Shut Down", 4, StartMenuAction::UpdateAndShutDownPc)
        );
    }

    #[test]
    fn start_menu_right_click_hits_app_tiles_and_ignores_tabs_footer_and_clipped_rows() {
        let pins = vec![
            DockAppItem {
                id: "pin:notepad".into(),
                name: "Notepad".into(),
                launch_target: r"C:\Windows\notepad.exe".into(),
                exe_path: r"C:\Windows\notepad.exe".into(),
                package_family: None,
                is_pinned: true,
                is_running: false,
                is_active: false,
                hwnds: Vec::new(),
                window_titles: Vec::new(),
                icon: None,
            },
            DockAppItem {
                id: "pin:calc".into(),
                name: "Calculator".into(),
                launch_target: r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
                    .into(),
                exe_path: String::new(),
                package_family: Some("microsoft.windowscalculator_8wekyb3d8bbwe".into()),
                is_pinned: true,
                is_running: false,
                is_active: false,
                hwnds: Vec::new(),
                window_titles: Vec::new(),
                icon: None,
            },
        ];
        let catalog = AppCatalog::start(&pins);
        let items = catalog.pinned_entries();
        assert!(items.len() >= 2);

        let w = START_W as f32;
        let h = START_H as f32;
        let hits = compute_start_app_hit_rects(&items, w, h, 0.0);
        assert!(hits.len() >= 2);

        // First tile hit returns Notepad
        let first_rect = hits[0].0;
        let fx = (first_rect.left + first_rect.right) * 0.5;
        let fy = (first_rect.top + first_rect.bottom) * 0.5;
        let hit = start_app_entry_at_hits(&hits, fx, fy, w, h, 1.0)
            .expect("right-clicking app tile must return AppEntry");
        assert_eq!(hit.name, items[0].name);
        assert_eq!(hit.target, items[0].target);

        // Mid-open animation inverse transform hits the same app tile
        let t = 0.5f32;
        let scale = 0.955 + 0.045 * t;
        let slide_y = (1.0 - t) * 14.0;
        let anim_x = w * 0.5 + (fx - w * 0.5) * scale;
        let anim_y = h + (fy - h) * scale + slide_y;
        let anim_hit = start_app_entry_at_hits(&hits, anim_x, anim_y, w, h, t)
            .expect("mid-animation right-click must map via inverse_open_point");
        assert_eq!(anim_hit.target, items[0].target);

        // Tab pills ("Pinned" at x=22..101, y=68..90; "All Apps" at x=105..184, y=68..90) return None
        assert!(start_app_entry_at_hits(&hits, 60.0, 78.0, w, h, 1.0).is_none());
        assert!(start_app_entry_at_hits(&hits, 140.0, 78.0, w, h, 1.0).is_none());

        // Footer power & system buttons return None
        for r in footer_button_rects(w, h) {
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            assert!(
                start_app_entry_at_hits(&hits, cx, cy, w, h, 1.0).is_none(),
                "footer button must not trigger app context menu"
            );
        }

        // Scroll clipping: scrolling first row above grid_y (108.0) prevents hits in header/tab area
        let scrolled_hits = compute_start_app_hit_rects(&items, w, h, 90.0);
        assert!(start_app_entry_at_hits(&scrolled_hits, fx, 95.0, w, h, 1.0).is_none());
    }
}
