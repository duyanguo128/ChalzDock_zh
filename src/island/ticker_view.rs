use super::{
    DynamicIslandView, HitBox, HitTarget, IslandAction, DETAIL_HEADER_H, DETAIL_HEADER_TOP,
    IDLE_PILL_H, IDLE_PILL_TOP_Y, VK_BACK, VK_ESCAPE, VK_RETURN,
};
use crate::config::{AppConfig, TickerAccent, TickerFont, TickerIcon, TickerMotion};
use crate::gfx::dcomp::{point_in_rect, rect_f, GlassButtonStyle};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};

pub(super) const TICKER_EXPANDED_H: f32 = 382.0;
pub const TICKER_MAX_CHARS: usize = 80;
pub const TICKER_MARQUEE_SPEED_DIP_S: f32 = 38.0;
const TICKER_MARQUEE_GAP_DIP: f32 = 44.0;
const TICKER_CARET_BLINK_MS: u128 = 530;

pub const TICKER_PRESETS: [(&str, TickerIcon); 4] = [
    ("Focus mode", TickerIcon::Target),
    ("On a call", TickerIcon::Phone),
    ("Back in 5", TickerIcon::Coffee),
    ("Deep work", TickerIcon::Flame),
];
pub const TICKER_TIMER_PRESETS: [Option<u32>; 5] = [Some(5), Some(15), Some(30), Some(60), None];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickerAccentTokens {
    pub stroke_rgb: (f32, f32, f32),
    pub badge_bg_rgba: (f32, f32, f32, f32),
    pub rim_glow_rgba: (f32, f32, f32, f32),
}

pub fn ticker_accent_tokens(accent: TickerAccent) -> TickerAccentTokens {
    match accent {
        TickerAccent::Platinum => {
            let rgb = (228.0 / 255.0, 228.0 / 255.0, 231.0 / 255.0);
            TickerAccentTokens {
                stroke_rgb: rgb,
                badge_bg_rgba: (rgb.0, rgb.1, rgb.2, 0.14),
                rim_glow_rgba: (rgb.0, rgb.1, rgb.2, 0.24),
            }
        }
        TickerAccent::Amber => {
            let rgb = (245.0 / 255.0, 185.0 / 255.0, 89.0 / 255.0);
            TickerAccentTokens {
                stroke_rgb: rgb,
                badge_bg_rgba: (rgb.0, rgb.1, rgb.2, 0.16),
                rim_glow_rgba: (rgb.0, rgb.1, rgb.2, 0.34),
            }
        }
        TickerAccent::Emerald => {
            let rgb = (74.0 / 255.0, 222.0 / 255.0, 128.0 / 255.0);
            TickerAccentTokens {
                stroke_rgb: rgb,
                badge_bg_rgba: (rgb.0, rgb.1, rgb.2, 0.16),
                rim_glow_rgba: (rgb.0, rgb.1, rgb.2, 0.34),
            }
        }
        TickerAccent::Rose => {
            let rgb = (251.0 / 255.0, 113.0 / 255.0, 133.0 / 255.0);
            TickerAccentTokens {
                stroke_rgb: rgb,
                badge_bg_rgba: (rgb.0, rgb.1, rgb.2, 0.16),
                rim_glow_rgba: (rgb.0, rgb.1, rgb.2, 0.34),
            }
        }
        TickerAccent::Sky => {
            let rgb = (96.0 / 255.0, 185.0 / 255.0, 1.0);
            TickerAccentTokens {
                stroke_rgb: rgb,
                badge_bg_rgba: (rgb.0, rgb.1, rgb.2, 0.16),
                rim_glow_rgba: (rgb.0, rgb.1, rgb.2, 0.34),
            }
        }
    }
}

pub fn ticker_pill_badge_rect(pill_r: D2D_RECT_F, icon: TickerIcon) -> Option<D2D_RECT_F> {
    if icon == TickerIcon::None {
        return None;
    }
    let h = pill_r.bottom - pill_r.top;
    let sz = 20.0f32.min((h - 4.0).max(0.0));
    if sz <= 4.0 {
        return None;
    }
    Some(rect_f(
        pill_r.left + 6.0,
        pill_r.top + (h - sz) * 0.5,
        sz,
        sz,
    ))
}

pub fn ticker_pill_text_left(pill_r: D2D_RECT_F, icon: TickerIcon) -> f32 {
    if let Some(badge) = ticker_pill_badge_rect(pill_r, icon) {
        badge.right + 8.0
    } else {
        pill_r.left + 14.0
    }
}

/// Pre-created DirectWrite text formats for Ticker styles (zero per-frame factory calls).
pub struct TickerFonts {
    dwrite: IDWriteFactory,
    pub sans_center: IDWriteTextFormat,
    pub sans_left: IDWriteTextFormat,
    pub mono_center: IDWriteTextFormat,
    pub mono_left: IDWriteTextFormat,
    pub editorial_center: IDWriteTextFormat,
    pub editorial_left: IDWriteTextFormat,
}

impl TickerFonts {
    pub fn new(dwrite: &IDWriteFactory) -> windows::core::Result<Self> {
        let sans_family = resolve_font_family(dwrite, &["Segoe UI Variable Text", "Segoe UI"]);
        let mono_family = resolve_font_family(dwrite, &["Cascadia Mono", "Consolas"]);
        let editorial_family = resolve_font_family(dwrite, &["Georgia", "Cambria", "Times New Roman"]);

        Ok(Self {
            dwrite: dwrite.clone(),
            sans_center: create_ticker_format(
                dwrite,
                &sans_family,
                12.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                true,
                true,
            )?,
            sans_left: create_ticker_format(
                dwrite,
                &sans_family,
                12.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                false,
                false,
            )?,
            mono_center: create_ticker_format(
                dwrite,
                &mono_family,
                11.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                true,
                true,
            )?,
            mono_left: create_ticker_format(
                dwrite,
                &mono_family,
                11.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                false,
                false,
            )?,
            editorial_center: create_ticker_format(
                dwrite,
                &editorial_family,
                12.5,
                DWRITE_FONT_WEIGHT_BOLD,
                true,
                true,
            )?,
            editorial_left: create_ticker_format(
                dwrite,
                &editorial_family,
                12.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                false,
                false,
            )?,
        })
    }

    pub fn format_for(&self, font: TickerFont, centered: bool) -> &IDWriteTextFormat {
        match (font, centered) {
            (TickerFont::CleanSans, true) => &self.sans_center,
            (TickerFont::CleanSans, false) => &self.sans_left,
            (TickerFont::Mono | TickerFont::DotMatrix, true) => &self.mono_center,
            (TickerFont::Mono | TickerFont::DotMatrix, false) => &self.mono_left,
            (TickerFont::Editorial, true) => &self.editorial_center,
            (TickerFont::Editorial, false) => &self.editorial_left,
        }
    }

    /// Measures exact text width via DirectWrite `IDWriteTextLayout::GetMetrics` (cached by caller).
    pub fn measure_text_width(&self, text: &str, font: TickerFont) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        if font == TickerFont::DotMatrix && is_dot_matrix_supported(text) {
            return dot_matrix_text_width(text, 1.85);
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let fmt = self.format_for(font, false);
        unsafe {
            if let Ok(layout) = self.dwrite.CreateTextLayout(&wide, fmt, 10_000.0, 40.0) {
                let mut metrics = std::mem::zeroed();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    let w = metrics.widthIncludingTrailingWhitespace.max(metrics.width);
                    if w.is_finite() && w > 0.0 {
                        return w;
                    }
                }
            }
        }
        estimate_ticker_text_width(text, font)
    }
}

fn resolve_font_family(dwrite: &IDWriteFactory, candidates: &[&str]) -> String {
    unsafe {
        let mut coll = None;
        if dwrite.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(coll) = coll {
                for &name in candidates {
                    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
                    let mut idx = 0u32;
                    let mut exists = windows::Win32::Foundation::BOOL(0);
                    if coll
                        .FindFamilyName(PCWSTR(wide.as_ptr()), &mut idx, &mut exists)
                        .is_ok()
                        && exists.as_bool()
                    {
                        return name.to_string();
                    }
                }
            }
        }
    }
    candidates.last().copied().unwrap_or("Segoe UI").to_string()
}

fn create_ticker_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    centered: bool,
    ellipsis: bool,
) -> windows::core::Result<IDWriteTextFormat> {
    let wide_family: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    let locale: Vec<u16> = "en-us".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let fmt = dwrite.CreateTextFormat(
            PCWSTR(wide_family.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(locale.as_ptr()),
        )?;
        fmt.SetTextAlignment(if centered {
            DWRITE_TEXT_ALIGNMENT_CENTER
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        })?;
        fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        if ellipsis {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let sign = dwrite.CreateEllipsisTrimmingSign(&fmt)?;
            fmt.SetTrimming(&trimming, &sign)?;
        }
        Ok(fmt)
    }
}

pub fn format_ticker_countdown(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn is_dot_matrix_supported(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

pub fn dot_matrix_text_width(text: &str, pitch: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let cols = text.len() as f32 * 6.0 - 1.0;
    (cols * pitch).max(0.0)
}

pub fn estimate_ticker_text_width(text: &str, font: TickerFont) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    match font {
        TickerFont::DotMatrix if is_dot_matrix_supported(text) => {
            dot_matrix_text_width(text, 1.85)
        }
        TickerFont::Mono | TickerFont::DotMatrix => text.chars().count() as f32 * 7.2,
        TickerFont::Editorial => text.chars().count() as f32 * 6.9,
        TickerFont::CleanSans => text.chars().count() as f32 * 6.6,
    }
}

pub fn ticker_idle_pill_target_size(
    text: &str,
    has_countdown: bool,
    hovered: bool,
) -> (f32, f32, f32) {
    let text_est = (text.chars().count() as f32 * 6.8).clamp(80.0, 210.0);
    let chrome = if has_countdown { 130.0 } else { 78.0 };
    let mut w = (text_est + chrome).clamp(280.0, 340.0);
    let h = if hovered {
        w += 8.0;
        IDLE_PILL_H + 2.0
    } else {
        IDLE_PILL_H
    };
    (w, h, IDLE_PILL_TOP_Y)
}

pub fn ticker_idle_pill_stop_rect(pill_r: D2D_RECT_F) -> D2D_RECT_F {
    let sz = 20.0;
    let h = pill_r.bottom - pill_r.top;
    rect_f(
        pill_r.right - 5.0 - sz,
        pill_r.top + (h - sz) * 0.5,
        sz,
        sz,
    )
}

pub fn ticker_needs_animation(
    is_active: bool,
    motion: TickerMotion,
    expanded: bool,
    on_ticker_page: bool,
    effectively_visible: bool,
    hidden: bool,
    blocked_by_overlay: bool,
) -> bool {
    is_active
        && motion == TickerMotion::Marquee
        && effectively_visible
        && !hidden
        && !blocked_by_overlay
        && (!expanded || on_ticker_page)
}

pub struct TickerUiState {
    pub draft_text: String,
    pub active_text: Option<String>,
    pub font: TickerFont,
    pub motion: TickerMotion,
    pub icon: TickerIcon,
    pub accent: TickerAccent,
    pub duration_mins: u32,
    pub untimed: bool,
    pub expires_at: Option<Instant>,
    pub last_whole_sec: u64,
    pub marquee_offset_dip: f32,
    pub input_focused: bool,
    pub caret_epoch: Instant,
    pub caret_on: bool,
    measured_width_cache: Option<(String, TickerFont, f32)>,
}

impl TickerUiState {
    pub fn new(
        font: TickerFont,
        motion: TickerMotion,
        icon: TickerIcon,
        accent: TickerAccent,
        default_mins: u32,
    ) -> Self {
        Self {
            draft_text: String::new(),
            active_text: None,
            font,
            motion,
            icon,
            accent,
            duration_mins: default_mins.clamp(1, 240),
            untimed: false,
            expires_at: None,
            last_whole_sec: 0,
            marquee_offset_dip: 0.0,
            input_focused: false,
            caret_epoch: Instant::now(),
            caret_on: true,
            measured_width_cache: None,
        }
    }

    pub fn cached_text_width(&mut self, fonts: &TickerFonts, text: &str, font: TickerFont) -> f32 {
        if let Some((ref cached_text, cached_font, w)) = self.measured_width_cache {
            if cached_font == font && cached_text == text {
                return w;
            }
        }
        let w = fonts.measure_text_width(text, font);
        self.measured_width_cache = Some((text.to_string(), font, w));
        w
    }

    pub fn sync_from_config(&mut self, cfg: &AppConfig) {
        self.font = cfg.ticker_font;
        self.motion = cfg.ticker_motion;
        self.icon = cfg.ticker_icon;
        self.accent = cfg.ticker_accent;
        self.duration_mins = cfg.ticker_default_mins.clamp(1, 240);
    }

    pub fn is_active(&self) -> bool {
        self.active_text.as_deref().is_some_and(|s| !s.is_empty())
    }

    pub fn preview_text(&self) -> (&str, bool) {
        let draft = self.draft_text.trim();
        if !draft.is_empty() {
            (draft, false)
        } else if let Some(active) = self.active_text.as_deref().filter(|s| !s.is_empty()) {
            (active, false)
        } else {
            ("Focus mode", true)
        }
    }

    pub fn remaining_secs_at(&self, now: Instant) -> Option<u64> {
        let exp = self.expires_at?;
        Some(exp.saturating_duration_since(now).as_secs_f64().ceil() as u64)
    }

    pub fn start_at(&mut self, now: Instant) -> bool {
        let text = self.draft_text.trim().to_string();
        let chosen = if !text.is_empty() {
            text
        } else if let Some(existing) = self.active_text.clone().filter(|s| !s.is_empty()) {
            existing
        } else {
            return false;
        };
        self.active_text = Some(chosen);
        self.marquee_offset_dip = 0.0;
        if self.untimed {
            self.expires_at = None;
            self.last_whole_sec = 0;
        } else {
            let secs = u64::from(self.duration_mins.clamp(1, 240)) * 60;
            self.expires_at = Some(now + Duration::from_secs(secs));
            self.last_whole_sec = secs;
        }
        self.input_focused = false;
        true
    }

    pub fn stop(&mut self) {
        self.active_text = None;
        self.expires_at = None;
        self.last_whole_sec = 0;
        self.marquee_offset_dip = 0.0;
    }

    pub fn set_timer_preset(&mut self, mins_opt: Option<u32>) -> Option<u32> {
        match mins_opt {
            Some(m) => {
                self.untimed = false;
                self.duration_mins = m.clamp(1, 240);
                Some(self.duration_mins)
            }
            None => {
                self.untimed = true;
                None
            }
        }
    }

    pub fn step_duration(&mut self, delta: i32) -> u32 {
        self.untimed = false;
        let next = (self.duration_mins as i32 + delta).clamp(1, 240) as u32;
        self.duration_mins = next;
        next
    }

    pub fn focus_input(&mut self) {
        self.input_focused = true;
        self.caret_epoch = Instant::now();
        self.caret_on = true;
    }

    pub fn blur_input(&mut self) -> bool {
        if self.input_focused {
            self.input_focused = false;
            true
        } else {
            false
        }
    }

    pub fn on_char(&mut self, ch: char) -> bool {
        if ch.is_control() || self.draft_text.chars().count() >= TICKER_MAX_CHARS {
            return false;
        }
        self.draft_text.push(ch);
        self.caret_epoch = Instant::now();
        self.caret_on = true;
        true
    }

    /// Returns `(changed, should_show_and_collapse)`.
    pub fn on_key_down(&mut self, vk: u32, now: Instant) -> (bool, bool) {
        match vk {
            VK_BACK => {
                let popped = self.draft_text.pop().is_some();
                if popped {
                    self.caret_epoch = now;
                    self.caret_on = true;
                }
                (popped, false)
            }
            VK_RETURN => {
                if self.start_at(now) {
                    (true, true)
                } else {
                    (false, false)
                }
            }
            VK_ESCAPE => (self.blur_input(), false),
            _ => (false, false),
        }
    }

    /// Advances auto-expiry, 1-Hz countdown redraws, caret blink, and Marquee offset.
    /// Returns `(marquee_animating, redraw_needed)`.
    #[allow(clippy::too_many_arguments)]
    pub fn advance(
        &mut self,
        dt: f32,
        now: Instant,
        expanded: bool,
        on_ticker_page: bool,
        effectively_visible: bool,
        hidden: bool,
        blocked_by_overlay: bool,
    ) -> (bool, bool) {
        let mut redraw = false;

        // Auto-expiry check even when hidden or Static
        if let Some(exp) = self.expires_at {
            if now >= exp {
                self.stop();
                redraw = true;
            } else {
                let whole = exp.saturating_duration_since(now).as_secs_f64().ceil() as u64;
                if whole != self.last_whole_sec {
                    self.last_whole_sec = whole;
                    if effectively_visible && !hidden && !blocked_by_overlay {
                        redraw = true;
                    }
                }
            }
        }

        // Caret blink only while Ticker input is focused and visible
        if effectively_visible
            && !hidden
            && !blocked_by_overlay
            && expanded
            && on_ticker_page
            && self.input_focused
        {
            let caret_on = (self.caret_epoch.elapsed().as_millis() / TICKER_CARET_BLINK_MS)
                .is_multiple_of(2);
            if caret_on != self.caret_on {
                self.caret_on = caret_on;
                redraw = true;
            }
        }

        // Marquee 60Hz animation ONLY when Ticker is active, Marquee selected, and effectively visible
        if ticker_needs_animation(
            self.is_active(),
            self.motion,
            expanded,
            on_ticker_page,
            effectively_visible,
            hidden,
            blocked_by_overlay,
        ) {
            self.marquee_offset_dip += dt * TICKER_MARQUEE_SPEED_DIP_S;
            if self.marquee_offset_dip > 100_000.0 {
                self.marquee_offset_dip %= 10_000.0;
            }
            (true, true)
        } else {
            (false, redraw)
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TickerLayout {
    pub preview_well_r: D2D_RECT_F,
    pub preview_label_r: D2D_RECT_F,
    pub preview_caption_r: D2D_RECT_F,
    pub preview_pill_r: D2D_RECT_F,
    pub input_card_r: D2D_RECT_F,
    pub input_box_r: D2D_RECT_F,
    pub input_clear_r: D2D_RECT_F,
    pub preset_btns: [D2D_RECT_F; 4],
    pub icon_lbl_r: D2D_RECT_F,
    pub icon_btns: [D2D_RECT_F; 10],
    pub mood_lbl_r: D2D_RECT_F,
    pub mood_btns: [D2D_RECT_F; 5],
    pub font_lbl_r: D2D_RECT_F,
    pub font_btns: [D2D_RECT_F; 4],
    pub motion_lbl_r: D2D_RECT_F,
    pub motion_btns: [D2D_RECT_F; 2],
    pub timer_lbl_r: D2D_RECT_F,
    pub timer_btns: [D2D_RECT_F; 5],
    pub show_steppers: bool,
    pub step_minus_r: D2D_RECT_F,
    pub step_val_r: D2D_RECT_F,
    pub step_plus_r: D2D_RECT_F,
    pub stop_btn_r: D2D_RECT_F,
    pub show_btn_r: D2D_RECT_F,
}

pub(super) fn ticker_header_status_rect(
    x0: f32,
    y0: f32,
    w: f32,
    status_lbl: &str,
) -> D2D_RECT_F {
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    let settings_left = x0 + w - 14.0 - btn_sz;
    let pill_w = (status_lbl.len() as f32 * 6.5 + 24.0).clamp(84.0, 152.0);
    rect_f(settings_left - 8.0 - pill_w, cy + 2.0, pill_w, 24.0)
}

pub(super) fn ticker_layout(x0: f32, content_y: f32, w: f32, is_active: bool) -> TickerLayout {
    let safe_w = w.max(0.0);
    let pad = 14.0f32.min(safe_w * 0.5);
    let inner_x = x0 + pad;
    let inner_w = (safe_w - pad * 2.0).max(260.0);
    let top_y = content_y + 4.0;

    // Top Card — Live Idle Pill Preview (74 DIP: 14 DIP header row + 10 DIP gap + 30 DIP pill)
    let preview_well_r = rect_f(inner_x, top_y, inner_w, 74.0);
    let preview_hdr_y = preview_well_r.top + 8.0;
    let preview_hdr_h = 14.0;
    let preview_label_r = rect_f(preview_well_r.left + 12.0, preview_hdr_y, 82.0, preview_hdr_h);
    let preview_cap_x = preview_label_r.right + 8.0;
    let preview_cap_w = (preview_well_r.right - 12.0 - preview_cap_x).max(0.0);
    let preview_caption_r = rect_f(preview_cap_x, preview_hdr_y, preview_cap_w, preview_hdr_h);
    let pill_w = (inner_w - 40.0).clamp(180.0, 340.0);
    let preview_pill_r = rect_f(
        preview_well_r.left + (inner_w - pill_w) * 0.5,
        preview_label_r.bottom + 10.0,
        pill_w,
        IDLE_PILL_H,
    );

    // Middle Card — Message Input & Icon-Paired Quick Presets (94 DIP)
    let input_card_y = preview_well_r.bottom + 10.0;
    let input_card_r = rect_f(inner_x, input_card_y, inner_w, 94.0);
    let input_box_r = rect_f(
        input_card_r.left + 10.0,
        input_card_r.top + 10.0,
        (inner_w - 20.0).max(120.0),
        34.0,
    );
    let input_clear_r = rect_f(input_box_r.right - 28.0, input_box_r.top + 5.0, 24.0, 24.0);

    let preset_y = input_box_r.bottom + 10.0;
    let preset_gap = 6.0;
    let preset_w = ((inner_w - 20.0 - preset_gap * 3.0) / 4.0).max(40.0);
    let preset_btns = std::array::from_fn(|i| {
        rect_f(
            input_card_r.left + 10.0 + i as f32 * (preset_w + preset_gap),
            preset_y,
            preset_w,
            28.0,
        )
    });

    // Row 1 — Icon Picker (10 circular 26x26 pills) & Mood Swatches (5 circular 20x20 swatches)
    let icon_row_y = input_card_r.bottom + 11.0;
    let icon_row_h = 30.0;
    let mood_lbl_w = if inner_w >= 340.0 {
        38.0f32.min(inner_w * 0.12)
    } else {
        26.0
    };
    let mood_sz = if inner_w >= 460.0 {
        20.0
    } else if inner_w >= 340.0 {
        16.0
    } else {
        11.0
    };
    let mood_gap = if inner_w >= 460.0 {
        8.0
    } else if inner_w >= 340.0 {
        4.0
    } else {
        2.0
    };
    let mood_group_w = mood_sz * 5.0 + mood_gap * 4.0;
    let mood_x = inner_x + inner_w - mood_group_w;
    let mood_lbl_r = rect_f(
        mood_x - 6.0 - mood_lbl_w,
        icon_row_y,
        mood_lbl_w,
        icon_row_h,
    );
    let mood_y = icon_row_y + (icon_row_h - mood_sz) * 0.5;
    let mood_btns = std::array::from_fn(|i| {
        rect_f(
            mood_x + i as f32 * (mood_sz + mood_gap),
            mood_y,
            mood_sz,
            mood_sz,
        )
    });

    let icon_lbl_w = if inner_w >= 340.0 {
        34.0f32.min(inner_w * 0.11)
    } else {
        24.0
    };
    let icon_lbl_r = rect_f(inner_x, icon_row_y, icon_lbl_w, icon_row_h);
    let icon_x0 = icon_lbl_r.right + 6.0;
    let icon_avail_w = (mood_lbl_r.left - 8.0 - icon_x0).max(60.0);
    let icon_gap = if icon_avail_w >= 300.0 { 5.0 } else { 2.0 };
    let icon_sz = ((icon_avail_w - icon_gap * 9.0) / 10.0).clamp(4.0, 26.0);
    let icon_y = icon_row_y + (icon_row_h - icon_sz) * 0.5;
    let icon_btns = std::array::from_fn(|i| {
        rect_f(
            icon_x0 + i as f32 * (icon_sz + icon_gap),
            icon_y,
            icon_sz,
            icon_sz,
        )
    });

    // Row 2 — Font & Motion controls
    let row1_y = icon_row_y + icon_row_h + 11.0;
    let row1_h = 32.0;
    let font_lbl_w = 38.0f32.min(inner_w * 0.12);
    let motion_lbl_w = 48.0f32.min(inner_w * 0.14);
    let motion_seg_w = if inner_w >= 340.0 {
        (inner_w * 0.24).clamp(92.0, 148.0)
    } else {
        (inner_w * 0.28).clamp(64.0, 92.0)
    };
    let motion_x = inner_x + inner_w - motion_seg_w;
    let motion_lbl_r = rect_f(motion_x - 6.0 - motion_lbl_w, row1_y, motion_lbl_w, row1_h);
    let m_gap = if inner_w >= 340.0 { 4.0 } else { 2.0 };
    let m_w = ((motion_seg_w - m_gap) * 0.5).max(24.0);
    let motion_btns = [
        rect_f(motion_x, row1_y, m_w, row1_h),
        rect_f(motion_x + m_w + m_gap, row1_y, m_w, row1_h),
    ];

    let font_lbl_r = rect_f(inner_x, row1_y, font_lbl_w, row1_h);
    let font_seg_x = font_lbl_r.right + 6.0;
    let f_gap = if inner_w >= 340.0 { 4.0 } else { 2.0 };
    let font_seg_w = (motion_lbl_r.left - 10.0 - font_seg_x).max(40.0);
    let f_w = ((font_seg_w - f_gap * 3.0) / 4.0).max(8.0);
    let font_btns = std::array::from_fn(|i| {
        rect_f(
            font_seg_x + i as f32 * (f_w + f_gap),
            row1_y,
            f_w,
            row1_h,
        )
    });

    // Row 3 — Timer Presets + optional (- / +) Steppers + Show / Stop Action
    let row2_y = row1_y + row1_h + 11.0;
    let row2_h = 34.0;
    let show_w = if inner_w >= 340.0 {
        (inner_w * 0.16).clamp(72.0, 96.0)
    } else {
        (inner_w * 0.22).clamp(58.0, 72.0)
    };
    let stop_sz = if is_active { 34.0 } else { 0.0 };
    let stop_gap = if is_active { 6.0 } else { 0.0 };
    let show_btn_r = rect_f(inner_x + inner_w - show_w, row2_y, show_w, row2_h);
    let stop_btn_r = rect_f(
        show_btn_r.left - stop_gap - stop_sz,
        row2_y,
        stop_sz,
        row2_h,
    );

    let timer_lbl_w = 40.0f32.min(inner_w * 0.12);
    let timer_lbl_r = rect_f(inner_x, row2_y, timer_lbl_w, row2_h);
    let actions_left = if is_active {
        stop_btn_r.left
    } else {
        show_btn_r.left
    };
    let t_x0 = timer_lbl_r.right + 6.0;
    let avail_w = (actions_left - 8.0 - t_x0).max(0.0);
    let step_btn_w = 28.0;
    let step_val_w = (avail_w * 0.14).clamp(36.0, 48.0);
    let stepper_total = step_btn_w * 2.0 + step_val_w + 8.0;
    let min_presets_with_steppers = 126.0;
    let show_steppers = avail_w >= min_presets_with_steppers + stepper_total + 10.0;

    let (t_gap, presets_w) = if show_steppers {
        (4.0, (avail_w - stepper_total - 10.0).max(0.0))
    } else {
        (if avail_w >= 110.0 { 4.0 } else { 2.0 }, avail_w)
    };
    let t_w = ((presets_w - t_gap * 4.0) / 5.0).max(0.0);
    let timer_btns = std::array::from_fn(|i| {
        rect_f(t_x0 + i as f32 * (t_w + t_gap), row2_y, t_w, row2_h)
    });

    let (step_minus_r, step_val_r, step_plus_r) = if show_steppers {
        let step_x = timer_btns[4].right + 10.0;
        let minus = rect_f(step_x, row2_y + 3.0, step_btn_w, 28.0);
        let val = rect_f(minus.right + 4.0, row2_y + 3.0, step_val_w, 28.0);
        let plus = rect_f(val.right + 4.0, row2_y + 3.0, step_btn_w, 28.0);
        (minus, val, plus)
    } else {
        let z = rect_f(actions_left, row2_y + 3.0, 0.0, 0.0);
        (z, z, z)
    };

    TickerLayout {
        preview_well_r,
        preview_label_r,
        preview_caption_r,
        preview_pill_r,
        input_card_r,
        input_box_r,
        input_clear_r,
        preset_btns,
        icon_lbl_r,
        icon_btns,
        mood_lbl_r,
        mood_btns,
        font_lbl_r,
        font_btns,
        motion_lbl_r,
        motion_btns,
        timer_lbl_r,
        timer_btns,
        show_steppers,
        step_minus_r,
        step_val_r,
        step_plus_r,
        stop_btn_r,
        show_btn_r,
    }
}

/// 5x7 ASCII bitmap glyphs for printable ASCII `0x20..=0x7E` (bits 4..0 = left..right).
const FONT_5X7: [[u8; 7]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04], // '!'
    [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00], // '"'
    [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00], // '#'
    [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04], // '$'
    [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13], // '%'
    [0x08, 0x14, 0x14, 0x08, 0x15, 0x12, 0x0D], // '&'
    [0x04, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00], // '\''
    [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02], // '('
    [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08], // ')'
    [0x00, 0x0A, 0x04, 0x1F, 0x04, 0x0A, 0x00], // '*'
    [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00], // '+'
    [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08], // ','
    [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00], // '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x04], // '.'
    [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10], // '/'
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // '0'
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // '1'
    [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F], // '2'
    [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E], // '3'
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02], // '4'
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E], // '5'
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E], // '6'
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // '7'
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E], // '8'
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C], // '9'
    [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00], // ':'
    [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08], // ';'
    [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02], // '<'
    [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00], // '='
    [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08], // '>'
    [0x0E, 0x11, 0x02, 0x04, 0x04, 0x00, 0x04], // '?'
    [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E], // '@'
    [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // 'A'
    [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E], // 'B'
    [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E], // 'C'
    [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E], // 'D'
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F], // 'E'
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10], // 'F'
    [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F], // 'G'
    [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // 'H'
    [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E], // 'I'
    [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C], // 'J'
    [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11], // 'K'
    [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F], // 'L'
    [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11], // 'M'
    [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11], // 'N'
    [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // 'O'
    [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10], // 'P'
    [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D], // 'Q'
    [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11], // 'R'
    [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E], // 'S'
    [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // 'T'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // 'U'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04], // 'V'
    [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11], // 'W'
    [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11], // 'X'
    [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04], // 'Y'
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F], // 'Z'
    [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E], // '['
    [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01], // '\\'
    [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E], // ']'
    [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00], // '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F], // '_'
    [0x08, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00], // '`'
    [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F], // 'a'
    [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E], // 'b'
    [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E], // 'c'
    [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F], // 'd'
    [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E], // 'e'
    [0x06, 0x08, 0x1E, 0x08, 0x08, 0x08, 0x08], // 'f'
    [0x00, 0x0F, 0x11, 0x11, 0x0F, 0x01, 0x0E], // 'g'
    [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11], // 'h'
    [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E], // 'i'
    [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C], // 'j'
    [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12], // 'k'
    [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E], // 'l'
    [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11], // 'm'
    [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11], // 'n'
    [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E], // 'o'
    [0x00, 0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10], // 'p'
    [0x00, 0x0F, 0x11, 0x11, 0x0F, 0x01, 0x01], // 'q'
    [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10], // 'r'
    [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E], // 's'
    [0x08, 0x08, 0x1E, 0x08, 0x08, 0x09, 0x06], // 't'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D], // 'u'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04], // 'v'
    [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A], // 'w'
    [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11], // 'x'
    [0x00, 0x11, 0x11, 0x0F, 0x01, 0x11, 0x0E], // 'y'
    [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F], // 'z'
    [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02], // '{'
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // '|'
    [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08], // '}'
    [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00], // '~'
];

impl DynamicIslandView {
    pub(super) fn draw_ticker_module_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        // Original ChalzDock megaphone / broadcast ticker vector glyph
        let s = scale;
        let bell_top = (cx + 4.8 * s, cy - 4.6 * s);
        let bell_bot = (cx + 4.8 * s, cy + 3.2 * s);
        let neck_top = (cx - 2.4 * s, cy - 2.0 * s);
        let neck_bot = (cx - 2.4 * s, cy + 0.8 * s);
        self.surface.fill_triangle(
            neck_top,
            bell_top,
            bell_bot,
            (col.0, col.1, col.2, col.3 * 0.24),
        );
        self.surface.fill_triangle(
            neck_top,
            bell_bot,
            neck_bot,
            (col.0, col.1, col.2, col.3 * 0.24),
        );
        self.surface
            .draw_line(neck_top.0, neck_top.1, bell_top.0, bell_top.1, 1.35, col);
        self.surface
            .draw_line(bell_top.0, bell_top.1, bell_bot.0, bell_bot.1, 1.4, col);
        self.surface
            .draw_line(bell_bot.0, bell_bot.1, neck_bot.0, neck_bot.1, 1.35, col);
        self.surface.stroke_rounded_rect(
            rect_f(cx - 5.4 * s, cy - 2.1 * s, 3.0 * s, 3.0 * s),
            1.0,
            1.3,
            col,
        );
        // Handle
        self.surface.draw_line(
            cx - 3.6 * s,
            cy + 1.0 * s,
            cx - 2.6 * s,
            cy + 4.6 * s,
            1.35,
            col,
        );
        // Sound pulse line
        self.surface.draw_arc(
            cx + 4.8 * s,
            cy - 0.7 * s,
            2.6 * s,
            -42.0,
            84.0,
            1.2,
            (col.0, col.1, col.2, col.3 * 0.82),
        );
    }

    /// Crisp Direct2D geometric stroke icon renderer for all 10 `TickerIcon` variants (ZERO emojis).
    pub(super) fn draw_ticker_icon(
        &self,
        icon: TickerIcon,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        let sw = (1.3 * s).max(1.0);
        match icon {
            TickerIcon::None => {
                // Subtle slash circle (picker only)
                self.surface
                    .stroke_ellipse(cx, cy, 4.7 * s, 4.7 * s, sw, col);
                self.surface.draw_line(
                    cx - 3.2 * s,
                    cy + 3.2 * s,
                    cx + 3.2 * s,
                    cy - 3.2 * s,
                    sw,
                    col,
                );
            }
            TickerIcon::Target => {
                // Concentric circles + center dot
                self.surface
                    .stroke_ellipse(cx, cy, 5.0 * s, 5.0 * s, sw, col);
                self.surface
                    .stroke_ellipse(cx, cy, 2.7 * s, 2.7 * s, (sw * 0.9).max(0.95), col);
                self.surface
                    .fill_ellipse(cx, cy, 1.15 * s, 1.15 * s, col);
            }
            TickerIcon::Headphones => {
                // Arch headband + dual earcups
                self.surface
                    .draw_arc(cx, cy + 0.6 * s, 4.5 * s, 180.0, 180.0, sw, col);
                self.surface.fill_rounded_rect(
                    rect_f(cx - 5.4 * s, cy + 0.2 * s, 2.2 * s, 4.1 * s),
                    1.0 * s,
                    col,
                );
                self.surface.fill_rounded_rect(
                    rect_f(cx + 3.2 * s, cy + 0.2 * s, 2.2 * s, 4.1 * s),
                    1.0 * s,
                    col,
                );
            }
            TickerIcon::Coffee => {
                // Cup body + right handle + 2 subtle steam curves
                let cup = rect_f(cx - 4.3 * s, cy - 0.8 * s, 6.7 * s, 5.2 * s);
                self.surface.fill_rounded_rect(
                    cup,
                    1.3 * s,
                    (col.0, col.1, col.2, col.3 * 0.16),
                );
                self.surface.stroke_rounded_rect(cup, 1.3 * s, sw, col);
                self.surface.draw_arc(
                    cup.right,
                    cup.top + 2.4 * s,
                    1.65 * s,
                    -90.0,
                    180.0,
                    (sw * 0.9).max(0.95),
                    col,
                );
                // Two subtle steam arcs
                self.surface.draw_arc(
                    cx - 1.6 * s,
                    cup.top - 2.2 * s,
                    1.1 * s,
                    -65.0,
                    130.0,
                    (sw * 0.85).max(0.9),
                    (col.0, col.1, col.2, col.3 * 0.85),
                );
                self.surface.draw_arc(
                    cx + 0.8 * s,
                    cup.top - 2.2 * s,
                    1.1 * s,
                    -65.0,
                    130.0,
                    (sw * 0.85).max(0.9),
                    (col.0, col.1, col.2, col.3 * 0.85),
                );
            }
            TickerIcon::Flame => {
                // Clean tapered teardrop flame via Direct2D cubic Beziers
                self.draw_flame_vector(cx, cy, s, sw, col);
            }
            TickerIcon::Code => {
                // Crisp < /> chevrons + slash
                self.surface.draw_line(
                    cx - 2.6 * s,
                    cy - 2.8 * s,
                    cx - 5.4 * s,
                    cy,
                    sw,
                    col,
                );
                self.surface.draw_line(
                    cx - 5.4 * s,
                    cy,
                    cx - 2.6 * s,
                    cy + 2.8 * s,
                    sw,
                    col,
                );
                self.surface.draw_line(
                    cx + 1.0 * s,
                    cy - 3.8 * s,
                    cx - 1.0 * s,
                    cy + 3.8 * s,
                    sw,
                    col,
                );
                self.surface.draw_line(
                    cx + 2.6 * s,
                    cy - 2.8 * s,
                    cx + 5.4 * s,
                    cy,
                    sw,
                    col,
                );
                self.surface.draw_line(
                    cx + 5.4 * s,
                    cy,
                    cx + 2.6 * s,
                    cy + 2.8 * s,
                    sw,
                    col,
                );
            }
            TickerIcon::Phone => {
                // Clean minimal curved handset stroke
                self.draw_phone_vector(cx, cy, s, sw, col);
            }
            TickerIcon::Moon => {
                // Crisp crescent arc using existing Direct2D crescent glyph
                self.draw_crescent_moon_glyph(cx + 0.3 * s, cy, 4.9 * s, 1.55 * s, col, None);
            }
            TickerIcon::Bolt => {
                // Sharp lightning zig-zag
                let bsw = (1.35 * s).max(1.05);
                self.surface.draw_line(
                    cx + 1.1 * s,
                    cy - 5.1 * s,
                    cx - 2.6 * s,
                    cy + 0.3 * s,
                    bsw,
                    col,
                );
                self.surface.draw_line(
                    cx - 2.6 * s,
                    cy + 0.3 * s,
                    cx + 1.4 * s,
                    cy + 0.3 * s,
                    bsw,
                    col,
                );
                self.surface.draw_line(
                    cx + 1.4 * s,
                    cy + 0.3 * s,
                    cx - 1.2 * s,
                    cy + 5.2 * s,
                    bsw,
                    col,
                );
            }
            TickerIcon::BellOff => {
                // Bell silhouette with crisp diagonal slash
                self.draw_bell_icon_colored(
                    cx,
                    cy,
                    0.76 * s,
                    (col.0, col.1, col.2, col.3 * 0.90),
                );
                self.surface.draw_line(
                    cx - 4.8 * s,
                    cy - 4.4 * s,
                    cx + 4.8 * s,
                    cy + 4.4 * s,
                    (1.45 * s).max(1.1),
                    col,
                );
            }
        }
    }

    fn draw_flame_vector(
        &self,
        cx: f32,
        cy: f32,
        s: f32,
        sw: f32,
        col: (f32, f32, f32, f32),
    ) {
        unsafe {
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            let tip = D2D_POINT_2F {
                x: cx + 0.2 * s,
                y: cy - 5.3 * s,
            };
            let base = D2D_POINT_2F {
                x: cx,
                y: cy + 5.0 * s,
            };
            sink.BeginFigure(tip, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: cx + 4.2 * s,
                    y: cy - 1.6 * s,
                },
                point2: D2D_POINT_2F {
                    x: cx + 4.6 * s,
                    y: cy + 4.6 * s,
                },
                point3: base,
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: cx - 4.6 * s,
                    y: cy + 4.6 * s,
                },
                point2: D2D_POINT_2F {
                    x: cx - 4.0 * s,
                    y: cy - 1.4 * s,
                },
                point3: tip,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_err() {
                return;
            }
            if let Ok(fill_brush) = self.surface.dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: col.0,
                    g: col.1,
                    b: col.2,
                    a: col.3 * 0.20,
                },
                None,
            ) {
                self.surface.dc.FillGeometry(&geom, &fill_brush, None);
            }
            if let Ok(stroke_brush) = self.surface.dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: col.0,
                    g: col.1,
                    b: col.2,
                    a: col.3,
                },
                None,
            ) {
                self.surface
                    .dc
                    .DrawGeometry(&geom, &stroke_brush, sw, None);
            }
        }
        // Subtle inner flame core dot
        self.surface.fill_ellipse(
            cx,
            cy + 2.0 * s,
            1.2 * s,
            1.6 * s,
            (col.0, col.1, col.2, col.3 * 0.62),
        );
    }

    fn draw_phone_vector(
        &self,
        cx: f32,
        cy: f32,
        s: f32,
        sw: f32,
        col: (f32, f32, f32, f32),
    ) {
        unsafe {
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            // Minimal handset arc from top-left earpiece to bottom-right mouthpiece
            let p0 = D2D_POINT_2F {
                x: cx - 3.6 * s,
                y: cy - 4.4 * s,
            };
            let p_end = D2D_POINT_2F {
                x: cx + 4.4 * s,
                y: cy + 3.6 * s,
            };
            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: cx - 5.2 * s,
                    y: cy + 0.8 * s,
                },
                point2: D2D_POINT_2F {
                    x: cx - 0.8 * s,
                    y: cy + 5.2 * s,
                },
                point3: p_end,
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_err() {
                return;
            }
            if let Ok(brush) = self.surface.dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: col.0,
                    g: col.1,
                    b: col.2,
                    a: col.3,
                },
                None,
            ) {
                self.surface
                    .dc
                    .DrawGeometry(&geom, &brush, (sw * 1.15).max(1.2), None);
            }
        }
        // Earpiece & mouthpiece caps
        self.surface.draw_line(
            cx - 3.8 * s,
            cy - 4.5 * s,
            cx - 1.5 * s,
            cy - 2.2 * s,
            (sw * 1.15).max(1.2),
            col,
        );
        self.surface.draw_line(
            cx + 2.2 * s,
            cy + 1.5 * s,
            cx + 4.5 * s,
            cy + 3.8 * s,
            (sw * 1.15).max(1.2),
            col,
        );
    }

    pub(super) fn draw_minus_icon(&self, cx: f32, cy: f32, half: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - half, cy, cx + half, cy, 1.5, col);
    }

    pub(super) fn draw_stop_square_icon(
        &self,
        cx: f32,
        cy: f32,
        half: f32,
        col: (f32, f32, f32, f32),
    ) {
        self.surface.fill_rounded_rect(
            rect_f(cx - half, cy - half, half * 2.0, half * 2.0),
            1.8,
            col,
        );
    }

    pub(super) fn draw_ticker_header_right(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
    ) {
        if !self.ticker_ui.is_active() {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let status_lbl = match self.ticker_ui.remaining_secs_at(Instant::now()) {
            Some(secs) => format!("Active · {}", format_ticker_countdown(secs)),
            None => "Active · ∞".to_string(),
        };
        let pill_r = ticker_header_status_rect(x0, y0, w, &status_lbl);
        self.surface
            .fill_rounded_rect(pill_r, 12.0, (0.90, 0.92, 0.96, 0.14 * a));
        self.surface
            .stroke_rounded_rect(pill_r, 12.0, 0.85, (0.92, 0.94, 0.98, 0.30 * a));
        self.surface.fill_ellipse(
            pill_r.left + 10.0,
            (pill_r.top + pill_r.bottom) * 0.5,
            2.6,
            2.6,
            (0.95, 0.97, 1.0, 0.96 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            &status_lbl,
            &self.fmt_tiny,
            rect_f(
                pill_r.left + 17.0,
                pill_r.top,
                (pill_r.right - pill_r.left - 21.0).max(20.0),
                pill_r.bottom - pill_r.top,
            ),
            (0.95, 0.96, 0.99, 0.96 * a),
        );
    }

    /// Renders the custom procedural 5x7 ASCII DotMatrix string in luminous brushed platinum.
    fn draw_dot_matrix_text(
        &self,
        text: &str,
        start_x: f32,
        mid_y: f32,
        pitch: f32,
        alpha: f32,
        clip_x: (f32, f32),
    ) {
        let (clip_left, clip_right) = clip_x;
        let dot_r = (pitch * 0.36).clamp(0.55, 0.85);
        let halo_r = dot_r * 1.75;
        let top_y = mid_y - 3.0 * pitch;
        let core_col = (0.95, 0.96, 0.98, 0.96 * alpha);
        let halo_col = (0.86, 0.90, 0.96, 0.16 * alpha);

        for (ci, b) in text.bytes().enumerate() {
            let char_x = start_x + ci as f32 * 6.0 * pitch;
            if char_x + 5.0 * pitch < clip_left - 2.0 || char_x > clip_right + 2.0 {
                continue;
            }
            let glyph_idx = (b.saturating_sub(0x20) as usize).min(FONT_5X7.len() - 1);
            let rows = FONT_5X7[glyph_idx];
            for (ry, &mask) in rows.iter().enumerate() {
                if mask == 0 {
                    continue;
                }
                let py = top_y + ry as f32 * pitch;
                for col in 0..5 {
                    if (mask & (1 << (4 - col))) != 0 {
                        let px = char_x + col as f32 * pitch;
                        self.surface.fill_ellipse(px, py, halo_r, halo_r, halo_col);
                        self.surface.fill_ellipse(px, py, dot_r, dot_r, core_col);
                    }
                }
            }
        }
    }

    /// Shared renderer used by BOTH the live collapsed Idle Pill and the Ticker Editor miniature preview.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_ticker_pill_contents(
        &mut self,
        cfg: &AppConfig,
        pill_r: D2D_RECT_F,
        text: &str,
        font: TickerFont,
        motion: TickerMotion,
        icon: TickerIcon,
        accent: TickerAccent,
        countdown: Option<&str>,
        offset_dip: f32,
        muted: bool,
        hovered: bool,
        show_stop_btn: bool,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let w = pill_r.right - pill_r.left;
        let h = pill_r.bottom - pill_r.top;
        if w <= 20.0 || h <= 6.0 {
            return;
        }
        let radius = h * 0.5;
        let mid_y = pill_r.top + h * 0.5;
        let tok = ticker_accent_tokens(accent);

        // Subtle glass mood accent top-rim sheen
        let sheen_inset = (radius * 0.72).min(w * 0.3);
        self.surface.draw_line(
            pill_r.left + sheen_inset,
            pill_r.top + 0.9,
            pill_r.right - sheen_inset,
            pill_r.top + 0.9,
            0.95,
            (
                tok.rim_glow_rgba.0,
                tok.rim_glow_rgba.1,
                tok.rim_glow_rgba.2,
                tok.rim_glow_rgba.3 * a,
            ),
        );

        if hovered {
            self.surface.stroke_rounded_rect(
                rect_f(pill_r.left + 0.75, pill_r.top + 0.75, w - 1.5, h - 1.5),
                (radius - 0.75).max(0.0),
                1.0,
                (
                    tok.stroke_rgb.0,
                    tok.stroke_rgb.1,
                    tok.stroke_rgb.2,
                    0.26 * a,
                ),
            );
        }

        // Left frosted 20x20 circular badge tinted by accent holding the Direct2D vector icon
        // (completely omitted when icon == TickerIcon::None)
        if let Some(badge_r) = ticker_pill_badge_rect(pill_r, icon) {
            let bcx = (badge_r.left + badge_r.right) * 0.5;
            let bcy = (badge_r.top + badge_r.bottom) * 0.5;
            let br = (badge_r.right - badge_r.left) * 0.5;
            self.surface.fill_ellipse(
                bcx,
                bcy,
                br,
                br,
                (
                    tok.badge_bg_rgba.0,
                    tok.badge_bg_rgba.1,
                    tok.badge_bg_rgba.2,
                    tok.badge_bg_rgba.3 * a,
                ),
            );
            self.surface.stroke_ellipse(
                bcx,
                bcy,
                (br - 0.4).max(1.0),
                (br - 0.4).max(1.0),
                0.8,
                (
                    tok.stroke_rgb.0,
                    tok.stroke_rgb.1,
                    tok.stroke_rgb.2,
                    0.34 * a,
                ),
            );
            let icon_a = if muted { 0.68 * a } else { 0.96 * a };
            self.draw_ticker_icon(
                icon,
                bcx,
                bcy,
                0.86,
                (tok.stroke_rgb.0, tok.stroke_rgb.1, tok.stroke_rgb.2, icon_a),
            );
        }

        // Optional icon-only circular 'x' Stop button on the collapsed live Idle Pill
        let mut right_edge = pill_r.right - 6.0;
        if show_stop_btn {
            let stop_r = ticker_idle_pill_stop_rect(pill_r);
            let stop_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, stop_r));
            let scx = (stop_r.left + stop_r.right) * 0.5;
            let scy = (stop_r.top + stop_r.bottom) * 0.5;
            self.surface.fill_ellipse(
                scx,
                scy,
                9.5,
                9.5,
                (1.0, 1.0, 1.0, if stop_hov { 0.18 } else { 0.08 } * a),
            );
            self.draw_close_x_icon(
                scx,
                scy,
                3.0,
                (0.92, 0.94, 0.98, if stop_hov { 1.0 } else { 0.78 } * a),
            );
            self.hits.push(HitBox {
                rect: stop_r,
                target: HitTarget::TickerStop,
            });
            right_edge = stop_r.left - 5.0;
        }

        // Optional right countdown chip
        let mut vp_right = if show_stop_btn {
            right_edge - 4.0
        } else {
            pill_r.right - 14.0
        };
        if let Some(cd) = countdown {
            let chip_w = (cd.len() as f32 * 6.2 + 14.0).clamp(44.0, 68.0);
            let chip_r = rect_f(right_edge - chip_w, pill_r.top + 5.0, chip_w, h - 10.0);
            self.surface.fill_rounded_rect(
                chip_r,
                (chip_r.bottom - chip_r.top) * 0.5,
                (1.0, 1.0, 1.0, 0.09 * a),
            );
            self.surface.stroke_rounded_rect(
                chip_r,
                (chip_r.bottom - chip_r.top) * 0.5,
                0.75,
                (1.0, 1.0, 1.0, 0.14 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                cd,
                &self.fmt_tiny_center,
                chip_r,
                (0.92, 0.94, 0.98, 0.94 * a),
            );
            vp_right = chip_r.left - 8.0;
        }

        let vp_left = ticker_pill_text_left(pill_r, icon);
        let vp_w = (vp_right - vp_left).max(20.0);
        let vp_r = rect_f(vp_left, pill_r.top + 2.0, vp_w, h - 4.0);
        let text_a = if muted { 0.56 * a } else { 0.96 * a };
        let text_col = (0.96, 0.97, 0.99, text_a);

        let clipped = self.surface.push_rounded_clip(vp_r, 4.0);
        let use_dot_matrix = font == TickerFont::DotMatrix && is_dot_matrix_supported(text);

        match motion {
            TickerMotion::Static => {
                if use_dot_matrix {
                    let pitch = 1.85;
                    let tw = dot_matrix_text_width(text, pitch);
                    let sx = if tw <= vp_w {
                        vp_left + (vp_w - tw) * 0.5
                    } else {
                        vp_left + 2.0
                    };
                    self.draw_dot_matrix_text(text, sx, mid_y, pitch, text_a, (vp_left, vp_right));
                } else {
                    let fmt = self.ticker_fonts.format_for(font, true);
                    self.surface.draw_text_themed(cfg, text, fmt, vp_r, text_col);
                }
            }
            TickerMotion::Marquee => {
                let text_w = self
                    .ticker_ui
                    .cached_text_width(&self.ticker_fonts, text, font)
                    .max(24.0);
                let cycle = text_w.max(vp_w * 0.55) + TICKER_MARQUEE_GAP_DIP;
                let shift = offset_dip.rem_euclid(cycle);
                let x1 = vp_left + 8.0 - shift;
                let x2 = x1 + cycle;

                if use_dot_matrix {
                    let pitch = 1.85;
                    self.draw_dot_matrix_text(text, x1, mid_y, pitch, text_a, (vp_left, vp_right));
                    self.draw_dot_matrix_text(text, x2, mid_y, pitch, text_a, (vp_left, vp_right));
                } else {
                    let fmt = self.ticker_fonts.format_for(font, false);
                    let draw_w = (text_w + 32.0).max(vp_w);
                    self.surface.draw_text_themed(
                        cfg,
                        text,
                        fmt,
                        rect_f(x1, vp_r.top, draw_w, vp_r.bottom - vp_r.top),
                        text_col,
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        text,
                        fmt,
                        rect_f(x2, vp_r.top, draw_w, vp_r.bottom - vp_r.top),
                        text_col,
                    );
                }
            }
        }

        if clipped {
            self.surface.pop_rounded_clip();
        }
    }

    pub(super) fn draw_ticker_idle_pill(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        alpha: f32,
    ) {
        let Some(text) = self.ticker_ui.active_text.clone() else {
            return;
        };
        let countdown_str = self
            .ticker_ui
            .remaining_secs_at(Instant::now())
            .map(format_ticker_countdown);
        let font = self.ticker_ui.font;
        let motion = self.ticker_ui.motion;
        let icon = self.ticker_ui.icon;
        let accent = self.ticker_ui.accent;
        let offset = self.ticker_ui.marquee_offset_dip;
        let hovered = self.mouse_pos.is_some();
        self.draw_ticker_pill_contents(
            cfg,
            rect_f(x0, y0, w, h),
            &text,
            font,
            motion,
            icon,
            accent,
            countdown_str.as_deref(),
            offset,
            false,
            hovered,
            true,
            alpha,
        );
    }

    pub(super) fn draw_expanded_ticker(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let is_active = self.ticker_ui.is_active();
        let layout = ticker_layout(x0, content_y, w, is_active);
        let active_icon = self.ticker_ui.icon;
        let active_accent = self.ticker_ui.accent;
        let accent_tok = ticker_accent_tokens(active_accent);

        // 1. Top Card — Live Miniature Idle Pill Preview
        self.draw_glass_plate(layout.preview_well_r, 14.0, a, 0.24);
        self.surface.draw_text_themed(
            cfg,
            "LIVE PREVIEW",
            &self.fmt_tiny,
            layout.preview_label_r,
            (0.62, 0.66, 0.74, 0.76 * a),
        );
        if layout.preview_caption_r.right - layout.preview_caption_r.left > 24.0 {
            self.surface.draw_text_themed(
                cfg,
                "Pins a status banner & countdown on the top pill",
                &self.fmt_tiny_right,
                layout.preview_caption_r,
                (0.56, 0.60, 0.68, 0.76 * a),
            );
        }
        let pill_r = layout.preview_pill_r;
        let pill_rad = (pill_r.bottom - pill_r.top) * 0.5;
        self.surface.fill_rounded_rect(
            pill_r,
            pill_rad,
            if cfg.is_liquid_glass() {
                (0.07, 0.08, 0.10, 0.76 * a)
            } else {
                (0.055, 0.058, 0.066, 0.94 * a)
            },
        );
        self.surface
            .stroke_rounded_rect(pill_r, pill_rad, 0.95, (1.0, 1.0, 1.0, 0.16 * a));
        let (prev_text, prev_muted) = self.ticker_ui.preview_text();
        let prev_text_owned = prev_text.to_string();
        let prev_cd = if self.ticker_ui.untimed {
            None
        } else if let Some(secs) = self.ticker_ui.remaining_secs_at(Instant::now()) {
            Some(format_ticker_countdown(secs))
        } else {
            Some(format_ticker_countdown(
                u64::from(self.ticker_ui.duration_mins) * 60,
            ))
        };
        let preview_motion = if is_active {
            self.ticker_ui.motion
        } else {
            TickerMotion::Static
        };
        let font = self.ticker_ui.font;
        let offset = self.ticker_ui.marquee_offset_dip;
        self.draw_ticker_pill_contents(
            cfg,
            pill_r,
            &prev_text_owned,
            font,
            preview_motion,
            active_icon,
            active_accent,
            prev_cd.as_deref(),
            offset,
            prev_muted,
            false,
            false,
            a,
        );

        // 2. Middle Card — Message Input Box + 4 Icon-Paired Quick Preset Chips
        self.draw_glass_plate(layout.input_card_r, 14.0, a, 0.28);
        let ib = layout.input_box_r;
        let ib_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, ib));
        let focused = self.ticker_ui.input_focused;
        self.surface.fill_rounded_rect(
            ib,
            10.0,
            (14.0 / 255.0, 15.0 / 255.0, 20.0 / 255.0, if focused { 0.88 } else { 0.68 } * a),
        );
        self.surface.stroke_rounded_rect(
            ib,
            10.0,
            if focused { 1.15 } else { 0.85 },
            (
                0.90,
                0.92,
                0.98,
                if focused {
                    0.46
                } else if ib_hov {
                    0.22
                } else {
                    0.10
                } * a,
            ),
        );

        let has_draft = !self.ticker_ui.draft_text.is_empty();
        let text_right = if has_draft {
            layout.input_clear_r.left - 6.0
        } else {
            ib.right - 12.0
        };
        let display_str = if has_draft {
            if focused && self.ticker_ui.caret_on {
                format!("{}|", self.ticker_ui.draft_text)
            } else {
                self.ticker_ui.draft_text.clone()
            }
        } else if focused && self.ticker_ui.caret_on {
            "|".to_string()
        } else {
            "Pin a status or reminder on the top pill (up to 80 chars)...".to_string()
        };
        self.surface.draw_text_themed(
            cfg,
            &display_str,
            &self.fmt_title,
            rect_f(
                ib.left + 12.0,
                ib.top,
                (text_right - (ib.left + 12.0)).max(40.0),
                ib.bottom - ib.top,
            ),
            if has_draft || focused {
                (0.96, 0.97, 0.99, 0.98 * a)
            } else {
                (0.58, 0.62, 0.70, 0.84 * a)
            },
        );

        let focus_hit_r = if has_draft {
            rect_f(
                ib.left,
                ib.top,
                (layout.input_clear_r.left - 2.0 - ib.left).max(40.0),
                ib.bottom - ib.top,
            )
        } else {
            ib
        };
        self.hits.push(HitBox {
            rect: focus_hit_r,
            target: HitTarget::External(IslandAction::TickerInputFocusChanged(true)),
        });

        if has_draft {
            let clr = layout.input_clear_r;
            let clr_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, clr));
            let ccx = (clr.left + clr.right) * 0.5;
            let ccy = (clr.top + clr.bottom) * 0.5;
            self.surface.fill_ellipse(
                ccx,
                ccy,
                10.0,
                10.0,
                (1.0, 1.0, 1.0, if clr_hov { 0.16 } else { 0.08 } * a),
            );
            self.draw_close_x_icon(
                ccx,
                ccy,
                3.2,
                (0.90, 0.92, 0.96, if clr_hov { 1.0 } else { 0.78 } * a),
            );
            self.hits.push(HitBox {
                rect: clr,
                target: HitTarget::TickerClearDraft,
            });
        }

        // 4 One-Click Icon-Paired Preset Chips
        for (i, &(preset, preset_icon)) in TICKER_PRESETS.iter().enumerate() {
            let r = layout.preset_btns[i];
            let active = self.ticker_ui.draft_text.eq_ignore_ascii_case(preset)
                && active_icon == preset_icon;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            self.surface.fill_rounded_rect(
                r,
                10.0,
                if active {
                    (38.0 / 255.0, 40.0 / 255.0, 48.0 / 255.0, 0.90 * a)
                } else {
                    (1.0, 1.0, 1.0, if hov { 0.13 } else { 0.06 } * a)
                },
            );
            self.surface.stroke_rounded_rect(
                r,
                10.0,
                0.85,
                if active {
                    (
                        accent_tok.stroke_rgb.0,
                        accent_tok.stroke_rgb.1,
                        accent_tok.stroke_rgb.2,
                        0.42 * a,
                    )
                } else {
                    (1.0, 1.0, 1.0, if hov { 0.20 } else { 0.10 } * a)
                },
            );
            let rw = r.right - r.left;
            let mid_y = (r.top + r.bottom) * 0.5;
            let ic_col = if active {
                (
                    accent_tok.stroke_rgb.0,
                    accent_tok.stroke_rgb.1,
                    accent_tok.stroke_rgb.2,
                    0.98 * a,
                )
            } else {
                (0.86, 0.89, 0.95, if hov { 0.98 } else { 0.82 } * a)
            };
            if rw >= 74.0 {
                let text_est = preset.len() as f32 * 5.6;
                let group_w = (16.0 + text_est).min(rw - 12.0);
                let gx = r.left + (rw - group_w) * 0.5;
                self.draw_ticker_icon(preset_icon, gx + 5.5, mid_y, 0.82, ic_col);
                self.surface.draw_text_themed(
                    cfg,
                    preset,
                    &self.fmt_tiny,
                    rect_f(gx + 15.0, r.top, (r.right - (gx + 15.0) - 4.0).max(20.0), r.bottom - r.top),
                    (0.92, 0.94, 0.98, if active || hov { 0.98 } else { 0.86 } * a),
                );
            } else {
                self.draw_ticker_icon(preset_icon, (r.left + r.right) * 0.5, mid_y, 0.82, ic_col);
            }
            self.hits.push(HitBox {
                rect: r,
                target: HitTarget::TickerApplyPreset(preset, preset_icon),
            });
        }

        // 3. Row 1 — Icon Picker (10 icon-only circular pills) & Mood Swatches (5 tinted circles)
        self.surface.draw_text_themed(
            cfg,
            "Icon",
            &self.fmt_sub,
            layout.icon_lbl_r,
            (0.74, 0.78, 0.86, 0.90 * a),
        );
        for (i, &icon) in TickerIcon::ALL.iter().enumerate() {
            let r = layout.icon_btns[i];
            let active = active_icon == icon;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            let rad = (r.right - r.left) * 0.5;
            let fill = if active {
                (
                    accent_tok.badge_bg_rgba.0,
                    accent_tok.badge_bg_rgba.1,
                    accent_tok.badge_bg_rgba.2,
                    (accent_tok.badge_bg_rgba.3 + 0.08).min(0.32) * a,
                )
            } else {
                (
                    22.0 / 255.0,
                    24.0 / 255.0,
                    30.0 / 255.0,
                    if hov { 0.64 } else { 0.42 } * a,
                )
            };
            self.surface.fill_ellipse(cx, cy, rad, rad, fill);
            self.surface.stroke_ellipse(
                cx,
                cy,
                (rad - 0.5).max(1.0),
                (rad - 0.5).max(1.0),
                if active { 1.1 } else { 0.85 },
                if active {
                    (
                        accent_tok.stroke_rgb.0,
                        accent_tok.stroke_rgb.1,
                        accent_tok.stroke_rgb.2,
                        0.68 * a,
                    )
                } else {
                    (1.0, 1.0, 1.0, if hov { 0.24 } else { 0.10 } * a)
                },
            );
            let ic_scale = (rad / 13.0).clamp(0.55, 0.92);
            let ic_col = if active {
                (
                    accent_tok.stroke_rgb.0,
                    accent_tok.stroke_rgb.1,
                    accent_tok.stroke_rgb.2,
                    0.98 * a,
                )
            } else if icon == TickerIcon::None {
                (0.68, 0.72, 0.80, if hov { 0.94 } else { 0.66 } * a)
            } else {
                (0.86, 0.89, 0.95, if hov { 0.98 } else { 0.82 } * a)
            };
            self.draw_ticker_icon(icon, cx, cy, ic_scale, ic_col);
            self.hits.push(HitBox {
                rect: r,
                target: HitTarget::TickerIcon(icon),
            });
        }

        self.surface.draw_text_themed(
            cfg,
            "Mood",
            &self.fmt_sub_right,
            layout.mood_lbl_r,
            (0.74, 0.78, 0.86, 0.90 * a),
        );
        for (i, &accent) in TickerAccent::ALL.iter().enumerate() {
            let r = layout.mood_btns[i];
            let active = active_accent == accent;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            let tok = ticker_accent_tokens(accent);
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            let rad = (r.right - r.left) * 0.5;
            if active {
                self.surface.stroke_ellipse(
                    cx,
                    cy,
                    rad + 1.4,
                    rad + 1.4,
                    1.3,
                    (0.94, 0.95, 0.98, 0.92 * a),
                );
            } else if hov {
                self.surface.stroke_ellipse(
                    cx,
                    cy,
                    rad + 0.8,
                    rad + 0.8,
                    1.0,
                    (1.0, 1.0, 1.0, 0.34 * a),
                );
            }
            self.surface.fill_ellipse(
                cx,
                cy,
                (rad - 1.6).max(3.0),
                (rad - 1.6).max(3.0),
                (
                    tok.stroke_rgb.0,
                    tok.stroke_rgb.1,
                    tok.stroke_rgb.2,
                    if active || hov { 0.96 } else { 0.78 } * a,
                ),
            );
            self.hits.push(HitBox {
                rect: r,
                target: HitTarget::TickerAccent(accent),
            });
        }

        // 4. Row 2 — Font & Motion controls
        self.surface.draw_text_themed(
            cfg,
            "Font",
            &self.fmt_sub,
            layout.font_lbl_r,
            (0.74, 0.78, 0.86, 0.90 * a),
        );
        for (i, &font) in TickerFont::ALL.iter().enumerate() {
            let r = layout.font_btns[i];
            let active = self.ticker_ui.font == font;
            self.draw_ticker_segment_btn(
                cfg,
                r,
                font.label(),
                active,
                true,
                a,
                HitTarget::External(IslandAction::SetTickerFont(font)),
            );
        }

        self.surface.draw_text_themed(
            cfg,
            "Motion",
            &self.fmt_sub_right,
            layout.motion_lbl_r,
            (0.74, 0.78, 0.86, 0.90 * a),
        );
        for (i, &motion) in TickerMotion::ALL.iter().enumerate() {
            let r = layout.motion_btns[i];
            let active = self.ticker_ui.motion == motion;
            self.draw_ticker_segment_btn(
                cfg,
                r,
                motion.label(),
                active,
                true,
                a,
                HitTarget::External(IslandAction::SetTickerMotion(motion)),
            );
        }

        // 4. Row 2 — Timer Presets + (- / +) Steppers + Show / Stop Actions
        self.surface.draw_text_themed(
            cfg,
            "Timer",
            &self.fmt_sub,
            layout.timer_lbl_r,
            (0.74, 0.78, 0.86, 0.90 * a),
        );
        for (i, &preset_opt) in TICKER_TIMER_PRESETS.iter().enumerate() {
            let r = layout.timer_btns[i];
            let (lbl, active) = match preset_opt {
                Some(5) => ("5m", !self.ticker_ui.untimed && self.ticker_ui.duration_mins == 5),
                Some(15) => ("15m", !self.ticker_ui.untimed && self.ticker_ui.duration_mins == 15),
                Some(30) => ("30m", !self.ticker_ui.untimed && self.ticker_ui.duration_mins == 30),
                Some(60) => ("1h", !self.ticker_ui.untimed && self.ticker_ui.duration_mins == 60),
                Some(_) => ("", false),
                None => ("∞", self.ticker_ui.untimed),
            };
            self.draw_ticker_segment_btn(
                cfg,
                r,
                lbl,
                active,
                true,
                a,
                HitTarget::TickerSetTimerPreset(preset_opt),
            );
        }

        // Fine duration steppers (- / val / +) — omitted automatically on narrow spring widths
        if layout.show_steppers {
            let timed = !self.ticker_ui.untimed;
            let minus_en = timed && self.ticker_ui.duration_mins > 1;
            let plus_en = timed && self.ticker_ui.duration_mins < 240;

            let mr = layout.step_minus_r;
            let m_hov = minus_en
                && self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, mr));
            self.surface.draw_glass_button_capsule(
                cfg,
                mr,
                9.0,
                GlassButtonStyle::DarkGlass,
                if m_hov { 1.0 } else { 0.0 },
                0.0,
                if minus_en { a } else { 0.38 * a },
            );
            self.draw_minus_icon(
                (mr.left + mr.right) * 0.5,
                (mr.top + mr.bottom) * 0.5,
                4.2,
                (0.92, 0.94, 0.98, if minus_en { 0.94 } else { 0.40 } * a),
            );
            if minus_en {
                self.hits.push(HitBox {
                    rect: mr,
                    target: HitTarget::TickerStepMins(-1),
                });
            }

            let vr = layout.step_val_r;
            self.surface.fill_rounded_rect(
                vr,
                8.0,
                (22.0 / 255.0, 24.0 / 255.0, 30.0 / 255.0, if timed { 0.65 } else { 0.35 } * a),
            );
            self.surface
                .stroke_rounded_rect(vr, 8.0, 0.8, (1.0, 1.0, 1.0, 0.09 * a));
            let val_str = if self.ticker_ui.untimed {
                "∞".to_string()
            } else {
                format!("{}m", self.ticker_ui.duration_mins)
            };
            self.surface.draw_text_themed(
                cfg,
                &val_str,
                &self.fmt_tiny_center,
                vr,
                (0.94, 0.95, 0.98, if timed { 0.96 } else { 0.58 } * a),
            );

            let pr = layout.step_plus_r;
            let p_hov = plus_en
                && self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, pr));
            self.surface.draw_glass_button_capsule(
                cfg,
                pr,
                9.0,
                GlassButtonStyle::DarkGlass,
                if p_hov { 1.0 } else { 0.0 },
                0.0,
                if plus_en { a } else { 0.38 * a },
            );
            self.draw_plus_icon(
                (pr.left + pr.right) * 0.5,
                (pr.top + pr.bottom) * 0.5,
                4.2,
                (0.92, 0.94, 0.98, if plus_en { 0.94 } else { 0.40 } * a),
            );
            if plus_en {
                self.hits.push(HitBox {
                    rect: pr,
                    target: HitTarget::TickerStepMins(1),
                });
            }
        }

        // Icon-only Stop button when active
        if is_active {
            let sr = layout.stop_btn_r;
            let s_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, sr));
            self.surface.draw_glass_button_capsule(
                cfg,
                sr,
                11.0,
                GlassButtonStyle::DarkGlass,
                if s_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.draw_stop_square_icon(
                (sr.left + sr.right) * 0.5,
                (sr.top + sr.bottom) * 0.5,
                4.4,
                (0.90, 0.92, 0.96, if s_hov { 1.0 } else { 0.88 } * a),
            );
            self.hits.push(HitBox {
                rect: sr,
                target: HitTarget::TickerStop,
            });
        }

        // Primary brushed-platinum Show button
        let can_show = !self.ticker_ui.draft_text.trim().is_empty() || is_active;
        let shr = layout.show_btn_r;
        let sh_hov = can_show
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, shr));
        self.surface.draw_glass_button_capsule(
            cfg,
            shr,
            11.0,
            if can_show {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if sh_hov { 1.0 } else { 0.0 },
            0.0,
            if can_show { a } else { 0.44 * a },
        );
        self.surface.draw_text(
            "Show",
            &self.fmt_center,
            shr,
            if can_show {
                (0.08, 0.09, 0.12, 0.98 * a)
            } else {
                (0.76, 0.80, 0.86, 0.62 * a)
            },
        );
        if can_show {
            self.hits.push(HitBox {
                rect: shr,
                target: HitTarget::TickerShow,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_ticker_segment_btn(
        &mut self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        label: &str,
        active: bool,
        enabled: bool,
        a: f32,
        target: HitTarget,
    ) {
        let hov = enabled
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, rect));
        let eff_a = if enabled { a } else { 0.42 * a };
        if active && enabled {
            self.surface.draw_glass_button_capsule(
                cfg,
                rect,
                9.0,
                GlassButtonStyle::LightGlass,
                if hov { 0.6 } else { 0.0 },
                0.0,
                eff_a,
            );
            self.surface.draw_text(
                label,
                &self.fmt_tiny_center,
                rect,
                (0.08, 0.09, 0.12, 0.98 * eff_a),
            );
        } else {
            self.surface.fill_rounded_rect(
                rect,
                9.0,
                (
                    22.0 / 255.0,
                    24.0 / 255.0,
                    30.0 / 255.0,
                    if hov { 0.58 } else { 0.40 } * eff_a,
                ),
            );
            self.surface.stroke_rounded_rect(
                rect,
                9.0,
                0.85,
                (1.0, 1.0, 1.0, if hov { 0.20 } else { 0.09 } * eff_a),
            );
            self.surface.draw_text_themed(
                cfg,
                label,
                &self.fmt_tiny_center,
                rect,
                (0.86, 0.89, 0.95, if hov { 1.0 } else { 0.86 } * eff_a),
            );
        }
        if enabled {
            self.hits.push(HitBox { rect, target });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::{
        resolve_island_click, CONTENT_TOP_OFFSET, DETAIL_W, ISLAND_HOST_H, ISLAND_HOST_W,
        TOP_MARGIN,
    };

    #[test]
    fn ticker_editor_layout_bounds_and_controls_hit_test_cleanly() {
        for width in [0.0f32, 78.0, 308.0, 340.0, 480.0, DETAIL_W] {
            for active in [false, true] {
                let x0 = (ISLAND_HOST_W as f32 - width) * 0.5;
                let y0 = TOP_MARGIN;
                let content_y = y0 + CONTENT_TOP_OFFSET;
                let pill_bottom = y0 + TICKER_EXPANDED_H;
                assert!(pill_bottom <= ISLAND_HOST_H as f32);

                let l = ticker_layout(x0, content_y, width, active);
                assert!(l.preview_pill_r.left.is_finite() && l.preview_pill_r.right.is_finite());
                assert!(l.preview_pill_r.left >= l.preview_well_r.left);
                assert!(l.preview_pill_r.right <= l.preview_well_r.right);
                assert!(l.input_card_r.top > l.preview_well_r.bottom);
                assert!(l.icon_btns[0].top > l.input_card_r.bottom);
                for pair in l.icon_btns.windows(2) {
                    assert!(pair[0].right < pair[1].left);
                }
                assert!(l.icon_btns[9].right < l.mood_lbl_r.left);
                for pair in l.mood_btns.windows(2) {
                    assert!(pair[0].right < pair[1].left);
                }
                assert!(l.font_btns[0].top > l.icon_btns[0].bottom);
                assert!(l.font_btns[3].right < l.motion_lbl_r.left);
                assert!(l.motion_btns[0].right < l.motion_btns[1].left);
                let actions_left = if active {
                    l.stop_btn_r.left
                } else {
                    l.show_btn_r.left
                };
                if l.show_steppers {
                    assert!(l.timer_btns[4].right < l.step_minus_r.left);
                    assert!(l.step_minus_r.right < l.step_val_r.left);
                    assert!(l.step_val_r.right < l.step_plus_r.left);
                    assert!(l.step_plus_r.right < actions_left);
                } else {
                    assert!(l.timer_btns[4].right < actions_left);
                }
                if active {
                    assert!(l.stop_btn_r.right < l.show_btn_r.left);
                }
                assert!(l.show_btn_r.bottom <= pill_bottom - 6.0);
            }
        }

        // Hit-test all 10 TickerIcons, 5 TickerAccents, Presets, Font, Motion, Timer Presets, and Steppers at DETAIL_W
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let l = ticker_layout(x0, content_y, DETAIL_W, true);
        let pill = rect_f(x0, y0, DETAIL_W, TICKER_EXPANDED_H);
        let mut hits = Vec::new();
        for (i, &(preset, p_icon)) in TICKER_PRESETS.iter().enumerate() {
            hits.push(HitBox {
                rect: l.preset_btns[i],
                target: HitTarget::TickerApplyPreset(preset, p_icon),
            });
        }
        for (i, &icon) in TickerIcon::ALL.iter().enumerate() {
            hits.push(HitBox {
                rect: l.icon_btns[i],
                target: HitTarget::TickerIcon(icon),
            });
        }
        for (i, &accent) in TickerAccent::ALL.iter().enumerate() {
            hits.push(HitBox {
                rect: l.mood_btns[i],
                target: HitTarget::TickerAccent(accent),
            });
        }
        for (i, &f) in TickerFont::ALL.iter().enumerate() {
            hits.push(HitBox {
                rect: l.font_btns[i],
                target: HitTarget::External(IslandAction::SetTickerFont(f)),
            });
        }
        for (i, &m) in TickerMotion::ALL.iter().enumerate() {
            hits.push(HitBox {
                rect: l.motion_btns[i],
                target: HitTarget::External(IslandAction::SetTickerMotion(m)),
            });
        }
        for (i, &tp) in TICKER_TIMER_PRESETS.iter().enumerate() {
            hits.push(HitBox {
                rect: l.timer_btns[i],
                target: HitTarget::TickerSetTimerPreset(tp),
            });
        }
        hits.push(HitBox {
            rect: l.step_minus_r,
            target: HitTarget::TickerStepMins(-1),
        });
        hits.push(HitBox {
            rect: l.step_plus_r,
            target: HitTarget::TickerStepMins(1),
        });

        // Every one of the 10 TickerIcons hit-tests cleanly
        for (i, &expected_icon) in TickerIcon::ALL.iter().enumerate() {
            let r = l.icon_btns[i];
            assert!(matches!(
                resolve_island_click(
                    (r.left + r.right) * 0.5,
                    (r.top + r.bottom) * 0.5,
                    true,
                    false,
                    false,
                    pill,
                    &hits
                ),
                Some(HitTarget::TickerIcon(ic)) if ic == expected_icon
            ));
        }

        // Every one of the 5 TickerAccents hit-tests cleanly
        for (i, &expected_accent) in TickerAccent::ALL.iter().enumerate() {
            let r = l.mood_btns[i];
            assert!(matches!(
                resolve_island_click(
                    (r.left + r.right) * 0.5,
                    (r.top + r.bottom) * 0.5,
                    true,
                    false,
                    false,
                    pill,
                    &hits
                ),
                Some(HitTarget::TickerAccent(ac)) if ac == expected_accent
            ));
        }

        // Preset-to-icon pairing check
        let expected_pairs = [
            ("Focus mode", TickerIcon::Target),
            ("On a call", TickerIcon::Phone),
            ("Back in 5", TickerIcon::Coffee),
            ("Deep work", TickerIcon::Flame),
        ];
        for (i, &(exp_text, exp_icon)) in expected_pairs.iter().enumerate() {
            let r = l.preset_btns[i];
            assert!(matches!(
                resolve_island_click(
                    (r.left + r.right) * 0.5,
                    (r.top + r.bottom) * 0.5,
                    true,
                    false,
                    false,
                    pill,
                    &hits
                ),
                Some(HitTarget::TickerApplyPreset(txt, ic)) if txt == exp_text && ic == exp_icon
            ));
        }

        let dot_r = l.font_btns[3];
        assert!(matches!(
            resolve_island_click(
                (dot_r.left + dot_r.right) * 0.5,
                (dot_r.top + dot_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::External(IslandAction::SetTickerFont(
                TickerFont::DotMatrix
            )))
        ));

        let stat_r = l.motion_btns[1];
        assert!(matches!(
            resolve_island_click(
                (stat_r.left + stat_r.right) * 0.5,
                (stat_r.top + stat_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::External(IslandAction::SetTickerMotion(
                TickerMotion::Static
            )))
        ));

        let inf_r = l.timer_btns[4];
        assert!(matches!(
            resolve_island_click(
                (inf_r.left + inf_r.right) * 0.5,
                (inf_r.top + inf_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::TickerSetTimerPreset(None))
        ));

        let plus_r = l.step_plus_r;
        assert!(matches!(
            resolve_island_click(
                (plus_r.left + plus_r.right) * 0.5,
                (plus_r.top + plus_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::TickerStepMins(1))
        ));
    }

    #[test]
    fn ticker_icon_none_omits_pill_badge_and_shifts_viewport_left() {
        let pill = rect_f(180.0, TOP_MARGIN, 320.0, IDLE_PILL_H);
        assert!(ticker_pill_badge_rect(pill, TickerIcon::None).is_none());
        let badge = ticker_pill_badge_rect(pill, TickerIcon::Target).expect("badge rect");
        assert!((badge.right - badge.left - 20.0).abs() < 0.01);
        assert!((badge.bottom - badge.top - 20.0).abs() < 0.01);

        let left_none = ticker_pill_text_left(pill, TickerIcon::None);
        let left_icon = ticker_pill_text_left(pill, TickerIcon::Target);
        assert!(left_none < left_icon);
        assert_eq!(left_none, pill.left + 14.0);
    }

    #[test]
    fn ticker_countdown_formatting_auto_expiry_and_idle_animation_gating() {
        assert_eq!(format_ticker_countdown(0), "00:00");
        assert_eq!(format_ticker_countdown(65), "01:05");
        assert_eq!(format_ticker_countdown(3661), "1:01:01");

        let t0 = Instant::now();
        let mut st = TickerUiState::new(
            TickerFont::CleanSans,
            TickerMotion::Marquee,
            TickerIcon::Target,
            TickerAccent::Platinum,
            1,
        );
        st.draft_text = "Deep work".into();
        assert!(st.start_at(t0));
        assert!(st.is_active());
        assert_eq!(st.remaining_secs_at(t0), Some(60));

        // Visible collapsed Marquee animates at 60Hz
        let (anim, redraw) = st.advance(
            0.016,
            t0 + Duration::from_millis(16),
            false,
            false,
            true,
            false,
            false,
        );
        assert!(anim && redraw);
        assert!(st.marquee_offset_dip > 0.0);

        // Hidden or effectively-invisible Marquee does NOT animate (preserves idle CPU/GPU)
        let prev_off = st.marquee_offset_dip;
        let (anim_h, _) = st.advance(
            0.016,
            t0 + Duration::from_millis(32),
            false,
            false,
            true,
            true,
            false,
        );
        assert!(!anim_h);
        let (anim_invis, _) = st.advance(
            0.016,
            t0 + Duration::from_millis(40),
            false,
            false,
            false,
            false,
            false,
        );
        assert!(!anim_invis);
        assert_eq!(st.marquee_offset_dip, prev_off);

        // Static mode does NOT animate; only triggers redraw when whole second ticks
        st.motion = TickerMotion::Static;
        let (anim_s1, redraw_s1) = st.advance(
            0.016,
            t0 + Duration::from_millis(50),
            false,
            false,
            true,
            false,
            false,
        );
        assert!(!anim_s1);
        assert!(!redraw_s1);
        let (anim_s2, redraw_s2) = st.advance(
            0.016,
            t0 + Duration::from_secs(2),
            false,
            false,
            true,
            false,
            false,
        );
        assert!(!anim_s2);
        assert!(redraw_s2);

        // Auto-expiry clears active ticker cleanly
        let (anim_exp, redraw_exp) = st.advance(
            0.016,
            t0 + Duration::from_secs(61),
            false,
            false,
            true,
            false,
            false,
        );
        assert!(!anim_exp);
        assert!(redraw_exp);
        assert!(!st.is_active());
        assert!(st.expires_at.is_none());
    }

    #[test]
    fn ticker_needs_animation_gates_inactive_static_hidden_and_suppressed_states() {
        // Inactive preview must NEVER sustain 60 Hz VSync
        assert!(!ticker_needs_animation(
            false,
            TickerMotion::Marquee,
            true,
            true,
            true,
            false,
            false
        ));
        // Static mode must NEVER sustain 60 Hz VSync
        assert!(!ticker_needs_animation(
            true,
            TickerMotion::Static,
            false,
            false,
            true,
            false,
            false
        ));
        // Fullscreen-suppressed / Top Dock (!effectively_visible) or hidden must NOT animate
        assert!(!ticker_needs_animation(
            true,
            TickerMotion::Marquee,
            false,
            false,
            false,
            false,
            false
        ));
        assert!(!ticker_needs_animation(
            true,
            TickerMotion::Marquee,
            false,
            false,
            true,
            true,
            false
        ));
        // Expanded on a different page must NOT animate
        assert!(!ticker_needs_animation(
            true,
            TickerMotion::Marquee,
            true,
            false,
            true,
            false,
            false
        ));
        // Active + Marquee + visible + unhidden + (collapsed or on Ticker page) DOES animate
        assert!(ticker_needs_animation(
            true,
            TickerMotion::Marquee,
            false,
            false,
            true,
            false,
            false
        ));
        assert!(ticker_needs_animation(
            true,
            TickerMotion::Marquee,
            true,
            true,
            true,
            false,
            false
        ));
    }

    #[test]
    fn ticker_escape_blurs_immediately_even_with_non_empty_draft() {
        let mut st = TickerUiState::new(
            TickerFont::CleanSans,
            TickerMotion::Marquee,
            TickerIcon::Target,
            TickerAccent::Platinum,
            15,
        );
        st.draft_text = "In a meeting".into();
        st.focus_input();
        assert!(st.input_focused);

        let (changed, submitted) = st.on_key_down(VK_ESCAPE, Instant::now());
        assert!(changed);
        assert!(!submitted);
        assert!(!st.input_focused);
        assert_eq!(st.draft_text, "In a meeting");
    }

    #[test]
    fn collapsed_ticker_idle_pill_stop_button_and_body_hit_test_cleanly() {
        let (w, h, y0) = ticker_idle_pill_target_size("Focus mode", true, false);
        let x0 = (ISLAND_HOST_W as f32 - w) * 0.5;
        let pill = rect_f(x0, y0, w, h);
        let stop_r = ticker_idle_pill_stop_rect(pill);
        assert!(stop_r.left > pill.left && stop_r.right < pill.right);
        assert!(stop_r.top > pill.top && stop_r.bottom < pill.bottom);

        let hits = vec![HitBox {
            rect: stop_r,
            target: HitTarget::TickerStop,
        }];

        // Clicking the 'x' Stop button immediately stops without expanding
        assert!(matches!(
            resolve_island_click(
                (stop_r.left + stop_r.right) * 0.5,
                (stop_r.top + stop_r.bottom) * 0.5,
                false,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::TickerStop)
        ));

        // Clicking the message body expands Ticker
        assert!(matches!(
            resolve_island_click(
                pill.left + 80.0,
                (pill.top + pill.bottom) * 0.5,
                false,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::External(IslandAction::ToggleExpand))
        ));
    }

    #[test]
    fn ticker_expanded_hitboxes_have_zero_overlap_at_308_dip_and_detail_width() {
        for width in [308.0f32, 340.0, DETAIL_W] {
            for active in [false, true] {
                let x0 = (ISLAND_HOST_W as f32 - width) * 0.5;
                let y0 = TOP_MARGIN;
                let content_y = y0 + CONTENT_TOP_OFFSET;
                let l = ticker_layout(x0, content_y, width, active);

                if width <= 308.0 {
                    assert!(!l.show_steppers, "steppers should omit cleanly at 308 DIP");
                }
                if width >= DETAIL_W {
                    assert!(l.show_steppers, "steppers should display at DETAIL_W");
                }

                let mut rects: Vec<(&str, D2D_RECT_F)> = Vec::new();
                // Input box (left of clear) + clear button
                let focus_r = rect_f(
                    l.input_box_r.left,
                    l.input_box_r.top,
                    (l.input_clear_r.left - 2.0 - l.input_box_r.left).max(40.0),
                    l.input_box_r.bottom - l.input_box_r.top,
                );
                rects.push(("input_focus", focus_r));
                rects.push(("input_clear", l.input_clear_r));
                for r in l.preset_btns {
                    rects.push(("preset", r));
                }
                for r in l.icon_btns {
                    rects.push(("icon", r));
                }
                for r in l.mood_btns {
                    rects.push(("mood", r));
                }
                for r in l.font_btns {
                    rects.push(("font", r));
                }
                for r in l.motion_btns {
                    rects.push(("motion", r));
                }
                for r in l.timer_btns {
                    rects.push(("timer", r));
                }
                if l.show_steppers {
                    rects.push(("step_minus", l.step_minus_r));
                    rects.push(("step_plus", l.step_plus_r));
                }
                if active {
                    rects.push(("stop", l.stop_btn_r));
                }
                rects.push(("show", l.show_btn_r));

                for (i, (na, a)) in rects.iter().enumerate() {
                    assert!(a.right > a.left && a.bottom > a.top, "{na} degenerate at {width}");
                    for (nb, b) in rects.iter().skip(i + 1) {
                        let overlaps = a.left < b.right
                            && a.right > b.left
                            && a.top < b.bottom
                            && a.bottom > b.top;
                        assert!(
                            !overlaps,
                            "hitbox overlap between {na} and {nb} at width={width}, active={active}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dot_matrix_supports_ascii_and_falls_back_on_non_ascii() {
        assert!(is_dot_matrix_supported("Focus mode 14:22!"));
        assert!(!is_dot_matrix_supported(""));
        assert!(!is_dot_matrix_supported("Focus — 25m"));
        assert!(!is_dot_matrix_supported("Café"));
        assert!(!is_dot_matrix_supported("会議中"));
        assert!(dot_matrix_text_width("ABC", 2.0) > 0.0);
        assert_eq!(dot_matrix_text_width("", 2.0), 0.0);
    }

    #[test]
    fn ticker_preview_caption_and_pill_have_clean_vertical_separation() {
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let pill_bottom = y0 + TICKER_EXPANDED_H;

        for width in [288.0, 360.0, 440.0, 560.0, DETAIL_W] {
            for active in [false, true] {
                let x0 = (ISLAND_HOST_W as f32 - width) * 0.5;
                let l = ticker_layout(x0, content_y, width, active);

                // Header label and helper caption sit cleanly inside preview_well_r with horizontal gap
                assert!(l.preview_label_r.left >= l.preview_well_r.left + 10.0);
                assert!(l.preview_label_r.top >= l.preview_well_r.top + 6.0);
                assert!(l.preview_caption_r.left >= l.preview_label_r.right + 6.0);
                assert!(l.preview_caption_r.right <= l.preview_well_r.right - 10.0);

                // Preview pill sits strictly below header & caption with comfortable vertical gap
                assert!(
                    l.preview_pill_r.top >= l.preview_label_r.bottom + 8.0,
                    "preview_pill_r overlaps LIVE PREVIEW label at width={width}"
                );
                assert!(
                    l.preview_pill_r.top >= l.preview_caption_r.bottom + 8.0,
                    "preview_pill_r overlaps helper caption at width={width}"
                );
                assert!(
                    l.preview_pill_r.bottom <= l.preview_well_r.bottom - 10.0,
                    "preview_pill_r clips bottom of preview_well_r at width={width}"
                );

                // Adjacent cards and bottom row remain well inside TICKER_EXPANDED_H
                assert!(l.input_card_r.top >= l.preview_well_r.bottom + 8.0);
                assert!(
                    l.show_btn_r.bottom <= pill_bottom - 14.0,
                    "bottom controls crowd pill bottom at width={width}: bottom={} vs pill_bottom={pill_bottom}",
                    l.show_btn_r.bottom
                );
            }
        }

        // At settled DETAIL_W, caption rect easily fits full helper explanation without clipping
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let settled = ticker_layout(x0, content_y, DETAIL_W, false);
        assert!(settled.preview_label_r.right - settled.preview_label_r.left >= 80.0);
        assert!(settled.preview_caption_r.right - settled.preview_caption_r.left >= 300.0);
    }
}
