//! Independent memo entry / detail popup window.
//!
//! The calendar window opens `Edit` mode when a date tile is clicked; clicking a
//! memo row in the island memo page or in the calendar opens `Detail` mode with
//! the complete memo content. Both modes live in their own HWND (`ChalzDock_MemoDlg`)
//! completely separate from the dock clock and the memo calendar.

use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    GlassButtonStyle, SurfaceRole, TextAlign, ThemeTokens,
};
use crate::sys::memo::{Memo, MemoStore, RepeatMode, MAX_MEMO_CHARS};
use std::time::Instant;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_HIT_TEST_METRICS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN, VK_TAB};

pub const MEMO_DIALOG_W: u32 = 440;
pub const MEMO_DIALOG_H: u32 = 424;

const PAD: f32 = 24.0;
const CARET_BLINK_MS: u128 = 530;

const CARET_COLOR: (f32, f32, f32, f32) = (0.965, 0.973, 1.0, 1.0);
const ERROR_COLOR: (f32, f32, f32, f32) = (0.98, 0.56, 0.58, 0.96);
const DARK_INK: (f32, f32, f32, f32) = (0.078, 0.086, 0.11, 1.0);

/// Result of a user interaction with the memo dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoDialogEvent {
    None,
    Redraw,
    Close,
    /// A new memo was persisted from the editor.
    Saved,
    /// An existing memo was modified in place (done state toggled).
    Changed,
    /// An existing memo was deleted.
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogMode {
    Edit { date: (i32, u32, u32) },
    Detail { memo_id: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogField {
    Content,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogHit {
    Close,
    Cancel,
    Save,
    FocusContent,
    FocusTime,
    ToggleRepeat,
    ToggleDone,
    Delete,
}

// ---------------------------------------------------------------------------
// Layout helpers (logical pixels)
// ---------------------------------------------------------------------------

fn close_btn_rect() -> D2D_RECT_F {
    rect_f(MEMO_DIALOG_W as f32 - PAD - 26.0, 16.0, 26.0, 26.0)
}

fn edit_content_rect() -> D2D_RECT_F {
    rect_f(PAD, 94.0, MEMO_DIALOG_W as f32 - PAD * 2.0, 158.0)
}

fn edit_time_rect() -> D2D_RECT_F {
    rect_f(PAD, 266.0, 150.0, 36.0)
}

fn edit_repeat_rect() -> D2D_RECT_F {
    rect_f(PAD + 158.0, 266.0, 96.0, 36.0)
}

fn edit_cancel_rect() -> D2D_RECT_F {
    rect_f(236.0, 346.0, 76.0, 38.0)
}

fn edit_save_rect() -> D2D_RECT_F {
    rect_f(320.0, 346.0, 96.0, 38.0)
}

fn detail_content_rect() -> D2D_RECT_F {
    rect_f(PAD, 74.0, MEMO_DIALOG_W as f32 - PAD * 2.0, 174.0)
}

fn detail_toggle_rect() -> D2D_RECT_F {
    rect_f(PAD, 350.0, 220.0, 38.0)
}

fn detail_delete_rect() -> D2D_RECT_F {
    rect_f(252.0, 350.0, 78.0, 38.0)
}

fn detail_close_rect() -> D2D_RECT_F {
    rect_f(338.0, 350.0, 78.0, 38.0)
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Sakamoto's algorithm: returns 0 = Sunday .. 6 = Saturday.
fn day_of_week(mut y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = m.clamp(1, 12);
    let d = d.clamp(1, days_in_month(y, m));
    if m < 3 {
        y -= 1;
    }
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i32).rem_euclid(7)) as u32
}

fn weekday_key(dow: usize) -> &'static str {
    match dow % 7 {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    }
}

fn date_display(y: i32, m: u32, d: u32) -> String {
    let dow = day_of_week(y, m, d) as usize;
    format!("{y:04}-{m:02}-{d:02} ({})", tr!(weekday_key(dow)))
}

/// Parses the reminder time draft. Empty means "no reminder"; otherwise exactly
/// four digits forming a valid 24h HH:MM time (a colon is allowed and ignored).
fn parse_reminder(raw: &str) -> Result<Option<(u32, u32)>, ()> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() != 4 {
        return Err(());
    }
    let hour: u32 = digits[0..2].parse().map_err(|_| ())?;
    let minute: u32 = digits[2..4].parse().map_err(|_| ())?;
    if hour < 24 && minute < 60 {
        Ok(Some((hour, minute)))
    } else {
        Err(())
    }
}

/// Appends a digit to the HH:MM draft with the same friendly shorthand as the
/// clock popup: "930" becomes "09:30" automatically.
fn append_time_digit(raw: &str, ch: char) -> String {
    let mut digits: String = raw
        .chars()
        .filter(|d| d.is_ascii_digit())
        .take(4)
        .collect();
    if digits.len() >= 4 {
        return raw.to_string();
    }
    digits.push(ch);
    if digits.len() == 3 && digits.as_bytes()[0] >= b'2' {
        digits.insert(0, '0');
    }
    if digits.len() >= 3 {
        digits.insert(2, ':');
    }
    digits
}

/// Caret position at the end of wrapped text, using the same DirectWrite layout
/// used for drawing. Returns (x, y, line_height) relative to the layout origin.
fn wrapped_caret_position(
    dwrite: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    text: &str,
    max_w: f32,
    max_h: f32,
) -> Option<(f32, f32, f32)> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let layout = unsafe { dwrite.CreateTextLayout(&wide, fmt, max_w.max(1.0), max_h.max(1.0)) }.ok()?;
    let mut x = 0.0f32;
    let mut y = 0.0f32;
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    unsafe {
        layout
            .HitTestTextPosition(wide.len() as u32, false, &mut x, &mut y, &mut metrics)
            .ok()?;
    }
    Some((x, y, metrics.height.max(12.0)))
}

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

pub struct MemoDialogView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    mode: Option<DialogMode>,
    memo: Option<Memo>,
    draft: String,
    reminder_draft: String,
    repeat_daily: bool,
    focus: Option<DialogField>,
    error_msg: Option<String>,
    window_active: bool,
    caret_epoch: Instant,
    hits: Vec<(D2D_RECT_F, DialogHit)>,
    mouse_pos: Option<(f32, f32)>,
    dwrite: IDWriteFactory,
    fmt_title: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_count: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_input: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
    fmt_tiny: IDWriteTextFormat,
}

impl MemoDialogView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
        acrylic: bool,
    ) -> windows::core::Result<Self> {
        let pw = (MEMO_DIALOG_W as f32 * dpi_scale).round() as u32;
        let ph = (MEMO_DIALOG_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }
        Ok(Self {
            visible: false,
            surface,
            w: MEMO_DIALOG_W as f32,
            h: MEMO_DIALOG_H as f32,
            mode: None,
            memo: None,
            draft: String::new(),
            reminder_draft: String::new(),
            repeat_daily: false,
            focus: Some(DialogField::Content),
            error_msg: None,
            window_active: true,
            caret_epoch: Instant::now(),
            hits: Vec::new(),
            mouse_pos: None,
            dwrite: gfx.dwrite.clone(),
            fmt_title: gfx.create_text_format(16.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_sub: gfx.create_text_format(11.5, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_count: gfx.create_text_format(10.5, FontWeight::Normal, TextAlign::Right, false)?,
            fmt_body: gfx.create_text_format(12.5, FontWeight::Normal, TextAlign::Left, true)?,
            fmt_input: gfx.create_text_format(13.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_btn: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_tiny: gfx.create_text_format(10.5, FontWeight::Normal, TextAlign::Center, false)?,
        })
    }

    pub fn open_edit(&mut self, date: (i32, u32, u32)) {
        self.mode = Some(DialogMode::Edit { date });
        self.memo = None;
        self.draft.clear();
        self.reminder_draft.clear();
        self.repeat_daily = false;
        self.focus = Some(DialogField::Content);
        self.error_msg = None;
        self.caret_epoch = Instant::now();
        self.hits.clear();
        self.visible = true;
    }

    /// Loads the memo from disk and shows it in full detail. Returns false when
    /// the memo no longer exists (deleted elsewhere).
    pub fn open_detail(&mut self, memo_id: u64) -> bool {
        let store = MemoStore::load_default();
        let Some(memo) = store.find(memo_id).cloned() else {
            return false;
        };
        self.mode = Some(DialogMode::Detail { memo_id });
        self.memo = Some(memo);
        self.focus = None;
        self.error_msg = None;
        self.hits.clear();
        self.visible = true;
        true
    }

    fn reload_detail(&mut self) {
        let Some(DialogMode::Detail { memo_id }) = self.mode else {
            return;
        };
        let store = MemoStore::load_default();
        self.memo = store.find(memo_id).cloned();
    }

    fn is_edit(&self) -> bool {
        matches!(self.mode, Some(DialogMode::Edit { .. }))
    }

    /// True while an edit caret should be considered (visible editor with a
    /// focused field). Used by the host loop to drive caret blinking.
    pub fn is_input_focused(&self) -> bool {
        self.visible && self.is_edit() && self.focus.is_some()
    }

    pub fn caret_blink_visible(&self) -> bool {
        self.is_input_focused()
            && self.window_active
            && ((self.caret_epoch.elapsed().as_millis() / CARET_BLINK_MS) % 2 == 0)
    }

    pub fn set_window_active(&mut self, active: bool) -> bool {
        let changed = self.window_active != active;
        self.window_active = active;
        if active && self.is_input_focused() {
            self.caret_epoch = Instant::now();
        }
        changed
    }

    pub fn set_mouse(&mut self, pos: Option<(f32, f32)>) {
        self.mouse_pos = pos;
    }

    fn is_hovered(&self, rect: D2D_RECT_F) -> bool {
        self.mouse_pos
            .map(|(mx, my)| point_in_rect(mx, my, rect))
            .unwrap_or(false)
    }

    fn focus_field(&mut self, field: DialogField) {
        self.focus = Some(field);
        self.caret_epoch = Instant::now();
    }

    fn toggle_focus(&mut self) {
        match self.focus {
            Some(DialogField::Content) => self.focus_field(DialogField::Time),
            _ => self.focus_field(DialogField::Content),
        }
    }

    fn try_save(&mut self) -> MemoDialogEvent {
        let Some(DialogMode::Edit { date }) = self.mode else {
            return MemoDialogEvent::None;
        };
        let text = self.draft.trim().to_string();
        if text.is_empty() {
            self.error_msg = Some(tr!("Please enter memo content").to_string());
            return MemoDialogEvent::Redraw;
        }
        let (hour, minute) = match parse_reminder(&self.reminder_draft) {
            Ok(Some((h, m))) => (Some(h), Some(m)),
            Ok(None) => (None, None),
            Err(()) => {
                self.error_msg = Some(tr!("Invalid reminder time (HH:MM)").to_string());
                return MemoDialogEvent::Redraw;
            }
        };
        let repeat = if self.repeat_daily {
            RepeatMode::Daily
        } else {
            RepeatMode::Once
        };
        let mut store = MemoStore::load_default();
        match store.add(&text, date.0, date.1, date.2, hour, minute, repeat) {
            Ok(Some(_)) => MemoDialogEvent::Saved,
            Ok(None) => {
                self.error_msg = Some(tr!("Please enter memo content").to_string());
                MemoDialogEvent::Redraw
            }
            Err(_) => {
                self.error_msg = Some(tr!("Could not save memo").to_string());
                MemoDialogEvent::Redraw
            }
        }
    }

    fn toggle_done(&mut self) -> MemoDialogEvent {
        let Some(DialogMode::Detail { memo_id }) = self.mode else {
            return MemoDialogEvent::None;
        };
        let mut store = MemoStore::load_default();
        match store.toggle_done(memo_id) {
            Ok(true) => {
                self.reload_detail();
                self.error_msg = None;
                MemoDialogEvent::Changed
            }
            Ok(false) => {
                self.error_msg = Some(tr!("Memo not found").to_string());
                MemoDialogEvent::Redraw
            }
            Err(_) => {
                self.error_msg = Some(tr!("Could not save memo").to_string());
                MemoDialogEvent::Redraw
            }
        }
    }

    fn delete_memo(&mut self) -> MemoDialogEvent {
        let Some(DialogMode::Detail { memo_id }) = self.mode else {
            return MemoDialogEvent::None;
        };
        let mut store = MemoStore::load_default();
        match store.delete(memo_id) {
            Ok(true) => MemoDialogEvent::Deleted,
            Ok(false) => {
                self.error_msg = Some(tr!("Memo not found").to_string());
                MemoDialogEvent::Redraw
            }
            Err(_) => {
                self.error_msg = Some(tr!("Could not save memo").to_string());
                MemoDialogEvent::Redraw
            }
        }
    }

    pub fn on_click(&mut self, x: f32, y: f32) -> MemoDialogEvent {
        if !self.visible {
            return MemoDialogEvent::None;
        }
        let action = self
            .hits
            .iter()
            .rev()
            .find(|(r, _)| point_in_rect(x, y, *r))
            .map(|(_, a)| *a);
        let Some(action) = action else {
            // Clicking the background blurs the focused field in edit mode.
            if self.is_edit() && self.focus.is_some() {
                self.focus = None;
                return MemoDialogEvent::Redraw;
            }
            return MemoDialogEvent::None;
        };
        match action {
            DialogHit::Close | DialogHit::Cancel => MemoDialogEvent::Close,
            DialogHit::Save => self.try_save(),
            DialogHit::FocusContent => {
                self.focus_field(DialogField::Content);
                MemoDialogEvent::Redraw
            }
            DialogHit::FocusTime => {
                self.focus_field(DialogField::Time);
                MemoDialogEvent::Redraw
            }
            DialogHit::ToggleRepeat => {
                self.repeat_daily = !self.repeat_daily;
                self.focus_field(DialogField::Time);
                MemoDialogEvent::Redraw
            }
            DialogHit::ToggleDone => self.toggle_done(),
            DialogHit::Delete => self.delete_memo(),
        }
    }

    pub fn on_char(&mut self, ch: char) -> MemoDialogEvent {
        if !self.visible || !self.is_edit() {
            return MemoDialogEvent::None;
        }
        match ch {
            // Enter is handled by on_key (WM_KEYDOWN) so it never saves twice.
            '\r' | '\n' => MemoDialogEvent::None,
            '\t' => {
                self.toggle_focus();
                MemoDialogEvent::Redraw
            }
            '\x08' => {
                let changed = if self.focus == Some(DialogField::Time) {
                    let changed = self.reminder_draft.pop().is_some();
                    if changed {
                        self.error_msg = None;
                    }
                    changed
                } else {
                    if self.focus.is_none() {
                        self.focus_field(DialogField::Content);
                    }
                    let changed = self.draft.pop().is_some();
                    if changed {
                        self.error_msg = None;
                    }
                    changed || self.focus == Some(DialogField::Content)
                };
                if changed {
                    self.caret_epoch = Instant::now();
                    MemoDialogEvent::Redraw
                } else {
                    MemoDialogEvent::None
                }
            }
            c if !c.is_control() => {
                if self.focus == Some(DialogField::Time) {
                    self.reminder_draft = append_time_digit(&self.reminder_draft, c);
                    self.caret_epoch = Instant::now();
                    self.error_msg = None;
                    return MemoDialogEvent::Redraw;
                }
                if self.focus.is_none() {
                    self.focus_field(DialogField::Content);
                }
                if self.draft.chars().count() < MAX_MEMO_CHARS {
                    self.draft.push(c);
                    self.error_msg = None;
                }
                self.caret_epoch = Instant::now();
                MemoDialogEvent::Redraw
            }
            _ => MemoDialogEvent::None,
        }
    }

    pub fn on_key(&mut self, vk: u16) -> MemoDialogEvent {
        if !self.visible {
            return MemoDialogEvent::None;
        }
        if vk == VK_ESCAPE.0 {
            return MemoDialogEvent::Close;
        }
        if vk == VK_RETURN.0 {
            return if self.is_edit() {
                self.try_save()
            } else {
                MemoDialogEvent::None
            };
        }
        if vk == VK_TAB.0 && self.is_edit() {
            self.toggle_focus();
            return MemoDialogEvent::Redraw;
        }
        MemoDialogEvent::None
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    pub fn render(&mut self, cfg: &AppConfig) {
        self.hits.clear();
        self.surface.begin_draw();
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

        match self.mode {
            Some(DialogMode::Edit { date }) => self.render_edit(cfg, &tokens, alpha, date),
            Some(DialogMode::Detail { .. }) => self.render_detail(cfg, &tokens, alpha),
            None => {}
        }
        self.surface.end_draw();
    }

    fn render_header(
        &mut self,
        cfg: &AppConfig,
        tokens: &ThemeTokens,
        title: &str,
        subtitle: &str,
    ) {
        self.surface.draw_text_themed(
            cfg,
            title,
            &self.fmt_title,
            rect_f(PAD, 16.0, 320.0, 24.0),
            tokens.text_primary,
        );
        if !subtitle.is_empty() {
            self.surface.draw_text(
                subtitle,
                &self.fmt_sub,
                rect_f(PAD, 42.0, 340.0, 18.0),
                tokens.text_secondary,
            );
        }
        // Close × button (top-right)
        let close_r = close_btn_rect();
        let hov = self.is_hovered(close_r);
        let cx = (close_r.left + close_r.right) * 0.5;
        let cy = (close_r.top + close_r.bottom) * 0.5;
        self.surface.fill_ellipse(
            cx,
            cy,
            12.0,
            12.0,
            if hov {
                (1.0, 1.0, 1.0, 0.20)
            } else {
                (1.0, 1.0, 1.0, 0.08)
            },
        );
        let ink = if hov {
            (1.0, 1.0, 1.0, 1.0)
        } else {
            (0.86, 0.89, 0.94, 0.92)
        };
        self.surface.draw_line(cx - 3.6, cy - 3.6, cx + 3.6, cy + 3.6, 1.5, ink);
        self.surface.draw_line(cx + 3.6, cy - 3.6, cx - 3.6, cy + 3.6, 1.5, ink);
        self.hits.push((close_r, DialogHit::Close));
    }

    fn draw_pill_button(
        &self,
        cfg: &AppConfig,
        alpha: f32,
        rect: D2D_RECT_F,
        label: &str,
        primary: bool,
        hovered: bool,
        enabled: bool,
    ) {
        let light = primary && enabled;
        let style = if light {
            GlassButtonStyle::LightGlass
        } else {
            GlassButtonStyle::DarkGlass
        };
        let radius = ((rect.bottom - rect.top) * 0.5).max(1.0);
        self.surface.draw_glass_button_capsule(
            cfg,
            rect,
            radius,
            style,
            if hovered && enabled { 1.0 } else { 0.0 },
            0.0,
            alpha,
        );
        let color = if light {
            DARK_INK
        } else if enabled {
            if hovered {
                (0.98, 0.99, 1.0, 1.0)
            } else {
                (0.90, 0.93, 0.98, 0.95)
            }
        } else {
            (0.62, 0.66, 0.74, 0.72)
        };
        self.surface.draw_text(label, &self.fmt_btn, rect, color);
    }

    fn render_edit(
        &mut self,
        cfg: &AppConfig,
        tokens: &ThemeTokens,
        alpha: f32,
        date: (i32, u32, u32),
    ) {
        let subtitle = date_display(date.0, date.1, date.2);
        self.render_header(cfg, tokens, tr!("New Memo"), &subtitle);

        // Content field label + character counter
        let content_r = edit_content_rect();
        self.surface.draw_text(
            tr!("Memo content"),
            &self.fmt_sub,
            rect_f(PAD, 73.0, 180.0, 18.0),
            tokens.text_secondary,
        );
        let counter = format!("{}/{}", self.draft.chars().count(), MAX_MEMO_CHARS);
        self.surface.draw_text(
            &counter,
            &self.fmt_count,
            rect_f(MEMO_DIALOG_W as f32 - PAD - 90.0, 73.0, 90.0, 18.0),
            tokens.text_muted,
        );

        let content_focused = self.focus == Some(DialogField::Content);
        let content_hov = self.is_hovered(content_r);
        self.surface
            .fill_rounded_rect(content_r, 12.0, (0.04, 0.045, 0.06, 0.36));
        self.surface.stroke_rounded_rect(
            content_r,
            12.0,
            if content_focused { 1.3 } else { 0.9 },
            if content_focused {
                (0.94, 0.96, 1.0, 0.86)
            } else if content_hov {
                (1.0, 1.0, 1.0, 0.26)
            } else {
                (1.0, 1.0, 1.0, 0.14)
            },
        );
        self.hits.push((content_r, DialogHit::FocusContent));

        let inner = rect_f(
            content_r.left + 12.0,
            content_r.top + 10.0,
            (content_r.right - content_r.left) - 24.0,
            (content_r.bottom - content_r.top) - 20.0,
        );
        let caret_visible = self.caret_blink_visible();
        if self.draft.is_empty() {
            self.surface.draw_text(
                tr!("Enter memo content..."),
                &self.fmt_body,
                inner,
                (0.62, 0.66, 0.74, 0.78),
            );
            if content_focused && caret_visible {
                self.surface.draw_line(
                    inner.left + 0.5,
                    inner.top + 2.0,
                    inner.left + 0.5,
                    inner.top + 17.0,
                    1.5,
                    CARET_COLOR,
                );
            }
        } else {
            self.surface
                .draw_text(&self.draft, &self.fmt_body, inner, tokens.text_primary);
            if content_focused && caret_visible {
                let w = inner.right - inner.left;
                let (cx, cy, ch) = wrapped_caret_position(
                    &self.dwrite,
                    &self.fmt_body,
                    &self.draft,
                    w,
                    10_000.0,
                )
                .unwrap_or((0.0, 0.0, 16.0));
                let x = (inner.left + cx).min(inner.right - 1.0);
                let y = (inner.top + cy + 1.0).min(inner.bottom - 4.0);
                let y2 = (y + ch - 2.0).min(inner.bottom - 1.0);
                if y2 > y {
                    self.surface.draw_line(x, y, x, y2, 1.4, CARET_COLOR);
                }
            }
        }

        // Reminder time input
        let time_r = edit_time_rect();
        let time_focused = self.focus == Some(DialogField::Time);
        let time_hov = self.is_hovered(time_r);
        self.surface
            .fill_rounded_rect(time_r, 13.0, (0.04, 0.045, 0.06, 0.34));
        self.surface.stroke_rounded_rect(
            time_r,
            13.0,
            if time_focused { 1.25 } else { 0.9 },
            if time_focused {
                (0.94, 0.96, 1.0, 0.88)
            } else if time_hov {
                (1.0, 1.0, 1.0, 0.28)
            } else {
                (1.0, 1.0, 1.0, 0.16)
            },
        );
        self.hits.push((time_r, DialogHit::FocusTime));
        let time_lbl = if self.reminder_draft.is_empty() {
            tr!("Reminder time").to_string()
        } else {
            format!("{} {}", tr!("Reminder"), self.reminder_draft)
        };
        self.surface.draw_text(
            &time_lbl,
            &self.fmt_input,
            rect_f(time_r.left + 11.0, time_r.top, 126.0, 36.0),
            if time_focused {
                tokens.text_primary
            } else {
                tokens.text_secondary
            },
        );
        if time_focused && caret_visible {
            self.surface.draw_line(
                time_r.right - 11.0,
                time_r.top + 8.0,
                time_r.right - 11.0,
                time_r.bottom - 8.0,
                1.5,
                CARET_COLOR,
            );
        }

        // Repeat toggle (Once / Daily)
        let repeat_r = edit_repeat_rect();
        let repeat_hov = self.is_hovered(repeat_r);
        self.surface.fill_rounded_rect(
            repeat_r,
            13.0,
            if self.repeat_daily {
                (0.42, 0.78, 0.62, 0.30)
            } else {
                (0.04, 0.045, 0.06, 0.34)
            },
        );
        self.surface.stroke_rounded_rect(
            repeat_r,
            13.0,
            0.9,
            if repeat_hov {
                (1.0, 1.0, 1.0, 0.32)
            } else {
                (1.0, 1.0, 1.0, 0.16)
            },
        );
        let repeat_lbl = if self.repeat_daily {
            tr!("Daily")
        } else {
            tr!("Once")
        };
        self.surface.draw_text(
            repeat_lbl,
            &self.fmt_btn,
            repeat_r,
            if self.repeat_daily {
                (0.72, 0.96, 0.84, 0.98)
            } else {
                (0.86, 0.90, 0.96, 0.92)
            },
        );
        self.hits.push((repeat_r, DialogHit::ToggleRepeat));

        // Inline error message
        if let Some(err) = &self.error_msg {
            self.surface.draw_text(
                err,
                &self.fmt_sub,
                rect_f(PAD, 310.0, MEMO_DIALOG_W as f32 - PAD * 2.0, 18.0),
                ERROR_COLOR,
            );
        }

        // Cancel / Save buttons
        let cancel_r = edit_cancel_rect();
        let cancel_hov = self.is_hovered(cancel_r);
        self.draw_pill_button(cfg, alpha, cancel_r, tr!("Cancel"), false, cancel_hov, true);
        self.hits.push((cancel_r, DialogHit::Cancel));

        let save_r = edit_save_rect();
        let save_hov = self.is_hovered(save_r);
        let can_save = !self.draft.trim().is_empty();
        self.draw_pill_button(cfg, alpha, save_r, tr!("Save"), true, save_hov, can_save);
        self.hits.push((save_r, DialogHit::Save));

        self.surface.draw_text(
            tr!("Enter to save · Esc to cancel"),
            &self.fmt_tiny,
            rect_f(PAD, 392.0, MEMO_DIALOG_W as f32 - PAD * 2.0, 16.0),
            tokens.text_muted,
        );
    }

    fn render_detail(&mut self, cfg: &AppConfig, tokens: &ThemeTokens, alpha: f32) {
        let Some(memo) = self.memo.clone() else {
            // Memo disappeared while the window was open.
            self.render_header(cfg, tokens, tr!("Memo Details"), "");
            self.surface.draw_text(
                tr!("Memo not found"),
                &self.fmt_sub,
                rect_f(PAD, 90.0, MEMO_DIALOG_W as f32 - PAD * 2.0, 20.0),
                ERROR_COLOR,
            );
            let close_r = rect_f(MEMO_DIALOG_W as f32 - PAD - 92.0, 350.0, 92.0, 38.0);
            let close_hov = self.is_hovered(close_r);
            self.draw_pill_button(cfg, alpha, close_r, tr!("Close"), false, close_hov, true);
            self.hits.push((close_r, DialogHit::Close));
            return;
        };

        let subtitle = date_display(memo.year, memo.month, memo.day);
        self.render_header(cfg, tokens, tr!("Memo Details"), &subtitle);

        // Full content card (wrapped text, never truncated)
        let content_r = detail_content_rect();
        self.surface
            .fill_rounded_rect(content_r, 12.0, (0.04, 0.045, 0.06, 0.30));
        self.surface
            .stroke_rounded_rect(content_r, 12.0, 0.9, (1.0, 1.0, 1.0, 0.14));
        let inner = rect_f(
            content_r.left + 14.0,
            content_r.top + 12.0,
            (content_r.right - content_r.left) - 28.0,
            (content_r.bottom - content_r.top) - 24.0,
        );
        let text_color = if memo.done {
            (0.80, 0.84, 0.90, 0.86)
        } else {
            tokens.text_primary
        };
        self.surface
            .draw_text(&memo.text, &self.fmt_body, inner, text_color);

        // Meta: reminder + status
        let reminder_value = if memo.has_reminder() {
            let repeat = if memo.repeat == RepeatMode::Daily {
                tr!("Daily")
            } else {
                tr!("Once")
            };
            format!("{} · {}", memo.time_label(), repeat)
        } else if memo.repeat == RepeatMode::Daily {
            format!("{} · {}", tr!("No reminder"), tr!("Daily"))
        } else {
            tr!("No reminder").to_string()
        };
        let status_value = if memo.done {
            tr!("Done")
        } else {
            tr!("Pending")
        };
        let status_color = if memo.done {
            (0.62, 0.88, 0.74, 0.96)
        } else {
            (0.98, 0.86, 0.56, 0.96)
        };

        self.surface.draw_text(
            tr!("Reminder"),
            &self.fmt_sub,
            rect_f(PAD, 260.0, 64.0, 22.0),
            tokens.text_secondary,
        );
        self.surface.draw_text(
            &reminder_value,
            &self.fmt_input,
            rect_f(PAD + 72.0, 256.0, 292.0, 24.0),
            tokens.text_primary,
        );
        self.surface.draw_line(
            PAD,
            284.0,
            MEMO_DIALOG_W as f32 - PAD,
            284.0,
            1.0,
            tokens.divider,
        );
        self.surface.draw_text(
            tr!("Status"),
            &self.fmt_sub,
            rect_f(PAD, 290.0, 64.0, 22.0),
            tokens.text_secondary,
        );
        self.surface.draw_text(
            status_value,
            &self.fmt_input,
            rect_f(PAD + 72.0, 286.0, 292.0, 24.0),
            status_color,
        );

        if let Some(err) = &self.error_msg {
            self.surface.draw_text(
                err,
                &self.fmt_sub,
                rect_f(PAD, 320.0, MEMO_DIALOG_W as f32 - PAD * 2.0, 18.0),
                ERROR_COLOR,
            );
        }

        // Action buttons: toggle done / delete / close
        let toggle_r = detail_toggle_rect();
        let toggle_hov = self.is_hovered(toggle_r);
        let toggle_lbl = if memo.done {
            tr!("Mark undone")
        } else {
            tr!("Mark done")
        };
        self.draw_pill_button(cfg, alpha, toggle_r, toggle_lbl, !memo.done, toggle_hov, true);
        self.hits.push((toggle_r, DialogHit::ToggleDone));

        let del_r = detail_delete_rect();
        let del_hov = self.is_hovered(del_r);
        self.draw_pill_button(cfg, alpha, del_r, tr!("Delete"), false, del_hov, true);
        self.hits.push((del_r, DialogHit::Delete));

        let close_r = detail_close_rect();
        let close_hov = self.is_hovered(close_r);
        self.draw_pill_button(cfg, alpha, close_r, tr!("Close"), false, close_hov, true);
        self.hits.push((close_r, DialogHit::Close));

        self.surface.draw_text(
            tr!("Esc to close"),
            &self.fmt_tiny,
            rect_f(PAD, 396.0, MEMO_DIALOG_W as f32 - PAD * 2.0, 16.0),
            tokens.text_muted,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_parsing_accepts_empty_and_hhmm_only() {
        assert_eq!(parse_reminder(""), Ok(None));
        assert_eq!(parse_reminder("   "), Ok(None));
        assert_eq!(parse_reminder("09:30"), Ok(Some((9, 30))));
        assert_eq!(parse_reminder("0930"), Ok(Some((9, 30))));
        assert_eq!(parse_reminder("23:59"), Ok(Some((23, 59))));
        assert_eq!(parse_reminder("930"), Err(()));
        assert_eq!(parse_reminder("24:00"), Err(()));
        assert_eq!(parse_reminder("12:60"), Err(()));
        assert_eq!(parse_reminder("abcd"), Err(()));
    }

    #[test]
    fn reminder_digit_entry_auto_pads_and_colons() {
        assert_eq!(append_time_digit("", '9'), "9");
        assert_eq!(append_time_digit("9", '3'), "93");
        assert_eq!(append_time_digit("93", '0'), "09:30");
        assert_eq!(append_time_digit("09:30", '5'), "09:30");
        assert_eq!(append_time_digit("1234", '5'), "1234");
        assert_eq!(append_time_digit("", '0'), "0");
        assert_eq!(append_time_digit("0", '9'), "09");
        assert_eq!(append_time_digit("09", '3'), "09:3");
        assert_eq!(append_time_digit("09:3", '0'), "09:30");
    }

    #[test]
    fn date_display_includes_weekday() {
        // 2026-12-21 is a Monday.
        assert_eq!(day_of_week(2026, 12, 21), 1);
        let label = date_display(2026, 12, 21);
        assert!(label.starts_with("2026-12-21 ("), "unexpected label: {label}");
        assert!(label.ends_with(')'));
    }

    #[test]
    fn dialog_layout_rects_stay_inside_window_and_do_not_overlap() {
        let w = MEMO_DIALOG_W as f32;
        let h = MEMO_DIALOG_H as f32;
        let rects = [
            close_btn_rect(),
            edit_content_rect(),
            edit_time_rect(),
            edit_repeat_rect(),
            edit_cancel_rect(),
            edit_save_rect(),
            detail_content_rect(),
            detail_toggle_rect(),
            detail_delete_rect(),
            detail_close_rect(),
        ];
        for r in rects {
            assert!(r.left >= 0.0 && r.top >= 0.0, "negative origin: {r:?}");
            assert!(r.right <= w && r.bottom <= h, "outside dialog: {r:?}");
            assert!(r.right > r.left && r.bottom > r.top, "empty rect: {r:?}");
        }
        let cr = edit_content_rect();
        let tr = edit_time_rect();
        let rr = edit_repeat_rect();
        assert!(cr.bottom < tr.top, "content must sit above reminder row");
        assert!(tr.right < rr.left, "time and repeat must not overlap");
        assert!(edit_cancel_rect().right < edit_save_rect().left);
        assert!(detail_toggle_rect().right < detail_delete_rect().left);
        assert!(detail_delete_rect().right < detail_close_rect().left);
    }
}
