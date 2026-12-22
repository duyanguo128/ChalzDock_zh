use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::shell::tray::{enumerate_running_tray_apps, TrayAppItem};
use std::collections::HashMap;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    OpenApp(String),
    ForceStopApp(String, String),
    OpenNativeOverflow,
    Dismiss,
}

pub struct TrayPopupView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    apps: Vec<TrayAppItem>,
    scroll_row: usize,
    confirm_stop_idx: Option<usize>,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
    mouse_pos: Option<(f32, f32)>,
    tile_rects: Vec<(D2D_RECT_F, usize)>,
    hits: Vec<(D2D_RECT_F, TrayAction)>,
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
            apps: Vec::new(),
            scroll_row: 0,
            confirm_stop_idx: None,
            gpu_icons: HashMap::new(),
            mouse_pos: None,
            tile_rects: Vec::new(),
            hits: Vec::new(),
            fmt_hdr: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_muted: gfx.create_text_format(10.5, FontWeight::Normal, TextAlign::Center, false)?,
            fmt_footer: gfx.create_text_format(11.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_badge: gfx.create_text_format(10.5, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }

    /// Synchronizes both logical height and backing DirectComposition swapchain height to
    /// fit the current tray item rows snugly so Acrylic never blurs an empty region above the card.
    pub fn sync_surface_height(&mut self, dpi_scale: f32) -> f32 {
        let target_h = TrayLayout::card_height(self.apps.len());
        self.h = target_h;
        let pw = (self.w * dpi_scale).round() as u32;
        let ph = (target_h * dpi_scale).round() as u32;
        let _ = self.surface.resize(pw, ph, dpi_scale);
        target_h
    }

    pub fn refresh(&mut self) {
        self.apps = enumerate_running_tray_apps();
        self.confirm_stop_idx = None;
        let total_rows = self.apps.len().div_ceil(GRID_COLS);
        let max_scroll = total_rows.saturating_sub(MAX_VISIBLE_ROWS);
        if self.scroll_row > max_scroll {
            self.scroll_row = max_scroll;
        }
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        self.mouse_pos = pos;
    }

    pub fn on_wheel(&mut self, delta: i32) {
        let total_rows = self.apps.len().div_ceil(GRID_COLS);
        let max_scroll = total_rows.saturating_sub(MAX_VISIBLE_ROWS);
        if delta < 0 && self.scroll_row < max_scroll {
            self.scroll_row += 1;
        } else if delta > 0 && self.scroll_row > 0 {
            self.scroll_row -= 1;
        }
    }

    pub fn on_click(&mut self, x: f32, y: f32) -> Option<TrayAction> {
        if !point_in_rect(x, y, rect_f(0.0, 0.0, self.w, self.h)) {
            return Some(TrayAction::Dismiss);
        }
        // Reverse order so inline Stop / × corner badge wins over tile Open click
        for (r, act) in self.hits.iter().rev() {
            if point_in_rect(x, y, *r) {
                return Some(act.clone());
            }
        }
        if self.confirm_stop_idx.is_some() {
            self.confirm_stop_idx = None;
        }
        None
    }

    pub fn on_right_click(&mut self, x: f32, y: f32) -> bool {
        for (r, idx) in &self.tile_rects {
            if point_in_rect(x, y, *r) {
                self.confirm_stop_idx = if self.confirm_stop_idx == Some(*idx) {
                    None
                } else {
                    Some(*idx)
                };
                return true;
            }
        }
        self.confirm_stop_idx = None;
        true
    }

    pub fn render(&mut self, gfx: &GfxContext, cfg: &AppConfig) {
        for app in &self.apps {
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

        self.hits.clear();
        self.tile_rects.clear();
        self.surface.begin_draw();

        let layout = TrayLayout::new(self.w, self.h, self.apps.len());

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
            tr!("Tray"),
            &self.fmt_hdr,
            layout.title_rect,
            tokens.text_primary,
        );
        if !self.apps.is_empty() {
            self.surface
                .fill_rounded_rect(layout.count_pill, 8.0, (1.0, 1.0, 1.0, if tokens.is_liquid { 0.16 } else { 0.08 }));
            self.surface.draw_text_themed(
                cfg,
                &format!("{}", self.apps.len()),
                &self.fmt_badge,
                layout.count_pill,
                tokens.text_secondary,
            );
        }

        let ov_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.overflow_btn));
        if tokens.is_liquid {
            self.surface.draw_themed_card(cfg, layout.overflow_btn, 7.0, ov_hov);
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
        self.hits
            .push((layout.overflow_btn, TrayAction::OpenNativeOverflow));

        self.surface.draw_line(
            12.0,
            y0 + HEADER_H,
            self.w - 12.0,
            y0 + HEADER_H,
            1.0,
            tokens.divider,
        );

        let mut hovered_app_name: Option<String> = None;

        if self.apps.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                tr!("No background apps"),
                &self.fmt_muted,
                layout.grid_empty,
                tokens.text_muted,
            );
        } else {
            let start = self.scroll_row * GRID_COLS;
            let end = (start + MAX_VISIBLE_TILES).min(self.apps.len());
            for (slot, idx) in (start..end).enumerate() {
                let Some(&tile_r) = layout.tiles.get(slot) else {
                    break;
                };
                let app = &self.apps[idx];
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, tile_r));
                let confirming = self.confirm_stop_idx == Some(idx);

                if hov {
                    hovered_app_name = Some(app.name.clone());
                }

                if confirming {
                    self.surface
                        .fill_rounded_rect(tile_r, 11.0, (0.90, 0.25, 0.27, 0.18));
                    self.surface
                        .stroke_rounded_rect(tile_r, 11.0, 1.0, (0.96, 0.40, 0.42, 0.46));
                } else if tokens.is_liquid {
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

                // Crisp centered 24x24 app icon
                let icon_s = 24.0;
                let ix = tile_r.left + (TILE_SIZE - icon_s) * 0.5;
                let iy = tile_r.top + (TILE_SIZE - icon_s) * 0.5;
                if let Some(bmp) = self.gpu_icons.get(&app.id) {
                    self.surface
                        .draw_bitmap(bmp, rect_f(ix, iy, icon_s, icon_s), 1.0);
                } else {
                    self.surface.fill_rounded_rect(
                        rect_f(ix, iy, icon_s, icon_s),
                        7.0,
                        (1.0, 1.0, 1.0, 0.12),
                    );
                    let init = app.name.chars().next().unwrap_or('•').to_string();
                    self.surface.draw_text(
                        &init,
                        &self.fmt_badge,
                        rect_f(ix, iy, icon_s, icon_s),
                        (0.94, 0.96, 1.0, 0.96),
                    );
                }

                self.tile_rects.push((tile_r, idx));
                self.hits
                    .push((tile_r, TrayAction::OpenApp(app.exe_path.clone())));

                // Subtle top-right × stop corner badge only on hover when not already confirming
                if hov && !confirming {
                    let close_r = rect_f(tile_r.right - 16.0, tile_r.top + 2.0, 14.0, 14.0);
                    let c_hov = self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, close_r));
                    self.surface.fill_rounded_rect(
                        close_r,
                        7.0,
                        if c_hov {
                            (0.92, 0.26, 0.28, 0.94)
                        } else {
                            (0.08, 0.09, 0.12, 0.82)
                        },
                    );
                    let cx = (close_r.left + close_r.right) * 0.5;
                    let cy = (close_r.top + close_r.bottom) * 0.5;
                    let xc = (0.96, 0.97, 1.0, 0.96);
                    self.surface
                        .draw_line(cx - 2.6, cy - 2.6, cx + 2.6, cy + 2.6, 1.3, xc);
                    self.surface
                        .draw_line(cx + 2.6, cy - 2.6, cx - 2.6, cy + 2.6, 1.3, xc);
                    self.hits.push((
                        close_r,
                        TrayAction::ForceStopApp(app.exe_path.clone(), app.name.clone()),
                    ));
                }
            }

            let total_rows = self.apps.len().div_ceil(GRID_COLS);
            if total_rows > MAX_VISIBLE_ROWS {
                let grid_h = MAX_VISIBLE_ROWS as f32 * TILE_SIZE
                    + (MAX_VISIBLE_ROWS - 1) as f32 * TILE_GAP;
                let thumb_h = (grid_h * MAX_VISIBLE_ROWS as f32 / total_rows as f32).max(20.0);
                let max_s = (total_rows - MAX_VISIBLE_ROWS) as f32;
                let frac = self.scroll_row as f32 / max_s;
                let thumb_y = layout.grid_top + (grid_h - thumb_h) * frac;
                self.surface.fill_rounded_rect(
                    rect_f(self.w - 5.5, thumb_y, 2.5, thumb_h),
                    1.25,
                    (1.0, 1.0, 1.0, 0.26),
                );
            }
        }

        // Bottom context bar: confirms Stop on right-click, shows hovered app name, or quiet status
        self.surface.draw_line(
            12.0,
            layout.footer_rect.top - 2.0,
            self.w - 12.0,
            layout.footer_rect.top - 2.0,
            1.0,
            (1.0, 1.0, 1.0, 0.07),
        );

        if let Some(idx) = self.confirm_stop_idx.filter(|&i| i < self.apps.len()) {
            let app = &self.apps[idx];
            self.surface.draw_text(
                &format!("Stop {}?", app.name),
                &self.fmt_footer,
                rect_f(
                    layout.footer_rect.left,
                    layout.footer_rect.top,
                    layout.confirm_btn.left - layout.footer_rect.left - 8.0,
                    layout.footer_rect.bottom - layout.footer_rect.top,
                ),
                (0.96, 0.90, 0.92, 0.96),
            );
            let s_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.confirm_btn));
            self.surface.fill_rounded_rect(
                layout.confirm_btn,
                7.0,
                if s_hov {
                    (0.94, 0.26, 0.28, 0.95)
                } else {
                    (0.88, 0.24, 0.26, 0.78)
                },
            );
            self.surface.draw_text(
                tr!("Stop"),
                &self.fmt_badge,
                layout.confirm_btn,
                (1.0, 0.96, 0.96, 1.0),
            );
            self.hits.push((
                layout.confirm_btn,
                TrayAction::ForceStopApp(app.exe_path.clone(), app.name.clone()),
            ));
        } else if let Some(name) = hovered_app_name {
            self.surface.draw_text(
                &name,
                &self.fmt_footer,
                layout.footer_rect,
                (0.96, 0.97, 1.0, 0.96),
            );
        } else {
            let idle = if self.apps.is_empty() {
                tr!("Tray clear").to_string()
            } else {
                format!(
                    "{} app{} running",
                    self.apps.len(),
                    if self.apps.len() == 1 { "" } else { "s" }
                )
            };
            self.surface.draw_text(
                &idle,
                &self.fmt_muted,
                layout.footer_rect,
                (0.68, 0.72, 0.80, 0.84),
            );
        }

        self.surface.end_draw();
    }

    fn draw_overflow_grid_icon(&self, cx: f32, cy: f32, rgba: (f32, f32, f32, f32)) {
        // Minimal 2x2 rounded square grid glyph for Windows native tray overflow
        let s = 3.4f32;
        let gap = 2.0f32;
        for dx in [-s - gap * 0.5, gap * 0.5] {
            for dy in [-s - gap * 0.5, gap * 0.5] {
                self.surface
                    .stroke_rounded_rect(rect_f(cx + dx, cy + dy, s, s), 1.0, 1.15, rgba);
            }
        }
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
    confirm_btn: D2D_RECT_F,
}

impl TrayLayout {
    fn card_height(app_count: usize) -> f32 {
        let rows = app_count.div_ceil(GRID_COLS).clamp(1, MAX_VISIBLE_ROWS);
        let grid_h = rows as f32 * TILE_SIZE + rows.saturating_sub(1) as f32 * TILE_GAP;
        (HEADER_H + GRID_TOP_PAD + grid_h + 8.0 + FOOTER_H + BOTTOM_PAD).min(TRAY_H as f32)
    }

    fn new(w: f32, h: f32, app_count: usize) -> Self {
        let rows = app_count.div_ceil(GRID_COLS).clamp(1, MAX_VISIBLE_ROWS);
        let grid_h = rows as f32 * TILE_SIZE + rows.saturating_sub(1) as f32 * TILE_GAP;
        let card_h = Self::card_height(app_count).min(h);
        let y0 = (h - card_h).max(0.0);
        let card_rect = rect_f(0.0, y0, w, card_h);

        let title_rect = rect_f(14.0, y0 + 8.0, 36.0, 18.0);
        let count_pill = rect_f(48.0, y0 + 9.0, 22.0, 16.0);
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
        let confirm_btn = rect_f(w - 64.0, footer_y + 2.0, 50.0, FOOTER_H - 8.0);

        Self {
            card_rect,
            title_rect,
            count_pill,
            overflow_btn,
            grid_top,
            grid_empty: rect_f(14.0, grid_top, w - 28.0, TILE_SIZE),
            tiles,
            footer_rect,
            confirm_btn,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    #[test]
    fn tray_grid_layout_fits_compactly_and_tiles_are_disjoint() {
        for count in [0usize, 1, 5, 12, 16] {
            let layout = TrayLayout::new(TRAY_W as f32, TRAY_H as f32, count);
            assert!(layout.card_rect.top >= 0.0);
            assert!((layout.card_rect.bottom - TRAY_H as f32).abs() < 0.01);
            assert!(layout.overflow_btn.right <= TRAY_W as f32 - 8.0);
            assert!(layout.footer_rect.bottom <= layout.card_rect.bottom);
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
        // 5 apps = 2 rows, significantly shorter than full 3-row max height;
        // when sized to TrayLayout::card_height(count), card_rect starts cleanly at y=0 (no top gap).
        let l5 = TrayLayout::new(TRAY_W as f32, TRAY_H as f32, 5);
        let l12 = TrayLayout::new(TRAY_W as f32, TRAY_H as f32, 12);
        assert!(l5.card_rect.top > l12.card_rect.top);
        let snug_h = TrayLayout::card_height(5);
        let snug = TrayLayout::new(TRAY_W as f32, snug_h, 5);
        assert!(snug.card_rect.top.abs() < 0.01);
        assert!((snug.card_rect.bottom - snug_h).abs() < 0.01);
    }
}
