use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::overlays::catalog::{
    evaluate_math, evaluate_unit_conversion, match_spotlight_commands, AppCatalog,
    SpotlightCommandKind,
};
use std::collections::{HashMap, HashSet};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_OPTIONS1_NONE,
    D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

pub const SPOTLIGHT_W: u32 = 560;
pub const SPOTLIGHT_VISIBLE_ROWS: usize = 10;
/// 66px header + rows + 68px footer chrome.
pub const SPOTLIGHT_H: u32 = (66 + SPOTLIGHT_VISIBLE_ROWS * 46 + 68) as u32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotlightAction {
    Launch(String, String),
    CopyMath(String),
    CopyConversion(String),
    RunCommand(SpotlightCommandKind),
    KillApp {
        pid: u32,
        creation_time: u64,
        name: String,
        exe_stem: String,
    },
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
    scroll: usize,
    caret_clock: f32,
    caret_on: bool,
    mouse_pos: Option<(f32, f32)>,
    rows: Vec<SpotRow>,
    row_rects: Vec<D2D_RECT_F>,
    running_apps: Vec<(u32, u64, String, String)>,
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
            scroll: 0,
            caret_clock: 0.0,
            caret_on: true,
            mouse_pos: None,
            rows: Vec::new(),
            row_rects: Vec::new(),
            running_apps: Vec::new(),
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
        self.scroll = 0;
        self.caret_clock = 0.0;
        self.caret_on = true;
        self.mouse_pos = None;
        self.open_anim = 0.0;
        self.visible = true;
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        let anim = step_open_anim(&mut self.open_anim, dt, 26.0);
        self.caret_clock = (self.caret_clock + dt.clamp(0.0, 0.1)) % 1.08;
        let on = self.caret_clock < 0.56;
        if on != self.caret_on {
            self.caret_on = on;
            true
        } else {
            anim
        }
    }

    pub fn invalidate_catalog(&mut self) {
        self.cached_entries_ver = u64::MAX;
    }

    pub fn set_running_apps(&mut self, apps: Vec<(u32, u64, String, String)>) {
        if self.running_apps != apps {
            self.running_apps = apps;
            self.cached_entries_ver = u64::MAX;
        }
    }

    fn hovered_index(&self) -> Option<usize> {
        let (mx, my) = self.hover_point()?;
        self.row_rects
            .iter()
            .position(|r| point_in_rect(mx, my, *r))
            .map(|i| self.scroll + i)
    }

    fn hover_point(&self) -> Option<(f32, f32)> {
        self.mouse_pos.map(|(x, y)| self.inverse_open_point(x, y))
    }

    fn inverse_open_point(&self, x: f32, y: f32) -> (f32, f32) {
        inverse_spotlight_open_point(x, y, self.w, self.h, self.open_anim)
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
            self.scroll = 0;
        } else if !ch.is_control() && self.query.len() < 72 {
            self.query.push(ch);
            self.selected = 0;
            self.scroll = 0;
        }
        self.caret_clock = 0.0;
        self.caret_on = true;
    }

    fn ensure_selected_visible(&mut self) {
        let max_scroll = self.rows.len().saturating_sub(SPOTLIGHT_VISIBLE_ROWS);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + SPOTLIGHT_VISIBLE_ROWS {
            self.scroll = self.selected + 1 - SPOTLIGHT_VISIBLE_ROWS;
        }
        self.scroll = self.scroll.min(max_scroll);
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let n = self.rows.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(n)) as usize;
        self.ensure_selected_visible();
    }

    pub fn on_wheel(&mut self, delta: i32) -> bool {
        if self.rows.len() <= SPOTLIGHT_VISIBLE_ROWS || delta == 0 {
            return false;
        }
        let max_scroll = self.rows.len() - SPOTLIGHT_VISIBLE_ROWS;
        let step = if delta > 0 { -1 } else { 1 };
        let next = (self.scroll as isize + step).clamp(0, max_scroll as isize) as usize;
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        if self.selected < self.scroll {
            self.selected = self.scroll;
        } else if self.selected >= self.scroll + SPOTLIGHT_VISIBLE_ROWS {
            self.selected = self.scroll + SPOTLIGHT_VISIBLE_ROWS - 1;
        }
        true
    }

    pub fn activate_selected(&self) -> Option<SpotlightAction> {
        self.rows.get(self.selected).map(|r| r.action.clone())
    }

    pub fn on_click(&self, x: f32, y: f32) -> Option<SpotlightAction> {
        let (x, y) = self.inverse_open_point(x, y);
        for (i, r) in self.row_rects.iter().enumerate() {
            if point_in_rect(x, y, *r) {
                return self
                    .rows
                    .get(self.scroll + i)
                    .map(|row| row.action.clone());
            }
        }
        None
    }

    pub fn app_entry_at(&self, x: f32, y: f32) -> Option<(String, String)> {
        let start = self.scroll.min(self.rows.len());
        spotlight_app_entry_at(
            &self.rows[start..],
            &self.row_rects,
            x,
            y,
            self.w,
            self.h,
            self.open_anim,
        )
    }

    fn rebuild_rows(&mut self, catalog: &AppCatalog) {
        let rows = build_spotlight_rows(&self.query, catalog, &self.running_apps, std::process::id());
        if self.selected >= rows.len() {
            self.selected = 0;
        }
        self.rows = rows;
        self.scroll = 0;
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

        // Spotlight input row (visually focused field + blinking caret)
        let field_rect = rect_f(12.0, 8.0, self.w - 24.0, 42.0);
        self.surface.fill_rounded_rect(
            field_rect,
            12.0,
            if tokens.is_liquid {
                (1.0, 1.0, 1.0, 0.06)
            } else {
                (0.0, 0.0, 0.0, 0.16)
            },
        );
        self.surface.stroke_rounded_rect(
            field_rect,
            12.0,
            1.0,
            (1.0, 1.0, 1.0, if tokens.is_liquid { 0.14 } else { 0.10 }),
        );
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
            "Search apps, convert units, calculate, or commands..."
        } else {
            &self.query
        };
        let query_w = measure_spotlight_text_width(gfx, &self.query, &self.fmt_input);
        let caret_x = (52.0 + query_w + 1.0).clamp(52.0, self.w - 64.0);
        self.surface.draw_text_themed(
            cfg,
            display_q,
            &self.fmt_input,
            rect_f(
                if placeholder { 63.0 } else { 52.0 },
                10.0,
                self.w - if placeholder { 121.0 } else { 110.0 },
                42.0,
            ),
            if placeholder {
                tokens.text_muted
            } else {
                tokens.text_primary
            },
        );
        if self.caret_on {
            self.surface.fill_rounded_rect(
                rect_f(caret_x, 19.0, 2.0, 20.0),
                1.0,
                if placeholder {
                    (tokens.text_muted.0, tokens.text_muted.1, tokens.text_muted.2, 0.9)
                } else {
                    tokens.text_primary
                },
            );
        }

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

        // Results list (scrollable window of SPOTLIGHT_VISIBLE_ROWS rows)
        let mut y = 66.0;
        let row_h = 46.0;
        let visible_len = self
            .rows
            .len()
            .saturating_sub(self.scroll)
            .min(SPOTLIGHT_VISIBLE_ROWS);
        for offset in 0..visible_len {
            let i = self.scroll + offset;
            let row = &self.rows[i];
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
                let cx = icon_r.left + 14.0;
                let cy = icon_r.top + 14.0;
                match row.badge.as_str() {
                    "CONV" => {
                        // Monochrome opposing arrows for offline unit conversion
                        self.surface.draw_line(cx - 5.5, cy - 2.6, cx + 5.5, cy - 2.6, 1.35, tokens.text_primary);
                        self.surface.draw_line(cx + 2.8, cy - 5.0, cx + 5.5, cy - 2.6, 1.35, tokens.text_primary);
                        self.surface.draw_line(cx + 5.5, cy + 2.6, cx - 5.5, cy + 2.6, 1.35, tokens.text_primary);
                        self.surface.draw_line(cx - 2.8, cy + 5.0, cx - 5.5, cy + 2.6, 1.35, tokens.text_primary);
                    }
                    "CMD" => {
                        // Monochrome terminal prompt `>_`
                        self.surface.draw_line(cx - 5.2, cy - 3.6, cx - 1.2, cy, 1.45, tokens.text_primary);
                        self.surface.draw_line(cx - 5.2, cy + 3.6, cx - 1.2, cy, 1.45, tokens.text_primary);
                        self.surface.draw_line(cx + 0.5, cy + 3.6, cx + 5.2, cy + 3.6, 1.45, tokens.text_primary);
                    }
                    "KILL" => {
                        // Monochrome terminate cross inside ring
                        self.surface.stroke_ellipse(cx, cy, 6.2, 6.2, 1.3, tokens.text_primary);
                        self.surface.draw_line(cx - 2.8, cy - 2.8, cx + 2.8, cy + 2.8, 1.35, tokens.text_primary);
                        self.surface.draw_line(cx + 2.8, cy - 2.8, cx - 2.8, cy + 2.8, 1.35, tokens.text_primary);
                    }
                    _ => {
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
                }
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

        // Thin scroll indicator when there are more matches below the fold
        if self.rows.len() > SPOTLIGHT_VISIBLE_ROWS {
            let track = rect_f(
                self.w - 8.0,
                68.0,
                3.0,
                SPOTLIGHT_VISIBLE_ROWS as f32 * row_h - 8.0,
            );
            self.surface
                .fill_rounded_rect(track, 1.5, (1.0, 1.0, 1.0, 0.08));
            let max_scroll = (self.rows.len() - SPOTLIGHT_VISIBLE_ROWS) as f32;
            let thumb_h = (track.bottom - track.top)
                * SPOTLIGHT_VISIBLE_ROWS as f32
                / self.rows.len() as f32;
            let thumb_top = track.top
                + ((track.bottom - track.top) - thumb_h)
                    * (self.scroll as f32 / max_scroll.max(1.0));
            self.surface.fill_rounded_rect(
                rect_f(track.left, thumb_top, track.right - track.left, thumb_h.max(16.0)),
                1.5,
                (1.0, 1.0, 1.0, 0.38),
            );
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

fn build_spotlight_rows(
    raw_query: &str,
    catalog: &AppCatalog,
    running_apps: &[(u32, u64, String, String)],
    self_pid: u32,
) -> Vec<SpotRow> {
    const MAX_VISIBLE_ROWS: usize = SPOTLIGHT_VISIBLE_ROWS;
    const MAX_RESULTS: usize = 48;
    const FILE_FIRST_PAGE: usize = 3;
    const MAX_FILE_ROWS: usize = 12;
    const MAX_APP_ROWS: usize = 36;
    let mut rows = Vec::new();
    let q = raw_query.trim();
    let has_query = !q.is_empty();

    // Empty query: recent launches first, then the rest of the catalog so the
    // popup opens as a full scrollable launcher instead of stopping at a few
    // recent entries.
    if !has_query {
        for m in catalog.recent_then_all(MAX_RESULTS) {
            let badge = if m.is_pinned {
                "PINNED"
            } else if m.is_system {
                "SYSTEM"
            } else {
                "APP"
            };
            rows.push(SpotRow {
                title: m.name.clone(),
                subtitle: m.subtitle.clone(),
                badge: badge.to_string(),
                icon_target: Some(m.target.clone()),
                action: SpotlightAction::Launch(m.target, m.name),
            });
            if rows.len() >= MAX_RESULTS {
                break;
            }
        }
        return rows;
    }

    if let Some(conv) = evaluate_unit_conversion(q) {
        rows.push(SpotRow {
            title: conv.display,
            subtitle: conv.subtitle,
            badge: "CONV".to_string(),
            icon_target: None,
            action: SpotlightAction::CopyConversion(conv.copy_value),
        });
    }

    if let Some(ans) = evaluate_math(q) {
        rows.push(SpotRow {
            title: format!("= {}", ans),
            subtitle: format!("{}  •  Press Enter to copy result", q),
            badge: "CALC".to_string(),
            icon_target: None,
            action: SpotlightAction::CopyMath(ans),
        });
    }

    let q_lower = q.to_ascii_lowercase();
    if let Some(filter_raw) = q_lower.strip_prefix("kill ") {
        let filter = filter_raw.trim();
        if !filter.is_empty() {
            let mut seen_pids = HashSet::new();
            for (pid, creation_time, name, exe_stem) in running_apps {
                if *pid == 0
                    || *pid == self_pid
                    || *creation_time == 0
                    || !seen_pids.insert(*pid)
                {
                    continue;
                }
                if name.to_ascii_lowercase().contains(filter)
                    || exe_stem.to_ascii_lowercase().contains(filter)
                {
                    rows.push(SpotRow {
                        title: format!("Quit {}", name),
                        subtitle: format!("End process · PID {}", pid),
                        badge: "KILL".to_string(),
                        icon_target: None,
                        action: SpotlightAction::KillApp {
                            pid: *pid,
                            creation_time: *creation_time,
                            name: name.clone(),
                            exe_stem: exe_stem.clone(),
                        },
                    });
                    if seen_pids.len() >= 8 || rows.len() >= MAX_RESULTS {
                        break;
                    }
                }
            }
        }
    }

    if rows.len() < MAX_RESULTS {
        let cmd_cap = MAX_RESULTS.saturating_sub(rows.len()).min(6);
        for cmd in match_spotlight_commands(q).into_iter().take(cmd_cap) {
            rows.push(SpotRow {
                title: cmd.title,
                subtitle: cmd.subtitle,
                badge: "CMD".to_string(),
                icon_target: None,
                action: SpotlightAction::RunCommand(cmd.kind),
            });
        }
    }

    // Gather every matching app (scrollable), not just one page.
    let mut app_rows = Vec::new();
    for m in catalog.search(q, MAX_APP_ROWS + 6) {
        // Destructive power commands must only match via exact aliases in match_spotlight_commands.
        if matches!(
            m.target.as_str(),
            "action:lock" | "action:restart" | "action:shutdown"
        ) {
            continue;
        }
        let badge = if m.is_pinned {
            "PINNED"
        } else if m.is_system {
            "SYSTEM"
        } else {
            "APP"
        };
        app_rows.push(SpotRow {
            title: m.name.clone(),
            subtitle: m.subtitle.clone(),
            badge: badge.to_string(),
            icon_target: Some(m.target.clone()),
            action: SpotlightAction::Launch(m.target, m.name),
        });
        if app_rows.len() >= MAX_APP_ROWS {
            break;
        }
    }

    // Everything SDK full-disk file hits (degrades silently when unavailable).
    let mut file_rows = Vec::new();
    if crate::sys::everything::available() {
        for hit in crate::sys::everything::search(q, MAX_FILE_ROWS as u32) {
            file_rows.push(SpotRow {
                title: hit.name,
                subtitle: hit.full_path.clone(),
                badge: "FILE".to_string(),
                icon_target: None,
                action: SpotlightAction::OpenFile(hit.full_path),
            });
        }
    }

    // Keep the first page useful: apps first, but reserve space so local file
    // hits and web search are visible without scrolling. Everything else
    // (remaining apps, remaining files) follows and is reachable via wheel.
    let mut app_iter = app_rows.into_iter();
    let mut file_iter = file_rows.into_iter().peekable();
    let remaining_on_first = MAX_VISIBLE_ROWS.saturating_sub(rows.len());
    let reserve_files = if file_iter.peek().is_some() {
        FILE_FIRST_PAGE.min(remaining_on_first)
    } else {
        0
    };
    let first_app_cap = remaining_on_first.saturating_sub(reserve_files);
    for _ in 0..first_app_cap {
        match app_iter.next() {
            Some(r) => rows.push(r),
            None => break,
        }
    }
    for _ in 0..reserve_files {
        if let Some(f) = file_iter.next() {
            rows.push(f);
        }
    }
    for r in app_iter {
        if rows.len() >= MAX_RESULTS {
            break;
        }
        rows.push(r);
    }
    for f in file_iter {
        if rows.len() >= MAX_RESULTS {
            break;
        }
        rows.push(f);
    }

    // Web fallback always last, after all local app and file matches.
    if rows.len() < MAX_RESULTS {
        rows.push(SpotRow {
            title: format!("Search Baidu for \"{}\"", q),
            subtitle: "Open web search in default browser".to_string(),
            badge: "WEB".to_string(),
            icon_target: None,
            action: SpotlightAction::WebSearch(q.to_string()),
        });
    }

    rows.truncate(MAX_RESULTS);
    rows
}

fn measure_spotlight_text_width(gfx: &GfxContext, text: &str, fmt: &IDWriteTextFormat) -> f32 {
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

fn inverse_spotlight_open_point(x: f32, y: f32, w: f32, h: f32, open_anim: f32) -> (f32, f32) {
    if open_anim >= 0.999 {
        return (x, y);
    }
    let t = open_anim.clamp(0.0, 1.0);
    let scale = 0.96 + 0.04 * t;
    let slide_y = (1.0 - t) * -10.0;
    let cx = w * 0.5;
    let cy = h * 0.35;
    (cx + (x - cx) / scale, cy + (y - slide_y - cy) / scale)
}

#[cfg(test)]
fn compute_spotlight_row_rects(row_count: usize, w: f32) -> Vec<D2D_RECT_F> {
    let mut rects = Vec::with_capacity(row_count);
    let mut y = 66.0;
    let row_h = 46.0;
    for _ in 0..row_count {
        rects.push(rect_f(12.0, y, w - 24.0, row_h - 4.0));
        y += row_h;
    }
    rects
}

fn spotlight_app_entry_at(
    rows: &[SpotRow],
    row_rects: &[D2D_RECT_F],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    open_anim: f32,
) -> Option<(String, String)> {
    let (x, y) = inverse_spotlight_open_point(x, y, w, h, open_anim);
    for (i, r) in row_rects.iter().enumerate() {
        if point_in_rect(x, y, *r) {
            if let Some(SpotRow {
                action: SpotlightAction::Launch(target, name),
                ..
            }) = rows.get(i)
            {
                let trimmed = target.trim();
                if !trimmed.is_empty() && !trimmed.to_ascii_lowercase().starts_with("action:") {
                    return Some((target.clone(), name.clone()));
                }
            }
            return None;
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
        build_spotlight_rows, compute_spotlight_row_rects, spotlight_app_entry_at, step_open_anim,
        SpotRow, SpotlightAction, SPOTLIGHT_H, SPOTLIGHT_W,
    };
    use crate::overlays::catalog::{AppCatalog, SpotlightCommandKind};

    #[test]
    fn spotlight_open_anim_settles_to_idle() {
        let mut anim = 0.0f32;
        let mut frames = 0;
        while step_open_anim(&mut anim, 1.0 / 60.0, 26.0) {
            frames += 1;
            assert!(frames < 60, "open_anim should settle well under 1s");
        }
        assert_eq!(anim, 1.0);
        assert!(
            (9..=18).contains(&frames),
            "expected ~170ms (9-18 frames at 60fps), got {frames}"
        );
        assert!(!step_open_anim(&mut anim, 1.0 / 60.0, 26.0));
    }

    #[test]
    fn spotlight_rows_include_conv_cmd_and_safe_kill() {
        let catalog = AppCatalog::start(&[]);
        let running = vec![
            (0, 100, "System Idle".to_string(), "idle".to_string()),
            (4242, 200, "ChalzDock".to_string(), "chalzdock".to_string()),
            (1001, 300, "Notepad".to_string(), "notepad".to_string()),
            (1001, 300, "Notepad Duplicate".to_string(), "notepad".to_string()),
            (1002, 400, "Notepad++".to_string(), "notepad++".to_string()),
            (1003, 0, "Unknown Time App".to_string(), "notepad".to_string()),
        ];

        // CONV row appears at top
        let conv_rows = build_spotlight_rows("10 km to mi", &catalog, &running, 4242);
        assert_eq!(conv_rows[0].badge, "CONV");
        assert!(matches!(conv_rows[0].action, SpotlightAction::CopyConversion(ref v) if v == "6.2137"));

        // Destructive power commands MUST NOT leak from fuzzy catalog matches (e.g. "resta" / "shut")
        let partial_restart = build_spotlight_rows("resta", &catalog, &running, 4242);
        assert!(
            !partial_restart
                .iter()
                .any(|r| matches!(r.action, SpotlightAction::RunCommand(SpotlightCommandKind::Restart))
                    || matches!(&r.action, SpotlightAction::Launch(t, _) if t == "action:restart")),
            "partial query 'resta' must never surface Restart"
        );
        let partial_shutdown = build_spotlight_rows("shut", &catalog, &running, 4242);
        assert!(
            !partial_shutdown
                .iter()
                .any(|r| matches!(r.action, SpotlightAction::RunCommand(SpotlightCommandKind::Shutdown))
                    || matches!(&r.action, SpotlightAction::Launch(t, _) if t == "action:shutdown")),
            "partial query 'shut' must never surface Shutdown"
        );

        // CMD row appears for exact system commands
        let cmd_rows = build_spotlight_rows("empty bin", &catalog, &running, 4242);
        assert_eq!(cmd_rows[0].badge, "CMD");
        assert_eq!(
            cmd_rows[0].action,
            SpotlightAction::RunCommand(SpotlightCommandKind::EmptyRecycleBin)
        );

        // KILL row requires explicit "kill " prefix
        let no_kill = build_spotlight_rows("notepad", &catalog, &running, 4242);
        assert!(!no_kill.iter().any(|r| r.badge == "KILL"));

        // KILL row skips pid 0, self_pid, and zero creation_time; deduplicates by pid
        let kill_self = build_spotlight_rows("kill chalz", &catalog, &running, 4242);
        assert!(!kill_self.iter().any(|r| r.badge == "KILL"));

        let kill_notes = build_spotlight_rows("kill note", &catalog, &running, 4242);
        let kills: Vec<_> = kill_notes.iter().filter(|r| r.badge == "KILL").collect();
        assert_eq!(kills.len(), 2);
        assert_eq!(kills[0].title, "Quit Notepad");
        assert_eq!(
            kills[0].action,
            SpotlightAction::KillApp {
                pid: 1001,
                creation_time: 300,
                name: "Notepad".to_string(),
                exe_stem: "notepad".to_string(),
            }
        );
        assert_eq!(kills[1].title, "Quit Notepad++");
    }

    #[test]
    fn spotlight_rows_offer_scrollable_results_beyond_first_page() {
        let catalog = AppCatalog::start(&[]);
        let running = vec![
            (101, 500, "Settings Helper".to_string(), "settings".to_string()),
            (102, 600, "Settings Sync".to_string(), "sync".to_string()),
        ];
        let rows = build_spotlight_rows("se", &catalog, &running, 4242);
        assert!(
            rows.len() > 6,
            "expected more than one page of matches, got {}",
            rows.len()
        );
        assert!(rows.len() <= 48, "expected at most 48 rows, got {}", rows.len());
        let empty_rows = build_spotlight_rows("", &catalog, &running, 4242);
        assert!(
            !empty_rows.is_empty(),
            "empty query should still list recent and catalog apps"
        );
        assert!(
            empty_rows.len() <= 48,
            "expected at most 48 rows on empty query, got {}",
            empty_rows.len()
        );
    }

    #[test]
    fn spotlight_right_click_hits_only_real_launch_app_rows() {
        let rows = vec![
            SpotRow {
                title: "= 4".into(),
                subtitle: "2+2".into(),
                badge: "CALC".into(),
                icon_target: None,
                action: SpotlightAction::CopyMath("4".into()),
            },
            SpotRow {
                title: "Empty Recycle Bin".into(),
                subtitle: "Command".into(),
                badge: "CMD".into(),
                icon_target: None,
                action: SpotlightAction::RunCommand(SpotlightCommandKind::EmptyRecycleBin),
            },
            SpotRow {
                title: "Notepad".into(),
                subtitle: "App".into(),
                badge: "APP".into(),
                icon_target: Some(r"C:\Windows\notepad.exe".into()),
                action: SpotlightAction::Launch(r"C:\Windows\notepad.exe".into(), "Notepad".into()),
            },
            SpotRow {
                title: "Color Picker".into(),
                subtitle: "Quick Tool".into(),
                badge: "SYSTEM".into(),
                icon_target: Some("action:color_picker".into()),
                action: SpotlightAction::Launch("action:color_picker".into(), "Color Picker".into()),
            },
            SpotRow {
                title: "Search Baidu".into(),
                subtitle: "Web".into(),
                badge: "WEB".into(),
                icon_target: None,
                action: SpotlightAction::WebSearch("notepad".into()),
            },
        ];
        let w = SPOTLIGHT_W as f32;
        let h = SPOTLIGHT_H as f32;
        let rects = compute_spotlight_row_rects(rows.len(), w);

        let center_of = |i: usize| {
            (
                (rects[i].left + rects[i].right) * 0.5,
                (rects[i].top + rects[i].bottom) * 0.5,
            )
        };

        // Math, Command, internal action:*, and Web rows return None
        let (mx, my) = center_of(0);
        assert_eq!(spotlight_app_entry_at(&rows, &rects, mx, my, w, h, 1.0), None);
        let (cx, cy) = center_of(1);
        assert_eq!(spotlight_app_entry_at(&rows, &rects, cx, cy, w, h, 1.0), None);
        let (tx, ty) = center_of(3);
        assert_eq!(spotlight_app_entry_at(&rows, &rects, tx, ty, w, h, 1.0), None);
        let (wx, wy) = center_of(4);
        assert_eq!(spotlight_app_entry_at(&rows, &rects, wx, wy, w, h, 1.0), None);

        // Real Launch app row returns Some((target, name))
        let (ax, ay) = center_of(2);
        assert_eq!(
            spotlight_app_entry_at(&rows, &rects, ax, ay, w, h, 1.0),
            Some((r"C:\Windows\notepad.exe".into(), "Notepad".into()))
        );

        // Respects inverse_open_point mid-animation
        let t = 0.5f32;
        let scale = 0.96 + 0.04 * t;
        let slide_y = (1.0 - t) * -10.0;
        let screen_x = w * 0.5 + (ax - w * 0.5) * scale;
        let screen_y = h * 0.35 + (ay - h * 0.35) * scale + slide_y;
        assert_eq!(
            spotlight_app_entry_at(&rows, &rects, screen_x, screen_y, w, h, t),
            Some((r"C:\Windows\notepad.exe".into(), "Notepad".into()))
        );
    }
}
