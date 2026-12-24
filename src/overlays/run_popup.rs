use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, wide_null, CompositionSurface, FontWeight,
    GfxContext, SurfaceRole, TextAlign, ThemeTokens,
};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_TEXT_METRICS};

pub const RUN_W: u32 = 540;
pub const RUN_H: u32 = 344;

const MAX_INPUT_LEN: usize = 260;
const MAX_MRU_ROWS: usize = 5;

const HEADER_Y: f32 = 14.0;
const HEADER_H: f32 = 44.0;
const DIVIDER_1_Y: f32 = 60.0;
const SECTION_Y: f32 = 66.0;
const ROW_START_Y: f32 = 88.0;
const ROW_H: f32 = 38.0;
const DIVIDER_2_Y: f32 = 286.0;
#[cfg(test)]
const FOOTER_Y: f32 = 290.0;
const BTN_Y: f32 = 298.0;
const BTN_H: f32 = 30.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunPopupAction {
    Run { command: String, as_admin: bool },
    Browse,
    Dismiss,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RunHit {
    MruRow(String),
    AdminToggle,
    Browse,
    Run,
    Esc,
}

#[derive(Debug, Clone)]
struct RunState {
    w: f32,
    input: String,
    select_all: bool,
    mru: Vec<String>,
    filtered_indices: Vec<usize>,
    selected: Option<usize>,
    as_admin: bool,
    error_msg: Option<String>,
    open_anim: f32,
    mouse_pos: Option<(f32, f32)>,
    pressed_hit: Option<RunHit>,
}

impl RunState {
    fn new() -> Self {
        Self {
            w: RUN_W as f32,
            input: String::new(),
            select_all: false,
            mru: Vec::new(),
            filtered_indices: Vec::new(),
            selected: None,
            as_admin: false,
            error_msg: None,
            open_anim: 1.0,
            mouse_pos: None,
            pressed_hit: None,
        }
    }

    fn reset_open(&mut self, mru: Vec<String>) {
        self.open_anim = 0.0;
        self.error_msg = None;
        self.as_admin = false;
        self.selected = None;
        self.mouse_pos = None;
        self.pressed_hit = None;
        self.mru = mru;
        self.input = self.mru.first().cloned().unwrap_or_default();
        self.select_all = !self.input.is_empty();
        self.rebuild_filtered();
    }

    fn rebuild_filtered(&mut self) {
        let q = self.input.trim().to_ascii_lowercase();
        self.filtered_indices.clear();
        if q.is_empty() || self.select_all {
            for i in 0..self.mru.len().min(MAX_MRU_ROWS) {
                self.filtered_indices.push(i);
            }
        } else {
            for (i, entry) in self.mru.iter().enumerate() {
                if entry.to_ascii_lowercase().contains(&q) {
                    self.filtered_indices.push(i);
                    if self.filtered_indices.len() >= MAX_MRU_ROWS {
                        break;
                    }
                }
            }
        }
        if let Some(sel) = self.selected {
            if sel >= self.filtered_indices.len() {
                self.selected = None;
            }
        }
    }

    fn on_char(&mut self, ch: char) {
        if ch == '\x08' {
            if self.select_all {
                self.input.clear();
                self.select_all = false;
            } else {
                self.input.pop();
            }
        } else if !ch.is_control() {
            if self.select_all {
                self.input.clear();
                self.select_all = false;
            }
            if self.input.chars().count() < MAX_INPUT_LEN {
                self.input.push(ch);
            }
        } else {
            return;
        }
        self.error_msg = None;
        self.selected = None;
        self.rebuild_filtered();
    }

    fn on_paste(&mut self, text: &str) {
        let first_line = text
            .lines()
            .next()
            .unwrap_or("")
            .trim_matches(&['\r', '\n'][..]);
        if first_line.is_empty() {
            return;
        }
        if self.select_all {
            self.input.clear();
            self.select_all = false;
        }
        let remaining = MAX_INPUT_LEN.saturating_sub(self.input.chars().count());
        if remaining > 0 {
            for ch in first_line.chars().filter(|c| !c.is_control()).take(remaining) {
                self.input.push(ch);
            }
        }
        self.error_msg = None;
        self.selected = None;
        self.rebuild_filtered();
    }

    fn on_select_all(&mut self) {
        self.select_all = !self.input.is_empty();
    }

    fn autocomplete_match(&self) -> Option<&str> {
        if self.input.is_empty() || self.select_all {
            return None;
        }
        let needle = self.input.to_ascii_lowercase();
        let needle_chars = self.input.chars().count();
        self.mru
            .iter()
            .find(|entry| {
                entry.chars().count() > needle_chars
                    && entry.to_ascii_lowercase().starts_with(&needle)
            })
            .map(|s| s.as_str())
    }

    fn accept_autocomplete(&mut self) -> bool {
        if let Some(matched) = self.autocomplete_match().map(str::to_string) {
            self.input = matched;
            self.error_msg = None;
            self.selected = None;
            self.rebuild_filtered();
            true
        } else {
            false
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.filtered_indices.is_empty() {
            self.selected = None;
            return;
        }
        let n = self.filtered_indices.len() as isize;
        let next = match self.selected {
            Some(cur) => (cur as isize + delta).rem_euclid(n) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    (n - 1) as usize
                }
            }
        };
        self.selected = Some(next);
        if let Some(&mru_idx) = self.filtered_indices.get(next) {
            if let Some(cmd) = self.mru.get(mru_idx) {
                self.input = cmd.clone();
                self.select_all = false;
                self.error_msg = None;
            }
        }
    }

    fn set_browsed_path(&mut self, path: String) {
        self.input = path;
        self.select_all = false;
        self.error_msg = None;
        self.selected = None;
        self.rebuild_filtered();
    }

    fn set_error(&mut self, msg: String) {
        self.error_msg = Some(msg);
    }

    fn submit(&self, force_admin: bool) -> Option<RunPopupAction> {
        let trimmed = self.input.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(RunPopupAction::Run {
            command: trimmed.to_string(),
            as_admin: self.as_admin || force_admin,
        })
    }

    fn tick(&mut self, dt: f32) -> bool {
        step_open_anim(&mut self.open_anim, dt, 26.0)
    }

    fn inverse_open_point(&self, x: f32, y: f32) -> (f32, f32) {
        if self.open_anim >= 0.999 {
            return (x, y);
        }
        let t = self.open_anim.clamp(0.0, 1.0);
        let scale = 0.96 + 0.04 * t;
        let slide_y = (1.0 - t) * -10.0;
        let cx = self.w * 0.5;
        let cy = 0.0;
        (cx + (x - cx) / scale, cy + (y - slide_y - cy) / scale)
    }

    fn hover_point(&self) -> Option<(f32, f32)> {
        self.mouse_pos.map(|(x, y)| self.inverse_open_point(x, y))
    }

    fn hit_test(&self, raw_x: f32, raw_y: f32) -> Option<RunHit> {
        let (x, y) = self.inverse_open_point(raw_x, raw_y);
        if point_in_rect(x, y, esc_pill_rect()) {
            return Some(RunHit::Esc);
        }
        for (i, &mru_idx) in self.filtered_indices.iter().enumerate() {
            if point_in_rect(x, y, row_rect(i)) {
                if let Some(cmd) = self.mru.get(mru_idx) {
                    return Some(RunHit::MruRow(cmd.clone()));
                }
            }
        }
        if point_in_rect(x, y, admin_btn_rect()) {
            return Some(RunHit::AdminToggle);
        }
        if point_in_rect(x, y, browse_btn_rect()) {
            return Some(RunHit::Browse);
        }
        if point_in_rect(x, y, run_btn_rect()) {
            return Some(RunHit::Run);
        }
        None
    }

    fn set_mouse(&mut self, pos: Option<(f32, f32)>) -> bool {
        let old_hit = self.mouse_pos.and_then(|(x, y)| self.hit_test(x, y));
        self.mouse_pos = pos;
        let new_hit = self.mouse_pos.and_then(|(x, y)| self.hit_test(x, y));
        old_hit != new_hit
    }

    fn on_mouse_down(&mut self, x: f32, y: f32) -> bool {
        let hit = self.hit_test(x, y);
        let changed = self.pressed_hit != hit;
        self.pressed_hit = hit;
        changed
    }

    fn on_mouse_up(&mut self, x: f32, y: f32) -> (Option<RunPopupAction>, bool) {
        let released = self.hit_test(x, y);
        let pressed = self.pressed_hit.take();
        if pressed.is_none() || pressed != released {
            return (None, pressed.is_some());
        }
        match released {
            Some(RunHit::Esc) => (Some(RunPopupAction::Dismiss), true),
            Some(RunHit::AdminToggle) => {
                self.as_admin = !self.as_admin;
                (None, true)
            }
            Some(RunHit::Browse) => (Some(RunPopupAction::Browse), true),
            Some(RunHit::Run) => (self.submit(false), true),
            Some(RunHit::MruRow(cmd)) => (
                Some(RunPopupAction::Run {
                    command: cmd,
                    as_admin: self.as_admin,
                }),
                true,
            ),
            None => (None, false),
        }
    }
}

pub struct RunPopupView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    state: RunState,
    fmt_input: IDWriteTextFormat,
    fmt_section: IDWriteTextFormat,
    fmt_row: IDWriteTextFormat,
    fmt_hint: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
    fmt_badge: IDWriteTextFormat,
}

impl RunPopupView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
        acrylic: bool,
    ) -> windows::core::Result<Self> {
        let pw = (RUN_W as f32 * dpi_scale).round() as u32;
        let ph = (RUN_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }

        Ok(Self {
            visible: false,
            surface,
            w: RUN_W as f32,
            h: RUN_H as f32,
            state: RunState::new(),
            fmt_input: gfx.create_text_format(15.5, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_section: gfx.create_text_format(10.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_row: gfx.create_text_format(13.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_hint: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_btn: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_badge: gfx.create_text_format(10.0, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }

    pub fn reset_open(&mut self, mru: Vec<String>) {
        self.state.reset_open(mru);
        self.visible = true;
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        self.state.tick(dt)
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) -> bool {
        self.state.set_mouse(pos)
    }

    pub fn on_mouse_down(&mut self, x: f32, y: f32) -> bool {
        self.state.on_mouse_down(x, y)
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32) -> (Option<RunPopupAction>, bool) {
        self.state.on_mouse_up(x, y)
    }

    pub fn on_char(&mut self, ch: char) {
        self.state.on_char(ch);
    }

    pub fn on_paste(&mut self, text: &str) {
        self.state.on_paste(text);
    }

    pub fn on_select_all(&mut self) {
        self.state.on_select_all();
    }

    pub fn accept_autocomplete(&mut self) -> bool {
        self.state.accept_autocomplete()
    }

    pub fn move_selection(&mut self, delta: isize) {
        self.state.move_selection(delta);
    }

    pub fn set_browsed_path(&mut self, path: String) {
        self.state.set_browsed_path(path);
    }

    pub fn set_error(&mut self, msg: String) {
        self.state.set_error(msg);
    }

    pub fn submit(&self, force_admin: bool) -> Option<RunPopupAction> {
        self.state.submit(force_admin)
    }

    fn measure_text_width(&self, gfx: &GfxContext, text: &str) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let wtext = wide_null(text);
        let len = wtext.len().saturating_sub(1);
        unsafe {
            if let Ok(layout) = gfx.dwrite.CreateTextLayout(
                &wtext[..len],
                &self.fmt_input,
                2000.0,
                HEADER_H,
            ) {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace;
                }
            }
        }
        0.0
    }

    pub fn render(&self, gfx: &GfxContext, cfg: &AppConfig) {
        let hover_pos = self.state.hover_point();
        let hover_hit = hover_pos.and_then(|(x, y)| {
            if point_in_rect(x, y, esc_pill_rect()) {
                return Some(RunHit::Esc);
            }
            for (i, &mru_idx) in self.state.filtered_indices.iter().enumerate() {
                if point_in_rect(x, y, row_rect(i)) {
                    if let Some(cmd) = self.state.mru.get(mru_idx) {
                        return Some(RunHit::MruRow(cmd.clone()));
                    }
                }
            }
            if point_in_rect(x, y, admin_btn_rect()) {
                return Some(RunHit::AdminToggle);
            }
            if point_in_rect(x, y, browse_btn_rect()) {
                return Some(RunHit::Browse);
            }
            if point_in_rect(x, y, run_btn_rect()) {
                return Some(RunHit::Run);
            }
            None
        });

        self.surface.begin_draw();

        let animating_open = self.state.open_anim < 0.999;
        if animating_open {
            let t = self.state.open_anim.clamp(0.0, 1.0);
            let scale = 0.96 + 0.04 * t;
            let slide_y = (1.0 - t) * -10.0;
            let opacity = (t * 1.15).clamp(0.0, 1.0);
            let cx = self.w * 0.5;
            let cy = 0.0;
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
        let alpha = if cfg.acrylic_backdrop {
            0.20
        } else {
            cfg.dock_opacity.clamp(0.42, 0.90)
        };
        let radius = if cfg.acrylic_backdrop { 10.0 } else { 16.0 };
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::DenseOverlay,
            rect_f(0.0, 0.0, self.w, self.h),
            radius,
            alpha,
            false,
        );

        // 1. Header Input Bar (y = 14..58)
        let prompt_col = if self.state.as_admin {
            (0.96, 0.72, 0.28, 0.96)
        } else {
            (0.46, 0.76, 0.98, 0.95)
        };
        self.draw_prompt_icon(22.0, 30.0, prompt_col);

        let text_x = 48.0;
        let text_max_w = self.w - text_x - 64.0;
        let text_rect = rect_f(text_x, HEADER_Y, text_max_w, HEADER_H);
        let input_w = self.measure_text_width(gfx, &self.state.input);

        if self.state.input.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                "Type a program, folder, document, or URL...",
                &self.fmt_input,
                text_rect,
                tokens.text_muted,
            );
            // Caret at start
            self.surface.draw_line(
                text_x + 1.0,
                HEADER_Y + 11.0,
                text_x + 1.0,
                HEADER_Y + HEADER_H - 11.0,
                1.5,
                tokens.text_primary,
            );
        } else {
            if self.state.select_all {
                let sel_w = (input_w + 4.0).min(text_max_w);
                self.surface.fill_rounded_rect(
                    rect_f(text_x - 2.0, HEADER_Y + 10.0, sel_w, HEADER_H - 20.0),
                    4.0,
                    (0.35, 0.65, 0.98, 0.26),
                );
            }
            self.surface.draw_text_themed(
                cfg,
                &self.state.input,
                &self.fmt_input,
                text_rect,
                tokens.text_primary,
            );

            // Ghost autocomplete suffix
            if let Some(matched) = self.state.autocomplete_match() {
                let typed_chars = self.state.input.chars().count();
                let suffix: String = matched.chars().skip(typed_chars).collect();
                let ghost_x = text_x + input_w;
                let ghost_w = (text_x + text_max_w) - ghost_x;
                if !suffix.is_empty() && ghost_w > 8.0 {
                    self.surface.draw_text(
                        &suffix,
                        &self.fmt_input,
                        rect_f(ghost_x, HEADER_Y, ghost_w, HEADER_H),
                        (0.54, 0.58, 0.66, 0.68),
                    );
                }
            }

            if !self.state.select_all {
                let caret_x = (text_x + input_w + 1.0).min(text_x + text_max_w - 1.0);
                self.surface.draw_line(
                    caret_x,
                    HEADER_Y + 11.0,
                    caret_x,
                    HEADER_Y + HEADER_H - 11.0,
                    1.5,
                    (0.92, 0.95, 1.0, 0.92),
                );
            }
        }

        // Right: quiet ESC hint pill
        let esc_r = esc_pill_rect();
        let esc_bg = if hover_hit == Some(RunHit::Esc) {
            (1.0, 1.0, 1.0, 0.14)
        } else {
            (1.0, 1.0, 1.0, 0.08)
        };
        self.surface.fill_rounded_rect(esc_r, 6.0, esc_bg);
        self.surface.draw_text(
            "ESC",
            &self.fmt_badge,
            esc_r,
            (0.65, 0.70, 0.78, 0.92),
        );

        // 2. Hairline divider + Recent History (y = 64..284)
        self.surface
            .draw_line(16.0, DIVIDER_1_Y, self.w - 16.0, DIVIDER_1_Y, 1.0, tokens.divider);

        self.surface.draw_text_themed(
            cfg,
            "RECENT COMMANDS",
            &self.fmt_section,
            rect_f(18.0, SECTION_Y, 160.0, 16.0),
            tokens.text_muted,
        );

        if let Some(ref err) = self.state.error_msg {
            self.surface.draw_text(
                err,
                &self.fmt_hint,
                rect_f(180.0, SECTION_Y - 1.0, self.w - 198.0, 18.0),
                (0.96, 0.45, 0.45, 0.96),
            );
        } else if self.state.as_admin {
            self.surface.draw_text(
                "RUN AS ADMINISTRATOR",
                &self.fmt_section,
                rect_f(self.w - 180.0, SECTION_Y, 162.0, 16.0),
                (0.96, 0.72, 0.28, 0.95),
            );
        }

        if self.state.filtered_indices.is_empty() {
            let empty_msg = if self.state.mru.is_empty() {
                "Type an app, path, URL, or ms-settings: command"
            } else {
                "No matching recent commands — press Enter to run"
            };
            self.surface.draw_text_themed(
                cfg,
                empty_msg,
                &self.fmt_hint,
                rect_f(18.0, ROW_START_Y + 64.0, self.w - 36.0, 24.0),
                tokens.text_muted,
            );
        } else {
            for (row_idx, &mru_idx) in self.state.filtered_indices.iter().enumerate() {
                let r = row_rect(row_idx);
                let hovered = matches!(
                    &hover_hit,
                    Some(RunHit::MruRow(hcmd)) if self.state.mru.get(mru_idx) == Some(hcmd)
                );
                let selected = self.state.selected == Some(row_idx);
                if selected || hovered {
                    if tokens.is_liquid {
                        self.surface.draw_themed_card(cfg, r, 9.0, hovered);
                    } else {
                        let fill_a = if selected { 0.13 } else { 0.085 };
                        self.surface
                            .fill_rounded_rect(r, 9.0, (1.0, 1.0, 1.0, fill_a));
                        self.surface
                            .stroke_rounded_rect(r, 9.0, 1.0, (1.0, 1.0, 1.0, 0.12));
                    }
                }

                // Subtle command icon pill
                let icon_box = rect_f(r.left + 8.0, r.top + 7.0, 22.0, 22.0);
                self.surface
                    .fill_rounded_rect(icon_box, 6.0, (1.0, 1.0, 1.0, 0.08));
                self.draw_small_prompt_icon(
                    icon_box.left + 6.0,
                    icon_box.top + 6.5,
                    if selected {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    },
                );

                if let Some(cmd) = self.state.mru.get(mru_idx) {
                    self.surface.draw_text_themed(
                        cfg,
                        cmd,
                        &self.fmt_row,
                        rect_f(r.left + 40.0, r.top, r.right - r.left - 52.0, r.bottom - r.top),
                        if selected || hovered {
                            tokens.text_primary
                        } else {
                            tokens.text_secondary
                        },
                    );
                }
            }
        }

        // 3. Bottom Action Footer (y = 290..336)
        self.surface
            .draw_line(16.0, DIVIDER_2_Y, self.w - 16.0, DIVIDER_2_Y, 1.0, (1.0, 1.0, 1.0, 0.08));

        // Admin Shield toggle pill
        let admin_r = admin_btn_rect();
        let admin_hov = hover_hit == Some(RunHit::AdminToggle);
        let (admin_bg, admin_bd, admin_ink) = if self.state.as_admin {
            (
                (0.96, 0.72, 0.28, if admin_hov { 0.26 } else { 0.20 }),
                (0.96, 0.72, 0.28, 0.55),
                (0.98, 0.80, 0.42, 1.0),
            )
        } else {
            (
                (1.0, 1.0, 1.0, if admin_hov { 0.12 } else { 0.065 }),
                (1.0, 1.0, 1.0, if admin_hov { 0.18 } else { 0.10 }),
                (0.76, 0.80, 0.86, 0.92),
            )
        };
        self.surface.fill_rounded_rect(admin_r, 8.0, admin_bg);
        self.surface
            .stroke_rounded_rect(admin_r, 8.0, 1.0, admin_bd);
        self.draw_shield_icon(admin_r.left + 11.0, admin_r.top + 8.0, admin_ink);
        self.surface.draw_text(
            "Admin",
            &self.fmt_btn,
            rect_f(admin_r.left + 24.0, admin_r.top, admin_r.right - admin_r.left - 30.0, BTN_H),
            admin_ink,
        );

        // Center-left shortcut hint
        self.surface.draw_text(
            "Tab Complete · Ctrl+Shift+↵ Admin",
            &self.fmt_hint,
            rect_f(104.0, BTN_Y, 240.0, BTN_H),
            (0.52, 0.56, 0.64, 0.82),
        );

        // Browse... button
        let browse_r = browse_btn_rect();
        let browse_hov = hover_hit == Some(RunHit::Browse);
        self.surface.fill_rounded_rect(
            browse_r,
            8.0,
            (1.0, 1.0, 1.0, if browse_hov { 0.13 } else { 0.075 }),
        );
        self.surface.stroke_rounded_rect(
            browse_r,
            8.0,
            1.0,
            (1.0, 1.0, 1.0, if browse_hov { 0.20 } else { 0.11 }),
        );
        self.draw_folder_icon(browse_r.left + 11.0, browse_r.top + 9.0, (0.86, 0.89, 0.94, 0.95));
        self.surface.draw_text(
            "Browse…",
            &self.fmt_btn,
            rect_f(
                browse_r.left + 22.0,
                browse_r.top,
                browse_r.right - browse_r.left - 26.0,
                BTN_H,
            ),
            (0.90, 0.92, 0.96, 0.96),
        );

        // Primary Run button
        let run_r = run_btn_rect();
        let can_run = !self.state.input.trim().is_empty();
        let run_hov = hover_hit == Some(RunHit::Run);
        if can_run {
            let plat_a = if run_hov { 0.96 } else { 0.88 };
            self.surface
                .fill_rounded_rect(run_r, 8.0, (0.90, 0.91, 0.94, plat_a));
            self.surface.draw_text(
                "Run",
                &self.fmt_btn,
                run_r,
                (0.08, 0.09, 0.11, 1.0),
            );
        } else {
            self.surface
                .fill_rounded_rect(run_r, 8.0, (1.0, 1.0, 1.0, 0.05));
            self.surface
                .stroke_rounded_rect(run_r, 8.0, 1.0, (1.0, 1.0, 1.0, 0.08));
            self.surface.draw_text(
                "Run",
                &self.fmt_btn,
                run_r,
                (0.50, 0.54, 0.60, 0.70),
            );
        }

        if animating_open {
            unsafe {
                self.surface.dc.PopLayer();
                self.surface.dc.SetTransform(&Matrix3x2::identity());
            }
        }

        self.surface.end_draw();
    }

    fn draw_prompt_icon(&self, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(x, y, x + 6.5, y + 5.5, 1.9, col);
        self.surface
            .draw_line(x + 6.5, y + 5.5, x, y + 11.0, 1.9, col);
        self.surface
            .draw_line(x + 9.0, y + 11.5, x + 16.5, y + 11.5, 1.9, col);
    }

    fn draw_small_prompt_icon(&self, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(x, y, x + 4.2, y + 4.0, 1.4, col);
        self.surface
            .draw_line(x + 4.2, y + 4.0, x, y + 8.0, 1.4, col);
        self.surface
            .draw_line(x + 5.8, y + 8.5, x + 10.5, y + 8.5, 1.4, col);
    }

    fn draw_shield_icon(&self, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(x + 5.5, y + 0.5, x + 10.5, y + 2.5, 1.35, col);
        self.surface
            .draw_line(x + 10.5, y + 2.5, x + 9.8, y + 8.5, 1.35, col);
        self.surface
            .draw_line(x + 9.8, y + 8.5, x + 5.5, y + 12.2, 1.35, col);
        self.surface
            .draw_line(x + 5.5, y + 12.2, x + 1.2, y + 8.5, 1.35, col);
        self.surface
            .draw_line(x + 1.2, y + 8.5, x + 0.5, y + 2.5, 1.35, col);
        self.surface
            .draw_line(x + 0.5, y + 2.5, x + 5.5, y + 0.5, 1.35, col);
    }

    fn draw_folder_icon(&self, x: f32, y: f32, col: (f32, f32, f32, f32)) {
        self.surface.stroke_rounded_rect(
            rect_f(x, y + 2.0, 12.0, 9.0),
            1.8,
            1.25,
            col,
        );
        self.surface
            .draw_line(x + 1.2, y + 2.0, x + 4.5, y + 0.5, 1.25, col);
        self.surface
            .draw_line(x + 4.5, y + 0.5, x + 7.0, y + 2.0, 1.25, col);
    }
}

fn esc_pill_rect() -> D2D_RECT_F {
    rect_f(RUN_W as f32 - 54.0, HEADER_Y + 11.0, 38.0, 22.0)
}

fn row_rect(idx: usize) -> D2D_RECT_F {
    rect_f(14.0, ROW_START_Y + idx as f32 * ROW_H, RUN_W as f32 - 28.0, ROW_H - 2.0)
}

fn admin_btn_rect() -> D2D_RECT_F {
    rect_f(16.0, BTN_Y, 78.0, BTN_H)
}

fn browse_btn_rect() -> D2D_RECT_F {
    rect_f(RUN_W as f32 - 182.0, BTN_Y, 88.0, BTN_H)
}

fn run_btn_rect() -> D2D_RECT_F {
    rect_f(RUN_W as f32 - 86.0, BTN_Y, 70.0, BTN_H)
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
    use super::*;

    fn rect_center(r: D2D_RECT_F) -> (f32, f32) {
        ((r.left + r.right) * 0.5, (r.top + r.bottom) * 0.5)
    }

    fn rects_overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    #[test]
    fn open_anim_converges_and_settles() {
        let mut st = RunState::new();
        st.reset_open(vec!["cmd".to_string()]);
        assert_eq!(st.open_anim, 0.0);
        let mut frames = 0;
        while st.tick(1.0 / 60.0) {
            frames += 1;
            assert!(frames < 60, "open_anim should settle under 1s");
        }
        assert_eq!(st.open_anim, 1.0);
        assert!(!st.tick(1.0 / 60.0));
    }

    #[test]
    fn select_all_typing_backspace_autocomplete_and_mru_navigation() {
        let mut st = RunState::new();
        st.reset_open(vec![
            "notepad".to_string(),
            "powershell".to_string(),
            "paint".to_string(),
        ]);
        assert_eq!(st.input, "notepad");
        assert!(st.select_all);

        // Typing replaces pre-filled select_all input
        st.on_char('p');
        assert_eq!(st.input, "p");
        assert!(!st.select_all);
        assert_eq!(st.filtered_indices, vec![0, 1, 2]); // notepad has 'p', powershell, paint

        // Autocomplete accepts first prefix match ("powershell")
        assert!(st.accept_autocomplete());
        assert_eq!(st.input, "powershell");

        // Select all + Backspace clears all
        st.on_select_all();
        assert!(st.select_all);
        st.on_char('\x08');
        assert_eq!(st.input, "");
        assert!(!st.select_all);

        // Arrow navigation syncs input
        st.move_selection(1);
        assert_eq!(st.selected, Some(0));
        assert_eq!(st.input, "notepad");
        st.move_selection(1);
        assert_eq!(st.selected, Some(1));
        assert_eq!(st.input, "powershell");
        st.move_selection(-1);
        assert_eq!(st.selected, Some(0));
        assert_eq!(st.input, "notepad");
    }

    #[test]
    fn press_release_identity_matching() {
        let mut st = RunState::new();
        st.reset_open(vec!["wt".to_string()]);
        st.open_anim = 1.0;

        let (bx, by) = rect_center(browse_btn_rect());
        let (rx, ry) = rect_center(run_btn_rect());

        // Press on Browse, drag-release on Run -> must NOT fire
        st.on_mouse_down(bx, by);
        let (act, _) = st.on_mouse_up(rx, ry);
        assert!(act.is_none());

        // Press and release on Browse -> fires Browse
        st.on_mouse_down(bx, by);
        let (act, _) = st.on_mouse_up(bx, by);
        assert_eq!(act, Some(RunPopupAction::Browse));

        // Press and release on Admin toggle -> toggles as_admin
        let (ax, ay) = rect_center(admin_btn_rect());
        assert!(!st.as_admin);
        st.on_mouse_down(ax, ay);
        let (act, _) = st.on_mouse_up(ax, ay);
        assert!(act.is_none());
        assert!(st.as_admin);

        // Press and release on Run -> fires Run with as_admin = true
        st.on_mouse_down(rx, ry);
        let (act, _) = st.on_mouse_up(rx, ry);
        assert_eq!(
            act,
            Some(RunPopupAction::Run {
                command: "wt".to_string(),
                as_admin: true,
            })
        );
    }

    #[test]
    fn mru_row_press_release_checks_command_identity() {
        let mut st = RunState::new();
        st.reset_open(vec!["notepad".to_string(), "cmd".to_string()]);
        st.open_anim = 1.0;

        let (r0x, r0y) = rect_center(row_rect(0));
        // Press on row 0 ("notepad")
        st.on_mouse_down(r0x, r0y);
        // Filter list so row 0 becomes "cmd"
        st.on_char('c');
        assert_eq!(st.filtered_indices, vec![1]);

        // Release at row 0 -> must NOT launch "cmd" because pressed command was "notepad"
        let (act, _) = st.on_mouse_up(r0x, r0y);
        assert!(act.is_none());

        // Fresh press and release on row 0 ("cmd") -> launches "cmd"
        st.on_mouse_down(r0x, r0y);
        let (act, _) = st.on_mouse_up(r0x, r0y);
        assert_eq!(
            act,
            Some(RunPopupAction::Run {
                command: "cmd".to_string(),
                as_admin: false,
            })
        );
    }

    #[test]
    fn layout_bounds_fit_without_overlap() {
        let w = RUN_W as f32;
        let h = RUN_H as f32;
        let header = rect_f(14.0, HEADER_Y, w - 28.0, HEADER_H);
        let esc = esc_pill_rect();
        assert!(header.bottom <= DIVIDER_1_Y);
        assert!(esc.left >= 0.0 && esc.right <= w && esc.top >= header.top && esc.bottom <= header.bottom);

        let mut rows = Vec::new();
        for i in 0..MAX_MRU_ROWS {
            let r = row_rect(i);
            assert!(r.left >= 0.0 && r.right <= w);
            assert!(r.top >= SECTION_Y + 16.0 && r.bottom <= DIVIDER_2_Y);
            rows.push(r);
        }
        for pair in rows.windows(2) {
            assert!(!rects_overlap(pair[0], pair[1]));
        }

        let admin = admin_btn_rect();
        let browse = browse_btn_rect();
        let run = run_btn_rect();
        for btn in [admin, browse, run] {
            assert!(btn.top >= FOOTER_Y && btn.bottom <= h - 8.0);
            assert!(btn.left >= 12.0 && btn.right <= w - 12.0);
        }
        assert!(!rects_overlap(admin, browse));
        assert!(!rects_overlap(browse, run));
        assert!(!rects_overlap(admin, run));
    }
}
