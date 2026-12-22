use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::overlays::catalog::{evaluate_math, AppCatalog};
use crate::sys::everything;
use std::collections::HashMap;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_OPTIONS1_NONE,
    D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

pub const SPOTLIGHT_W: u32 = 560;
pub const SPOTLIGHT_H: u32 = 410;

#[derive(Debug, Clone)]
pub enum SpotlightAction {
    Launch(String, String),
    CopyMath(String),
    WebSearch(String),
    OpenFile(String),
}

#[derive(Debug, Clone)]
struct SpotRow {
    title: String,
    subtitle: String,
    badge: String,
    icon_target: Option<String>,
    action: SpotlightAction,
}

pub struct SpotlightView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    open_anim: f32,
    query: String,
    cached_query: String,
    cached_entries_ver: u64,
    selected: usize,
    mouse_pos: Option<(f32, f32)>,
    rows: Vec<SpotRow>,
    row_rects: Vec<D2D_RECT_F>,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
    fmt_input: IDWriteTextFormat,
    fmt_title: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_badge: IDWriteTextFormat,
}

impl SpotlightView {
    pub fn new(gfx: &GfxContext, hwnd: HWND, dpi_scale: f32, acrylic: bool) -> windows::core::Result<Self> {
        let pw = (SPOTLIGHT_W as f32 * dpi_scale).round() as u32;
        let ph = (SPOTLIGHT_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }

        Ok(Self {
            visible: false,
            surface,
            w: SPOTLIGHT_W as f32,
            h: SPOTLIGHT_H as f32,
            open_anim: 1.0,
            query: String::new(),
            cached_query: String::new(),
            cached_entries_ver: u64::MAX,
            selected: 0,
            mouse_pos: None,
            rows: Vec::new(),
            row_rects: Vec::new(),
            gpu_icons: HashMap::new(),
            fmt_input: gfx.create_text_format(16.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_title: gfx.create_text_format(13.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_sub: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_badge: gfx.create_text_format(10.5, FontWeight::SemiBold, TextAlign::Right, false)?,
        })
    }

    pub fn reset_open(&mut self) {
        self.query.clear();
        self.cached_entries_ver = u64::MAX;
        self.selected = 0;
        self.mouse_pos = None;
        self.open_anim = 0.0;
        self.visible = true;
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        step_open_anim(&mut self.open_anim, dt, 26.0)
    }

    pub fn invalidate_catalog(&mut self) {
        self.cached_entries_ver = u64::MAX;
    }

    fn hovered_index(&self) -> Option<usize> {
        let (mx, my) = self.hover_point()?;
        self.row_rects
            .iter()
            .position(|r| point_in_rect(mx, my, *r))
    }

    fn hover_point(&self) -> Option<(f32, f32)> {
        self.mouse_pos.map(|(x, y)| self.inverse_open_point(x, y))
    }

    fn inverse_open_point(&self, x: f32, y: f32) -> (f32, f32) {
        if self.open_anim >= 0.999 {
            return (x, y);
        }
        let t = self.open_anim.clamp(0.0, 1.0);
        let scale = 0.96 + 0.04 * t;
        let slide_y = (1.0 - t) * -10.0;
        let cx = self.w * 0.5;
        let cy = self.h * 0.35;
        (cx + (x - cx) / scale, cy + (y - slide_y - cy) / scale)
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) -> bool {
        let old_hov = self.hovered_index();
        self.mouse_pos = pos;
        let new_hov = self.hovered_index();
        old_hov != new_hov
    }

    pub fn on_char(&mut self, ch: char) {
        if ch == '\x08' {
            self.query.pop();
            self.selected = 0;
        } else if !ch.is_control() && self.query.len() < 72 {
            self.query.push(ch);
            self.selected = 0;
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let n = self.rows.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(n)) as usize;
    }

    pub fn activate_selected(&self) -> Option<SpotlightAction> {
        self.rows.get(self.selected).map(|r| r.action.clone())
    }

    pub fn on_click(&self, x: f32, y: f32) -> Option<SpotlightAction> {
        let (x, y) = self.inverse_open_point(x, y);
        for (i, r) in self.row_rects.iter().enumerate() {
            if point_in_rect(x, y, *r) {
                return self.rows.get(i).map(|row| row.action.clone());
            }
        }
        None
    }

    fn rebuild_rows(&mut self, catalog: &AppCatalog) {
        let mut rows = Vec::new();
        let q = self.query.trim();

        if let Some(ans) = evaluate_math(q) {
            rows.push(SpotRow {
                title: format!("= {}", ans),
                subtitle: tr!("{}  •  Press Enter to copy result").replace("{}", q),
                badge: tr!("CALC").to_string(),
                icon_target: None,
                action: SpotlightAction::CopyMath(ans),
            });
        }

        let matches = catalog.search(q, 6);
        for m in matches {
            let badge = if m.is_pinned {
                tr!("PINNED")
            } else if m.is_system {
                tr!("SYSTEM")
            } else {
                tr!("APP")
            };
            rows.push(SpotRow {
                title: m.name.clone(),
                subtitle: m.subtitle.clone(),
                badge: badge.to_string(),
                icon_target: Some(m.target.clone()),
                action: SpotlightAction::Launch(m.target, m.name),
            });
        }

        // Everything SDK full-disk file hits (degrades silently when unavailable).
        if everything::available() {
            for hit in everything::search(q, 5) {
                rows.push(SpotRow {
                    title: hit.name,
                    subtitle: hit.full_path.clone(),
                    badge: tr!("FILE").to_string(),
                    icon_target: None,
                    action: SpotlightAction::OpenFile(hit.full_path),
                });
            }
        }

        if !q.is_empty() && rows.len() < 7 {
            rows.push(SpotRow {
                title: tr!("Search Baidu for \"{}\"").replace("{}", q),
                subtitle: tr!("Open web search in default browser").to_string(),
                badge: tr!("WEB").to_string(),
                icon_target: None,
                action: SpotlightAction::WebSearch(q.to_string()),
            });
        }

        rows.truncate(7);
        if self.selected >= rows.len() {
            self.selected = 0;
        }
        self.rows = rows;
    }

    pub fn render(&mut self, gfx: &GfxContext, cfg: &AppConfig, catalog: &mut AppCatalog) {
        let entries_ver = catalog.entries_version();
        if self.query != self.cached_query || entries_ver != self.cached_entries_ver {
            self.rebuild_rows(catalog);
            self.cached_query = self.query.clone();
            self.cached_entries_ver = entries_ver;
        }

        for row in &self.rows {
            if let Some(ref tgt) = row.icon_target {
                if !self.gpu_icons.contains_key(tgt) {
                    if let Some(raw) = catalog.get_icon_async(tgt) {
                        if let Ok(bmp) = gfx.load_bitmap_from_bgra(
                            &self.surface.dc,
                            raw.width,
                            raw.height,
                            &raw.bgra,
                        ) {
                            self.gpu_icons.insert(tgt.clone(), bmp);
                        }
                    }
                }
            }
        }

        let hover_pos = self.hover_point();
        self.row_rects.clear();
        self.surface.begin_draw();

        let animating_open = self.open_anim < 0.999;
        if animating_open {
            let t = self.open_anim.clamp(0.0, 1.0);
            let scale = 0.96 + 0.04 * t;
            let slide_y = (1.0 - t) * -10.0;
            let opacity = (t * 1.15).clamp(0.0, 1.0);
            let cx = self.w * 0.5;
            let cy = self.h * 0.35;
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

        // Spotlight input row
        let search_col = if tokens.is_liquid {
            tokens.text_primary
        } else {
            (0.86, 0.89, 0.96, 0.95)
        };
        self.surface.stroke_ellipse(30.0, 29.0, 7.0, 7.0, 1.8, search_col);
        self.surface
            .draw_line(35.2, 34.2, 40.5, 39.5, 1.9, search_col);

        let placeholder = self.query.is_empty();
        let display_q = if placeholder {
            tr!("Search apps, calculate (24*16), or browse...")
        } else {
            &self.query
        };
        self.surface.draw_text_themed(
            cfg,
            display_q,
            &self.fmt_input,
            rect_f(52.0, 10.0, self.w - 110.0, 42.0),
            if placeholder {
                tokens.text_muted
            } else {
                tokens.text_primary
            },
        );

        // Esc hint chip
        self.surface
            .fill_rounded_rect(rect_f(self.w - 54.0, 19.0, 38.0, 22.0), 6.0, (1.0, 1.0, 1.0, if tokens.is_liquid { 0.14 } else { 0.08 }));
        self.surface.draw_text_themed(
            cfg,
            "ESC",
            &self.fmt_badge,
            rect_f(self.w - 58.0, 19.0, 36.0, 22.0),
            tokens.text_secondary,
        );

        self.surface
            .draw_line(16.0, 58.0, self.w - 16.0, 58.0, 1.0, tokens.divider);

        // Results list
        let mut y = 66.0;
        let row_h = 46.0;
        for (i, row) in self.rows.iter().enumerate() {
            let r = rect_f(12.0, y, self.w - 24.0, row_h - 4.0);
            let hovered = hover_pos
                .map(|(mx, my)| point_in_rect(mx, my, r))
                .unwrap_or(false);
            let active = i == self.selected || hovered;

            if active {
                if tokens.is_liquid {
                    self.surface.draw_themed_card(cfg, r, 10.0, hovered);
                } else {
                    self.surface
                        .fill_rounded_rect(r, 10.0, (1.0, 1.0, 1.0, 0.12));
                    self.surface
                        .stroke_rounded_rect(r, 10.0, 1.0, (1.0, 1.0, 1.0, 0.14));
                }
            }

            let icon_r = rect_f(r.left + 10.0, r.top + 7.0, 28.0, 28.0);
            if let Some(bmp) = row.icon_target.as_ref().and_then(|t| self.gpu_icons.get(t)) {
                self.surface.draw_bitmap(bmp, icon_r, 1.0);
            } else {
                self.surface
                    .fill_rounded_rect(icon_r, 8.0, (1.0, 1.0, 1.0, 0.10));
                let glyph = if row.badge == "CALC" {
                    "=".to_string()
                } else if row.badge == "WEB" {
                    "G".to_string()
                } else {
                    row.title
                        .chars()
                        .next()
                        .map(|c| c.to_ascii_uppercase().to_string())
                        .unwrap_or_else(|| "•".to_string())
                };
                self.surface.draw_text_themed(
                    cfg,
                    &glyph,
                    &self.fmt_title,
                    rect_f(icon_r.left + 9.0, icon_r.top, 20.0, 28.0),
                    tokens.text_primary,
                );
            }

            self.surface.draw_text_themed(
                cfg,
                &row.title,
                &self.fmt_title,
                rect_f(r.left + 48.0, r.top + 4.0, r.right - r.left - 120.0, 18.0),
                tokens.text_primary,
            );
            self.surface.draw_text_themed(
                cfg,
                &row.subtitle,
                &self.fmt_sub,
                rect_f(r.left + 48.0, r.top + 22.0, r.right - r.left - 120.0, 16.0),
                tokens.text_secondary,
            );
            self.surface.draw_text_themed(
                cfg,
                &row.badge,
                &self.fmt_badge,
                rect_f(r.right - 70.0, r.top + 12.0, 58.0, 18.0),
                tokens.text_muted,
            );

            self.row_rects.push(r);
            y += row_h;
        }

        // Quiet keyboard shortcut footer (Raycast / macOS Spotlight craft)
        let foot_y = self.h - 26.0;
        self.surface.draw_line(
            16.0,
            foot_y - 4.0,
            self.w - 16.0,
            foot_y - 4.0,
            1.0,
            tokens.divider,
        );
        self.surface.draw_text_themed(
            cfg,
            "↑↓ Navigate    ↵ Open    ESC Dismiss",
            &self.fmt_sub,
            rect_f(18.0, foot_y, self.w - 36.0, 18.0),
            tokens.text_muted,
        );

        if animating_open {
            unsafe {
                self.surface.dc.PopLayer();
                self.surface.dc.SetTransform(&Matrix3x2::identity());
            }
        }

        self.surface.end_draw();
    }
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
    use super::step_open_anim;

    #[test]
    fn spotlight_open_anim_settles_to_idle() {
        let mut anim = 0.0f32;
        let mut frames = 0;
        while step_open_anim(&mut anim, 1.0 / 60.0, 26.0) {
            frames += 1;
            assert!(frames < 60, "open_anim should settle well under 1s");
        }
        assert_eq!(anim, 1.0);
        assert!(frames >= 9 && frames <= 18, "expected ~170ms (9-18 frames at 60fps), got {frames}");
        assert!(!step_open_anim(&mut anim, 1.0 / 60.0, 26.0));
    }
}
