use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::shell::windows::{
    resolve_elevation_target, resolve_reveal_file_path, DockAppItem, ElevationTarget,
};
use std::path::PathBuf;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

pub const APP_MENU_W: u32 = 268;
pub const APP_MENU_H: u32 = 468;

pub const START_PIN_LABEL: &str = "Pin to ChalzDock Start";
pub const START_UNPIN_LABEL: &str = "Unpin from ChalzDock Start";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppMenuAction {
    FocusWindow(isize),
    LaunchNew(String),
    RunAsAdmin(ElevationTarget),
    OpenFileLocation(PathBuf),
    ToggleStartPin(String),
    TogglePin(String),
    QuitApp(String),
    Dismiss,
}

#[derive(Clone, Copy)]
enum RowIcon {
    Launch,
    AdminShield,
    FolderLocation,
    StartPin,
    StartUnpin,
    Pin,
    Unpin,
    Quit,
}

pub struct AppMenuPopupView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    item: Option<DockAppItem>,
    is_start_pinned: bool,
    file_location: Option<PathBuf>,
    elevation_target: Option<ElevationTarget>,
    icon_bmp: Option<ID2D1Bitmap1>,
    card_rect: D2D_RECT_F,
    mouse_pos: Option<(f32, f32)>,
    hits: Vec<(D2D_RECT_F, AppMenuAction)>,
    fmt_hdr: IDWriteTextFormat,
    fmt_row: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_center: IDWriteTextFormat,
}

impl AppMenuPopupView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
        acrylic: bool,
    ) -> windows::core::Result<Self> {
        let pw = (APP_MENU_W as f32 * dpi_scale).round() as u32;
        let ph = (APP_MENU_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }

        Ok(Self {
            visible: false,
            surface,
            w: APP_MENU_W as f32,
            h: APP_MENU_H as f32,
            item: None,
            is_start_pinned: false,
            file_location: None,
            elevation_target: None,
            icon_bmp: None,
            card_rect: rect_f(0.0, 0.0, APP_MENU_W as f32, APP_MENU_H as f32),
            mouse_pos: None,
            hits: Vec::new(),
            fmt_hdr: gfx.create_text_format(12.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_row: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_sub: gfx.create_text_format(10.5, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_center: gfx.create_text_format(11.0, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }

    pub fn open_for(&mut self, gfx: &GfxContext, item: DockAppItem, is_start_pinned: bool) {
        self.icon_bmp = item.icon.as_ref().and_then(|raw| {
            gfx.load_bitmap_from_bgra(&self.surface.dc, raw.width, raw.height, &raw.bgra)
                .ok()
        });
        let file_location = resolve_reveal_file_path(&item);
        let elevation_target = resolve_elevation_target(&item);
        self.is_start_pinned = is_start_pinned;
        self.file_location = file_location;
        self.elevation_target = elevation_target;
        self.item = Some(item);
        self.mouse_pos = None;
        self.visible = true;
    }

    pub fn current_item(&self) -> Option<&DockAppItem> {
        self.item.as_ref()
    }

    pub fn card_height(&self) -> f32 {
        let Some(item) = self.item.as_ref() else {
            return APP_MENU_H as f32;
        };
        compute_app_menu_card_height(
            item.window_titles.len(),
            self.elevation_target.is_some(),
            self.file_location.is_some(),
            item.is_running,
        )
    }

    pub fn sync_surface_size(&mut self, scale: f32) -> (i32, i32) {
        let target_h = self.card_height();
        self.h = target_h;
        let s = scale.max(0.5);
        let pw = (self.w * s).floor().max(2.0) as u32;
        let ph = (target_h * s).floor().max(2.0) as u32;
        let _ = self.surface.resize(pw, ph, s);
        (pw as i32, ph as i32)
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        self.mouse_pos = pos;
    }

    pub fn on_click(&mut self, x: f32, y: f32) -> Option<AppMenuAction> {
        if !point_in_rect(x, y, self.card_rect) {
            return Some(AppMenuAction::Dismiss);
        }
        for (r, act) in self.hits.iter().rev() {
            if point_in_rect(x, y, *r) {
                return Some(act.clone());
            }
        }
        None
    }

    pub fn render(&mut self, cfg: &AppConfig) {
        self.hits.clear();
        self.surface.begin_draw();

        let Some(item) = self.item.clone() else {
            self.surface.end_draw();
            return;
        };

        let tokens = ThemeTokens::from_config(cfg);
        let win_count = item.window_titles.len().min(4);
        let has_windows = win_count > 0;

        let card_h = self.card_height().min(self.h);
        let y0 = 0.0;
        self.card_rect = rect_f(0.0, y0, self.w, card_h);

        let alpha = if cfg.acrylic_backdrop {
            0.22
        } else {
            cfg.dock_opacity.clamp(0.46, 0.90)
        };
        let radius = if cfg.acrylic_backdrop { 10.0 } else { 14.0 };
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::DenseOverlay,
            self.card_rect,
            radius,
            alpha,
            false,
        );

        // Header: crisp icon + app name + subtle window count
        let mut hx = 13.0;
        if let Some(ref bmp) = self.icon_bmp {
            self.surface
                .draw_bitmap(bmp, rect_f(hx, y0 + 10.0, 18.0, 18.0), 1.0);
            hx += 26.0;
        }
        self.surface.draw_text_themed(
            cfg,
            &item.name,
            &self.fmt_hdr,
            rect_f(hx, y0 + 9.0, self.w - hx - 36.0, 20.0),
            tokens.text_primary,
        );
        if item.window_titles.len() > 1 {
            let badge = rect_f(self.w - 32.0, y0 + 10.0, 20.0, 18.0);
            self.surface
                .fill_rounded_rect(badge, 6.0, (1.0, 1.0, 1.0, if tokens.is_liquid { 0.18 } else { 0.12 }));
            self.surface.draw_text_themed(
                cfg,
                &format!("{}", item.window_titles.len()),
                &self.fmt_center,
                badge,
                tokens.text_secondary,
            );
        }
        self.surface.draw_line(
            12.0,
            y0 + 37.0,
            self.w - 12.0,
            y0 + 37.0,
            1.0,
            tokens.divider,
        );

        let mut y = y0 + 42.0;

        // Open windows switcher list
        if has_windows {
            for (hwnd, title) in item.window_titles.iter().take(4) {
                let r = rect_f(8.0, y, self.w - 16.0, 28.0);
                let hov = self
                    .mouse_pos
                    .map(|(mx, my)| point_in_rect(mx, my, r))
                    .unwrap_or(false);
                if hov {
                    self.surface
                        .fill_rounded_rect(r, 8.0, tokens.hover_fill);
                    if tokens.is_liquid {
                        self.surface.stroke_rounded_rect(r, 8.0, 0.85, tokens.hover_rim);
                    }
                }
                // Subtle live window dot
                self.surface.fill_ellipse(
                    r.left + 11.0,
                    r.top + 14.0,
                    2.6,
                    2.6,
                    if hov {
                        (0.42, 0.88, 0.62, 0.95)
                    } else if tokens.is_liquid {
                        (0.84, 0.90, 0.98, 0.72)
                    } else {
                        (0.70, 0.75, 0.84, 0.55)
                    },
                );
                self.surface.draw_text_themed(
                    cfg,
                    title,
                    &self.fmt_sub,
                    rect_f(r.left + 21.0, r.top + 4.0, r.right - r.left - 28.0, 20.0),
                    tokens.text_secondary,
                );
                self.hits
                    .push((r, AppMenuAction::FocusWindow(hwnd.0 as isize)));
                y += 30.0;
            }
            self.surface.draw_line(
                12.0,
                y + 3.0,
                self.w - 12.0,
                y + 3.0,
                1.0,
                tokens.divider,
            );
            y += 9.0;
        }

        // Open / New Window
        let launch_lbl = if item.is_running { "New Window" } else { "Open" };
        self.draw_action_row(
            cfg,
            y,
            launch_lbl,
            RowIcon::Launch,
            false,
            AppMenuAction::LaunchNew(item.launch_target.clone()),
        );
        y += 34.0;

        // Run as Administrator (verified desktop executables & resolved shortcuts only)
        if let Some(target) = self.elevation_target.clone() {
            self.draw_action_row(
                cfg,
                y,
                "Run as Administrator",
                RowIcon::AdminShield,
                false,
                AppMenuAction::RunAsAdmin(target),
            );
            y += 34.0;
        }

        // Open File Location (non-UWP desktop apps with an on-disk path)
        if let Some(path) = self.file_location.clone() {
            self.draw_action_row(
                cfg,
                y,
                "Open File Location",
                RowIcon::FolderLocation,
                false,
                AppMenuAction::OpenFileLocation(path),
            );
            y += 34.0;
        }

        // Pin / Unpin from ChalzDock Start
        let (start_lbl, start_icon) = if self.is_start_pinned {
            (START_UNPIN_LABEL, RowIcon::StartUnpin)
        } else {
            (START_PIN_LABEL, RowIcon::StartPin)
        };
        self.draw_action_row(
            cfg,
            y,
            start_lbl,
            start_icon,
            false,
            AppMenuAction::ToggleStartPin(item.id.clone()),
        );
        y += 34.0;

        // Pin / Unpin from Dock
        let (pin_lbl, pin_icon) = if item.is_pinned {
            ("Unpin from Dock", RowIcon::Unpin)
        } else {
            ("Pin to Dock", RowIcon::Pin)
        };
        self.draw_action_row(
            cfg,
            y,
            pin_lbl,
            pin_icon,
            false,
            AppMenuAction::TogglePin(item.id.clone()),
        );
        y += 34.0;

        // Quit App (calm at rest, crimson wash on hover)
        if item.is_running {
            self.surface.draw_line(
                12.0,
                y + 1.0,
                self.w - 12.0,
                y + 1.0,
                1.0,
                tokens.divider,
            );
            self.draw_action_row(
                cfg,
                y + 5.0,
                "Quit",
                RowIcon::Quit,
                true,
                AppMenuAction::QuitApp(item.id),
            );
        }

        self.surface.end_draw();
    }

    fn draw_action_row(
        &mut self,
        cfg: &AppConfig,
        y: f32,
        label: &str,
        icon: RowIcon,
        danger: bool,
        action: AppMenuAction,
    ) {
        let tokens = ThemeTokens::from_config(cfg);
        let r = rect_f(8.0, y, self.w - 16.0, 30.0);
        let hov = self
            .mouse_pos
            .map(|(mx, my)| point_in_rect(mx, my, r))
            .unwrap_or(false);
        if hov {
            self.surface.fill_rounded_rect(
                r,
                8.0,
                if danger {
                    (0.90, 0.24, 0.26, 0.24)
                } else {
                    tokens.hover_fill
                },
            );
            if tokens.is_liquid && !danger {
                self.surface.stroke_rounded_rect(r, 8.0, 0.85, tokens.hover_rim);
            }
        }
        let col = if danger {
            if hov {
                (1.0, 0.72, 0.74, 0.98)
            } else {
                (0.96, 0.60, 0.62, 0.94)
            }
        } else {
            tokens.text_primary
        };
        let icon_col = if danger {
            col
        } else if hov {
            (0.98, 0.99, 1.0, 0.98)
        } else {
            tokens.text_secondary
        };
        let ix = r.left + 10.0;
        let iy = r.top + 8.0; // 14x14 optical box vertically centered in 30px row
        self.draw_row_icon(icon, ix, iy, icon_col);
        self.surface.draw_text_themed(
            cfg,
            label,
            &self.fmt_row,
            rect_f(r.left + 32.0, r.top, r.right - r.left - 40.0, 30.0),
            col,
        );
        self.hits.push((r, action));
    }

    fn draw_row_icon(&self, icon: RowIcon, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        let s = 1.35;
        match icon {
            RowIcon::Launch => {
                // Open square (left, bottom, partial top & right)
                self.surface.draw_line(x + 2.0, y + 3.5, x + 2.0, y + 12.0, s, col);
                self.surface.draw_line(x + 2.0, y + 12.0, x + 10.5, y + 12.0, s, col);
                self.surface.draw_line(x + 2.0, y + 3.5, x + 6.5, y + 3.5, s, col);
                self.surface.draw_line(x + 10.5, y + 12.0, x + 10.5, y + 7.5, s, col);
                // Diagonal arrow up-right
                self.surface.draw_line(x + 6.2, y + 7.8, x + 12.2, y + 1.8, s, col);
                self.surface.draw_line(x + 8.4, y + 1.8, x + 12.2, y + 1.8, s, col);
                self.surface.draw_line(x + 12.2, y + 1.8, x + 12.2, y + 5.6, s, col);
            }
            RowIcon::AdminShield => {
                // Crisp monochrome shield outline
                let cx = x + 7.0;
                self.surface.draw_line(cx, y + 1.5, x + 12.0, y + 3.4, s, col);
                self.surface.draw_line(cx, y + 1.5, x + 2.0, y + 3.4, s, col);
                self.surface.draw_line(x + 2.0, y + 3.4, x + 2.3, y + 8.0, s, col);
                self.surface.draw_line(x + 12.0, y + 3.4, x + 11.7, y + 8.0, s, col);
                self.surface.draw_line(x + 2.3, y + 8.0, cx, y + 12.6, s, col);
                self.surface.draw_line(x + 11.7, y + 8.0, cx, y + 12.6, s, col);
                self.surface.draw_line(cx, y + 4.4, cx, y + 9.4, s, col);
                self.surface.draw_line(cx - 2.3, y + 6.9, cx + 2.3, y + 6.9, s, col);
            }
            RowIcon::FolderLocation => {
                // Crisp minimal folder silhouette
                self.surface.draw_line(x + 1.5, y + 3.0, x + 5.6, y + 3.0, s, col);
                self.surface.draw_line(x + 5.6, y + 3.0, x + 7.0, y + 4.6, s, col);
                self.surface.draw_line(x + 7.0, y + 4.6, x + 12.5, y + 4.6, s, col);
                self.surface.draw_line(x + 12.5, y + 4.6, x + 12.5, y + 11.6, s, col);
                self.surface.draw_line(x + 12.5, y + 11.6, x + 1.5, y + 11.6, s, col);
                self.surface.draw_line(x + 1.5, y + 11.6, x + 1.5, y + 3.0, s, col);
            }
            RowIcon::StartPin => {
                self.draw_start_grid_glyph(x, y, col);
            }
            RowIcon::StartUnpin => {
                let soft = (col.0, col.1, col.2, col.3 * 0.65);
                self.draw_start_grid_glyph(x, y, soft);
                self.surface.draw_line(x + 1.6, y + 1.6, x + 12.4, y + 12.4, s + 0.1, col);
            }
            RowIcon::Pin => {
                self.draw_pin_glyph(x, y, s, col);
            }
            RowIcon::Unpin => {
                let soft = (col.0, col.1, col.2, col.3 * 0.68);
                self.draw_pin_glyph(x, y, s, soft);
                // Crisp diagonal slash
                self.surface.draw_line(x + 1.8, y + 1.8, x + 12.2, y + 12.2, s + 0.1, col);
            }
            RowIcon::Quit => {
                // Clean power glyph: open-top arc + vertical top stem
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
    }

    fn draw_start_grid_glyph(&self, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        // Minimal 2x2 Start grid inside 14x14 optical box
        let cell = 4.4;
        let gap = 1.6;
        let ox = x + 1.8;
        let oy = y + 1.8;
        self.surface.fill_rounded_rect(rect_f(ox, oy, cell, cell), 1.0, col);
        self.surface
            .fill_rounded_rect(rect_f(ox + cell + gap, oy, cell, cell), 1.0, col);
        self.surface
            .fill_rounded_rect(rect_f(ox, oy + cell + gap, cell, cell), 1.0, col);
        self.surface.fill_rounded_rect(
            rect_f(ox + cell + gap, oy + cell + gap, cell, cell),
            1.0,
            col,
        );
    }

    fn draw_pin_glyph(&self, x: f32, y: f32, s: f32, col: (f32, f32, f32, f32)) {
        // Minimal upright thumbtack within 14x14 optical box
        self.surface.draw_line(x + 4.2, y + 2.0, x + 9.8, y + 2.0, s, col);
        self.surface.draw_line(x + 5.2, y + 2.0, x + 4.4, y + 7.5, s, col);
        self.surface.draw_line(x + 8.8, y + 2.0, x + 9.6, y + 7.5, s, col);
        self.surface.draw_line(x + 3.0, y + 7.5, x + 11.0, y + 7.5, s, col);
        self.surface.draw_line(x + 7.0, y + 7.5, x + 7.0, y + 12.8, s, col);
    }
}

pub(crate) fn compute_app_menu_card_height(
    window_count: usize,
    can_run_admin: bool,
    has_file_location: bool,
    is_running: bool,
) -> f32 {
    let win_count = window_count.min(4);
    let has_windows = win_count > 0;
    let mut card_h = 38.0 + 10.0; // header + bottom padding
    if has_windows {
        card_h += win_count as f32 * 30.0 + 10.0;
    }
    card_h += 34.0; // Open / New Window
    if can_run_admin {
        card_h += 34.0; // Run as Administrator
    }
    if has_file_location {
        card_h += 34.0; // Open File Location
    }
    card_h += 34.0; // Pin / Unpin from ChalzDock Start
    card_h += 34.0; // Pin / Unpin from Dock
    if is_running {
        card_h += 38.0; // hairline + Quit
    }
    card_h.min(APP_MENU_H as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_height_fits_max_windows_and_all_desktop_actions_without_clipping() {
        let full = compute_app_menu_card_height(4, true, true, true);
        // 48 + (4*30 + 10) + 5*34 + 38 = 48 + 130 + 170 + 38 = 386 <= 468
        assert_eq!(full, 386.0);
        assert!(full <= APP_MENU_H as f32);

        let uwp_idle = compute_app_menu_card_height(0, false, false, false);
        // 48 + 3*34 = 150
        assert_eq!(uwp_idle, 150.0);
    }

    #[test]
    fn start_pin_labels_name_chalzdock_start_and_fit_menu_width() {
        assert_eq!(START_PIN_LABEL, "Pin to ChalzDock Start");
        assert_eq!(START_UNPIN_LABEL, "Unpin from ChalzDock Start");
        // Row inner rect is w - 16, text rect starts at +32 with 8px right pad (w - 56)
        let text_w = APP_MENU_W as f32 - 56.0;
        let longest_chars = START_UNPIN_LABEL.chars().count() as f32;
        // 12pt SemiBold averages ~6.5-7.2 DIP/char -> 26 * 7.2 = 187.2 <= 212 DIP
        assert!(
            text_w >= longest_chars * 7.5,
            "AppMenu text width ({text_w}) must comfortably fit '{START_UNPIN_LABEL}'"
        );
    }
}
