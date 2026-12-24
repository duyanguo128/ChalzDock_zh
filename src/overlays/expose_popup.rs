use crate::config::AppConfig;
use crate::gfx::dcomp::{
    point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext, TextAlign, ThemeTokens,
};
use crate::gfx::spring::Spring;
use crate::overlays::preview_popup::PreviewWindowInfo;
use crate::shell::icons::RawIcon;
use windows::core::Interface;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};

pub const MAX_EXPOSE_CARDS: usize = 6;

const CARD_W: f32 = 320.0;
const CARD_H: f32 = 200.0;
const CARD_RADIUS: f32 = 10.0;
/// Strictly insets DWM `rcDestination` inside the card frame so the outer 3.0 DIP
/// Liquid Glass selection ring and 1.0 DIP specular rim are NEVER occluded by DWM.
const DWM_SLOT_INSET: f32 = 4.0;
const PILL_GAP: f32 = 10.0;
const PILL_H: f32 = 30.0;
const PILL_W: f32 = 280.0;
const CLOSE_BTN_SIZE: f32 = 22.0;
const CELL_H: f32 = CARD_H + PILL_GAP + PILL_H;
const COL_GAP: f32 = 24.0;
const ROW_GAP: f32 = 20.0;
const OUTER_PAD_X: f32 = 24.0;
const OUTER_PAD_TOP: f32 = 24.0;
const OUTER_PAD_BOTTOM: f32 = 22.0;
const OVERFLOW_GAP: f32 = 14.0;
const OVERFLOW_PILL_H: f32 = 28.0;
const OVERFLOW_PILL_W: f32 = 132.0;
const FAN_START_SCALE: f32 = 0.90;
const FAN_START_Y_LIFT: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExposeAction {
    FocusWindow(isize),
    CloseWindow(isize),
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExposeNavDir {
    Left,
    Right,
    Up,
    Down,
    Next,
    Prev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExposeHit {
    Card(usize),
    CloseButton(usize),
}

impl ExposeHit {
    fn card_index(self) -> usize {
        match self {
            Self::Card(i) | Self::CloseButton(i) => i,
        }
    }

    fn with_card_index(self, idx: usize) -> Self {
        match self {
            Self::Card(_) => Self::Card(idx),
            Self::CloseButton(_) => Self::CloseButton(idx),
        }
    }

    fn into_action(self, hwnd: HWND) -> ExposeAction {
        let raw = hwnd.0 as isize;
        match self {
            Self::Card(_) => ExposeAction::FocusWindow(raw),
            Self::CloseButton(_) => ExposeAction::CloseWindow(raw),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ExposeCardLayout {
    pub card_rect: D2D_RECT_F,
    pub dwm_slot: D2D_RECT_F,
    pub pill_rect: D2D_RECT_F,
    pub close_rect: D2D_RECT_F,
}

struct ExposeCardSlot {
    info: PreviewWindowInfo,
    thumb_handle: Option<isize>,
    thumb_registered: bool,
    last_rc_dest: Option<RECT>,
    last_opacity: Option<u8>,
    focus_t: f32,
    close_hover_t: f32,
}

struct ExposeTextFormats {
    pill_title: IDWriteTextFormat,
    muted: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    overflow: IDWriteTextFormat,
}

impl ExposeTextFormats {
    fn new(gfx: &GfxContext) -> windows::core::Result<Self> {
        Ok(Self {
            pill_title: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            muted: gfx.create_text_format(11.5, FontWeight::Normal, TextAlign::Center, false)?,
            badge: gfx.create_text_format(10.5, FontWeight::SemiBold, TextAlign::Center, false)?,
            overflow: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }
}

pub struct ExposePopup {
    app_id: Option<String>,
    app_name: String,
    app_icon_raw: Option<RawIcon>,
    app_icon_bmp: Option<ID2D1Bitmap1>,
    app_icon_dc_ptr: usize,
    app_icon_dirty: bool,
    cards: Vec<ExposeCardSlot>,
    overflow_count: usize,
    last_host_hwnd: Option<HWND>,
    last_dpi_scale: f32,
    thumbnails_dirty: bool,
    open_anim: Spring,
    ticked_this_frame: bool,
    selected_idx: Option<usize>,
    mouse_pos: Option<(f32, f32)>,
    hovered: Option<ExposeHit>,
    pressed: Option<ExposeHit>,
    pressed_empty: bool,
    formats: Option<ExposeTextFormats>,
}

impl Default for ExposePopup {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ExposePopup {
    fn drop(&mut self) {
        self.unregister_all_thumbnails();
    }
}

impl ExposePopup {
    pub fn new() -> Self {
        Self {
            app_id: None,
            app_name: String::new(),
            app_icon_raw: None,
            app_icon_bmp: None,
            app_icon_dc_ptr: 0,
            app_icon_dirty: false,
            cards: Vec::new(),
            overflow_count: 0,
            last_host_hwnd: None,
            last_dpi_scale: 1.0,
            thumbnails_dirty: false,
            open_anim: Spring::liquid_morph(0.0),
            ticked_this_frame: false,
            selected_idx: None,
            mouse_pos: None,
            hovered: None,
            pressed: None,
            pressed_empty: false,
            formats: None,
        }
    }

    pub fn window_count(&self) -> usize {
        self.cards.len() + self.overflow_count
    }

    #[cfg(test)]
    pub fn selected_index(&self) -> Option<usize> {
        self.selected_idx
    }

    pub fn set_target(
        &mut self,
        app_id: String,
        app_name: String,
        app_icon: Option<RawIcon>,
        windows: Vec<PreviewWindowInfo>,
    ) {
        let app_changed = self.app_id.as_deref() != Some(app_id.as_str());
        let overflow_count = windows.len().saturating_sub(MAX_EXPOSE_CARDS);

        let preserved_selected_hwnd = if app_changed {
            None
        } else {
            self.selected_idx
                .and_then(|idx| self.cards.get(idx))
                .map(|slot| slot.info.hwnd)
        };
        let preserved_press = if app_changed {
            None
        } else {
            self.pressed.and_then(|hit| {
                self.cards
                    .get(hit.card_index())
                    .map(|slot| (slot.info.hwnd, hit))
            })
        };

        struct ReusedThumb {
            hwnd: HWND,
            handle: isize,
            registered: bool,
            last_rc_dest: Option<RECT>,
            last_opacity: Option<u8>,
            focus_t: f32,
            close_hover_t: f32,
        }

        let mut reused_handles: Vec<ReusedThumb> = Vec::new();
        if app_changed {
            self.unregister_all_thumbnails();
        } else {
            for mut old in self.cards.drain(..) {
                if let Some(handle) = old.thumb_handle.take() {
                    reused_handles.push(ReusedThumb {
                        hwnd: old.info.hwnd,
                        handle,
                        registered: old.thumb_registered,
                        last_rc_dest: old.last_rc_dest,
                        last_opacity: old.last_opacity,
                        focus_t: old.focus_t,
                        close_hover_t: old.close_hover_t,
                    });
                }
            }
        }

        let mut next_cards = Vec::with_capacity(windows.len().min(MAX_EXPOSE_CARDS));
        for info in windows.into_iter().take(MAX_EXPOSE_CARDS) {
            let mut thumb_handle = None;
            let mut thumb_registered = false;
            let mut last_rc_dest = None;
            let mut last_opacity = None;
            let mut focus_t = 0.0;
            let mut close_hover_t = 0.0;
            if let Some(pos) = reused_handles.iter().position(|r| r.hwnd == info.hwnd) {
                let reused = reused_handles.swap_remove(pos);
                thumb_handle = Some(reused.handle);
                thumb_registered = reused.registered;
                last_rc_dest = reused.last_rc_dest;
                last_opacity = reused.last_opacity;
                focus_t = reused.focus_t;
                close_hover_t = reused.close_hover_t;
            }
            next_cards.push(ExposeCardSlot {
                info,
                thumb_handle,
                thumb_registered,
                last_rc_dest,
                last_opacity,
                focus_t,
                close_hover_t,
            });
        }

        // Immediately release DWM handles for any closed or displaced windows.
        for reused in reused_handles {
            if reused.handle != 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(reused.handle);
                }
            }
        }

        self.app_id = Some(app_id);
        self.app_name = app_name;
        if app_changed || (self.app_icon_raw.is_none() && app_icon.is_some()) {
            self.app_icon_raw = app_icon;
            self.app_icon_bmp = None;
            self.app_icon_dirty = true;
        }
        self.cards = next_cards;
        self.overflow_count = overflow_count;
        self.hovered = None;
        self.pressed_empty = false;
        self.pressed = preserved_press.and_then(|(hwnd, hit)| {
            self.cards
                .iter()
                .position(|slot| slot.info.hwnd == hwnd)
                .map(|idx| hit.with_card_index(idx))
        });
        self.selected_idx = if self.cards.is_empty() {
            None
        } else if let Some(hwnd) = preserved_selected_hwnd {
            self.cards
                .iter()
                .position(|slot| slot.info.hwnd == hwnd)
                .or_else(|| self.selected_idx.map(|i| i.min(self.cards.len() - 1)))
        } else {
            self.cards
                .iter()
                .position(|slot| slot.info.is_active)
                .or(Some(0))
        };
        // Do not re-apply stale mouse_pos over keyboard selection during live window refreshes.
        self.thumbnails_dirty = true;

        if app_changed {
            self.open_anim = Spring::liquid_morph(0.0);
            self.open_anim.target = 1.0;
        }
    }

    pub fn clear(&mut self) {
        self.unregister_all_thumbnails();
        self.app_id = None;
        self.app_name.clear();
        self.app_icon_raw = None;
        self.app_icon_bmp = None;
        self.app_icon_dirty = false;
        self.cards.clear();
        self.overflow_count = 0;
        self.last_host_hwnd = None;
        self.thumbnails_dirty = false;
        self.open_anim.snap(0.0);
        self.ticked_this_frame = false;
        self.selected_idx = None;
        self.mouse_pos = None;
        self.hovered = None;
        self.pressed = None;
        self.pressed_empty = false;
    }

    pub fn desired_size(&self) -> (i32, i32) {
        desired_size_for(self.cards.len(), self.overflow_count)
    }

    pub fn sync_thumbnails(&mut self, host_hwnd: HWND, dpi_scale: f32) {
        let dpi_scale = dpi_scale.clamp(0.5, 4.0);
        if host_hwnd.0.is_null() || self.cards.is_empty() {
            self.unregister_all_thumbnails();
            self.last_host_hwnd = None;
            self.thumbnails_dirty = false;
            return;
        }

        if self.last_host_hwnd != Some(host_hwnd) {
            self.unregister_all_thumbnails();
            self.last_host_hwnd = Some(host_hwnd);
            self.thumbnails_dirty = true;
        }

        let dpi_changed = (self.last_dpi_scale - dpi_scale).abs() > 0.001;
        let open_val = self.open_anim.value;
        let opacity = (open_val.clamp(0.0, 1.0) * 255.0).round() as u8;
        let count = self.cards.len();
        let (canvas_w_i, canvas_h_i) = desired_size_for(count, self.overflow_count);
        let canvas_w = canvas_w_i.max(2) as f32;
        let canvas_h = canvas_h_i.max(2) as f32;
        let layouts =
            compute_animated_expose_layouts(count, self.overflow_count, canvas_w, canvas_h, open_val);

        for (idx, card) in self.cards.iter_mut().enumerate() {
            let src_hwnd = card.info.hwnd;
            if src_hwnd.0.is_null() || src_hwnd == host_hwnd {
                unregister_thumb_handle(&mut card.thumb_handle);
                card.thumb_registered = false;
                card.last_rc_dest = None;
                card.last_opacity = None;
                continue;
            }

            if card.thumb_handle.is_none() {
                match unsafe { DwmRegisterThumbnail(host_hwnd, src_hwnd) } {
                    Ok(handle) if handle != 0 => {
                        card.thumb_handle = Some(handle);
                        card.last_rc_dest = None;
                        card.last_opacity = None;
                    }
                    _ => {
                        card.thumb_registered = false;
                        continue;
                    }
                }
            }

            let Some(handle) = card.thumb_handle else {
                card.thumb_registered = false;
                continue;
            };

            let src_size = unsafe { DwmQueryThumbnailSourceSize(handle) };
            let Ok(sz) = src_size else {
                unregister_thumb_handle(&mut card.thumb_handle);
                card.thumb_registered = false;
                card.last_rc_dest = None;
                card.last_opacity = None;
                continue;
            };

            if sz.cx <= 0 || sz.cy <= 0 || card.info.is_minimized {
                // Keep frosted fallback active for minimized windows or unavailable live surfaces.
                let hide_props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_VISIBLE,
                    rcDestination: RECT::default(),
                    rcSource: RECT::default(),
                    opacity: 0,
                    fVisible: false.into(),
                    fSourceClientAreaOnly: false.into(),
                };
                let _ = unsafe { DwmUpdateThumbnailProperties(handle, &hide_props) };
                card.thumb_registered = false;
                card.last_rc_dest = None;
                card.last_opacity = None;
                continue;
            }

            let Some(layout) = layouts.get(idx) else {
                continue;
            };
            let clamped_slot = clamp_rect_to_bounds(layout.dwm_slot, canvas_w, canvas_h);
            let rc_dest = safe_aspect_fit_rect_px(clamped_slot, sz.cx, sz.cy, dpi_scale);

            let needs_update = self.thumbnails_dirty
                || dpi_changed
                || !card.thumb_registered
                || card.last_rc_dest != Some(rc_dest)
                || card.last_opacity != Some(opacity);

            if needs_update {
                let props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION
                        | DWM_TNP_OPACITY
                        | DWM_TNP_VISIBLE
                        | DWM_TNP_SOURCECLIENTAREAONLY,
                    rcDestination: rc_dest,
                    rcSource: RECT::default(),
                    opacity,
                    fVisible: (opacity > 0).into(),
                    fSourceClientAreaOnly: false.into(),
                };
                match unsafe { DwmUpdateThumbnailProperties(handle, &props) } {
                    Ok(()) => {
                        card.thumb_registered = true;
                        card.last_rc_dest = Some(rc_dest);
                        card.last_opacity = Some(opacity);
                    }
                    Err(_) => {
                        unregister_thumb_handle(&mut card.thumb_handle);
                        card.thumb_registered = false;
                        card.last_rc_dest = None;
                        card.last_opacity = None;
                    }
                }
            }
        }

        self.last_dpi_scale = dpi_scale;
        self.thumbnails_dirty = false;
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        self.ticked_this_frame = true;
        self.step_animations(dt)
    }

    fn step_animations(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        let mut active = false;

        if !self.open_anim.is_settled() {
            let before = self.open_anim.value;
            if self.open_anim.step(dt) {
                active = true;
            }
            if (self.open_anim.value - before).abs() > 0.0005 {
                self.thumbnails_dirty = true;
                active = true;
            }
        }

        let alpha = 1.0 - (-20.0 * dt).exp();
        for (idx, card) in self.cards.iter_mut().enumerate() {
            // Single coherent active highlight driven solely by selected_idx
            // (updated by keyboard nav or actual mouse movement, never dual highlights).
            let is_focused = self.selected_idx == Some(idx);
            let target_focus = if is_focused { 1.0 } else { 0.0 };
            let target_close = if is_focused && self.hovered == Some(ExposeHit::CloseButton(idx)) {
                1.0
            } else {
                0.0
            };
            if step_lerp(&mut card.focus_t, target_focus, alpha) {
                active = true;
            }
            if step_lerp(&mut card.close_hover_t, target_close, alpha) {
                active = true;
            }
        }

        active
    }

    pub fn render(
        &mut self,
        gfx: &GfxContext,
        surface: &mut CompositionSurface,
        cfg: &AppConfig,
        width: f32,
        height: f32,
        dt: f32,
    ) {
        if !self.ticked_this_frame && dt > 0.0 {
            self.step_animations(dt);
        }
        self.ticked_this_frame = false;

        if self.formats.is_none() {
            self.formats = ExposeTextFormats::new(gfx).ok();
        }
        self.ensure_icon_bitmap(gfx, surface);

        // Transparent canvas (0, 0, 0, 0) — desktop wallpaper shows cleanly between floating cards.
        surface.begin_draw();

        if self.cards.is_empty() || width <= 2.0 || height <= 2.0 {
            surface.end_draw();
            return;
        }

        let tokens = ThemeTokens::from_config(cfg);
        let open_val = self.open_anim.value;
        let open_alpha = open_val.clamp(0.0, 1.0);
        let layouts = compute_animated_expose_layouts(
            self.cards.len(),
            self.overflow_count,
            width,
            height,
            open_val,
        );

        for (idx, card) in self.cards.iter().enumerate() {
            let Some(layout) = layouts.get(idx) else {
                continue;
            };
            let card_r = layout.card_rect;
            let slot_r = layout.dwm_slot;
            let pill_r = layout.pill_rect;
            let close_r = layout.close_rect;
            let focus_t = card.focus_t.clamp(0.0, 1.0);
            let close_hov = card.close_hover_t.clamp(0.0, 1.0);

            // 1. Multi-ring soft drop shadow behind floating card
            draw_soft_shadow(surface, card_r, CARD_RADIUS, 0.92 * open_alpha);

            // 2. Outer 3.0 DIP Liquid Glass cobalt/sky selection ring strictly OUTSIDE DWM slot
            if focus_t > 0.01 {
                let glow_a = focus_t * open_alpha;
                // Soft sky halo glow
                surface.stroke_rounded_rect(
                    outset_rect(card_r, 3.5),
                    CARD_RADIUS + 3.5,
                    4.2,
                    (0.376, 0.647, 0.980, 0.20 * glow_a),
                );
                // Mid cobalt glow
                surface.stroke_rounded_rect(
                    outset_rect(card_r, 2.0),
                    CARD_RADIUS + 2.0,
                    3.2,
                    (0.231, 0.510, 0.965, 0.42 * glow_a),
                );
                // Crisp primary 3.0 DIP selection ring (#3B82F6 / #60A5FA)
                surface.stroke_rounded_rect(
                    outset_rect(card_r, 1.5),
                    CARD_RADIUS + 1.5,
                    3.0,
                    (0.286, 0.576, 0.984, 0.98 * glow_a),
                );
            }

            // 3. Smoked-glass card frame (10 DIP radius)
            let frame_fill = if tokens.is_liquid {
                (0.055, 0.072, 0.112, (0.68 + 0.12 * focus_t) * open_alpha)
            } else {
                (0.055, 0.058, 0.068, (0.80 + 0.10 * focus_t) * open_alpha)
            };
            surface.fill_rounded_rect(card_r, CARD_RADIUS, frame_fill);

            // Crisp card rim (subtle silver when idle, bright sky highlight when focused)
            let rim_col = lerp_rgba(
                (1.0, 1.0, 1.0, 0.18 * open_alpha),
                (0.62, 0.82, 1.0, 0.65 * open_alpha),
                focus_t,
            );
            surface.stroke_rounded_rect(inset_rect(card_r, 0.5), CARD_RADIUS - 0.5, 1.0, rim_col);

            // Recessed DWM slot well
            surface.fill_rounded_rect(
                slot_r,
                (CARD_RADIUS - DWM_SLOT_INSET + 1.0).max(4.0),
                (0.032, 0.036, 0.048, 0.86 * open_alpha),
            );

            // Minimized / unavailable DWM thumbnail fallback
            if !card.thumb_registered {
                let inner_rad = (CARD_RADIUS - DWM_SLOT_INSET + 1.0).max(4.0);
                surface.fill_rounded_rect(
                    slot_r,
                    inner_rad,
                    (1.0, 1.0, 1.0, (0.045 + 0.03 * focus_t) * open_alpha),
                );
                let cx = (slot_r.left + slot_r.right) * 0.5;
                let cy = (slot_r.top + slot_r.bottom) * 0.5 - 12.0;
                let icon_box = rect_f(cx - 20.0, cy - 20.0, 40.0, 40.0);
                if let Some(ref bmp) = self.app_icon_bmp {
                    surface.draw_bitmap(bmp, icon_box, 0.92 * open_alpha);
                } else {
                    draw_window_placeholder_glyph(
                        surface,
                        cx,
                        cy,
                        scale_alpha(tokens.text_secondary, open_alpha),
                    );
                }
                if let Some(ref fmts) = self.formats {
                    let msg = if card.info.is_minimized {
                        "Minimized"
                    } else {
                        "Preview unavailable"
                    };
                    let lbl_r = rect_f(
                        slot_r.left + 12.0,
                        cy + 26.0,
                        (slot_r.right - slot_r.left - 24.0).max(20.0),
                        18.0,
                    );
                    surface.draw_text_themed(
                        cfg,
                        msg,
                        &fmts.muted,
                        lbl_r,
                        scale_alpha(tokens.text_muted, open_alpha),
                    );
                }
            }

            // 4. Floating frosted Smoked Obsidian title pill below card (10 DIP gap, outside DWM)
            let pill_h = (pill_r.bottom - pill_r.top).max(2.0);
            let pill_rad = pill_h * 0.5;
            draw_soft_shadow(surface, pill_r, pill_rad, 0.72 * open_alpha);

            let idle_pill_fill = if tokens.is_liquid {
                (0.062, 0.082, 0.125, 0.80 * open_alpha)
            } else {
                (0.062, 0.066, 0.078, 0.86 * open_alpha)
            };
            let active_pill_fill = (0.145, 0.388, 0.922, 0.95 * open_alpha); // #2563EB Liquid Glass cobalt
            let pill_fill = lerp_rgba(idle_pill_fill, active_pill_fill, focus_t);
            surface.fill_rounded_rect(pill_r, pill_rad, pill_fill);

            let pill_rim = lerp_rgba(
                (1.0, 1.0, 1.0, 0.16 * open_alpha),
                (0.56, 0.78, 1.0, 0.62 * open_alpha),
                focus_t,
            );
            surface.stroke_rounded_rect(
                inset_rect(pill_r, 0.5),
                (pill_rad - 0.5).max(1.0),
                1.0,
                pill_rim,
            );

            // 16x16 app icon inside pill
            let pill_cy = (pill_r.top + pill_r.bottom) * 0.5;
            let icon_r = rect_f(pill_r.left + 9.0, pill_cy - 8.0, 16.0, 16.0);
            if let Some(ref bmp) = self.app_icon_bmp {
                surface.draw_bitmap(bmp, icon_r, open_alpha);
            } else {
                surface.fill_rounded_rect(icon_r, 4.0, (1.0, 1.0, 1.0, 0.16 * open_alpha));
                if let Some(ref fmts) = self.formats {
                    let initial = self.app_name.chars().next().unwrap_or('•').to_string();
                    surface.draw_text(
                        &initial,
                        &fmts.badge,
                        icon_r,
                        (1.0, 1.0, 1.0, 0.94 * open_alpha),
                    );
                }
            }

            // Truncated window title (reserves space on right for × so title never jitters on hover)
            let title_left = icon_r.right + 7.0;
            let title_right = (close_r.left - 5.0).max(title_left + 20.0);
            let title_r = D2D_RECT_F {
                left: title_left,
                top: pill_r.top,
                right: title_right,
                bottom: pill_r.bottom,
            };
            let title_str = if card.info.title.trim().is_empty() {
                self.app_name.as_str()
            } else {
                card.info.title.as_str()
            };
            let title_ink = lerp_rgba(
                scale_alpha(tokens.text_secondary, open_alpha),
                (1.0, 1.0, 1.0, 0.99 * open_alpha),
                focus_t,
            );
            if let Some(ref fmts) = self.formats {
                surface.draw_text_themed(cfg, title_str, &fmts.pill_title, title_r, title_ink);
            }

            // 5. Hover/selection-only icon-only circular × close button (strictly outside DWM)
            if self.close_button_visible(idx) {
                let c_cx = (close_r.left + close_r.right) * 0.5;
                let c_cy = (close_r.top + close_r.bottom) * 0.5;
                let c_rad = ((close_r.right - close_r.left) * 0.5).max(2.0);
                let btn_alpha = focus_t * open_alpha;
                let btn_bg = lerp_rgba(
                    (0.0, 0.0, 0.0, 0.24 * btn_alpha),
                    (0.90, 0.24, 0.28, 0.92 * btn_alpha),
                    close_hov,
                );
                surface.fill_ellipse(c_cx, c_cy, c_rad, c_rad, btn_bg);
                surface.stroke_ellipse(
                    c_cx,
                    c_cy,
                    (c_rad - 0.5).max(1.0),
                    (c_rad - 0.5).max(1.0),
                    0.9,
                    (1.0, 1.0, 1.0, (0.22 + 0.28 * close_hov) * btn_alpha),
                );
                draw_close_glyph(surface, c_cx, c_cy, (1.0, 1.0, 1.0, (0.90 + 0.10 * close_hov) * btn_alpha));
            }
        }

        // 6. Centered frosted "+N more" overflow pill when app has > MAX_EXPOSE_CARDS windows
        if let Some(base_overflow) = overflow_pill_rect(self.cards.len(), self.overflow_count) {
            let ov_r = animated_rect(base_overflow, width, height, open_val);
            let ov_rad = ((ov_r.bottom - ov_r.top) * 0.5).max(2.0);
            draw_soft_shadow(surface, ov_r, ov_rad, 0.65 * open_alpha);
            surface.fill_rounded_rect(
                ov_r,
                ov_rad,
                (0.062, 0.066, 0.078, 0.84 * open_alpha),
            );
            surface.stroke_rounded_rect(
                inset_rect(ov_r, 0.5),
                (ov_rad - 0.5).max(1.0),
                1.0,
                (1.0, 1.0, 1.0, 0.16 * open_alpha),
            );
            if let Some(ref fmts) = self.formats {
                let label = format!("+{} more", self.overflow_count);
                surface.draw_text_themed(
                    cfg,
                    &label,
                    &fmts.overflow,
                    ov_r,
                    scale_alpha(tokens.text_secondary, open_alpha),
                );
            }
        }

        surface.end_draw();
    }

    pub fn on_mouse_move(&mut self, x: f32, y: f32) -> bool {
        let pointer_moved = self
            .mouse_pos
            .is_none_or(|(px, py)| (px - x).abs() > 1e-4 || (py - y).abs() > 1e-4);
        if !pointer_moved {
            return false;
        }
        self.mouse_pos = Some((x, y));
        let next = self.hit_test(x, y);
        let prev_selected = self.selected_idx;
        if let Some(hit) = next {
            self.selected_idx = Some(hit.card_index());
        }
        let changed = next != self.hovered || self.selected_idx != prev_selected;
        self.hovered = next;
        changed
    }

    pub fn on_mouse_down(&mut self, x: f32, y: f32) -> bool {
        self.mouse_pos = Some((x, y));
        let hit = self.hit_test(x, y);
        self.hovered = hit;
        if let Some(h) = hit {
            self.selected_idx = Some(h.card_index());
            self.pressed = Some(h);
            self.pressed_empty = false;
            true
        } else {
            self.pressed = None;
            self.pressed_empty = true;
            false
        }
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32) -> Option<ExposeAction> {
        self.mouse_pos = Some((x, y));
        let released = self.hit_test(x, y);
        self.hovered = released;
        let was_empty = self.pressed_empty;
        self.pressed_empty = false;

        if let Some(pressed) = self.pressed.take() {
            if released != Some(pressed) {
                return None;
            }
            return self
                .cards
                .get(pressed.card_index())
                .map(|c| pressed.into_action(c.info.hwnd));
        }

        if was_empty && released.is_none() {
            return Some(ExposeAction::Dismiss);
        }
        None
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let had = self.mouse_pos.is_some()
            || self.hovered.is_some()
            || self.pressed.is_some()
            || self.pressed_empty;
        self.mouse_pos = None;
        self.hovered = None;
        self.pressed = None;
        self.pressed_empty = false;
        had
    }

    /// Handles keyboard input:
    /// - `Esc` dismisses Exposé
    /// - `Enter` / `Space` focuses the selected window
    /// - Arrow keys & `Tab` / `Shift+Tab` navigate across the spatial grid/pyramid
    ///
    /// Returns `(needs_redraw, optional_action)`.
    pub fn on_key_down(&mut self, vk: u16, shift: bool) -> (bool, Option<ExposeAction>) {
        if vk == VK_ESCAPE.0 {
            return (false, Some(ExposeAction::Dismiss));
        }
        if self.cards.is_empty() {
            return (false, None);
        }
        if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            let idx = self.selected_idx.unwrap_or(0).min(self.cards.len() - 1);
            let raw = self.cards[idx].info.hwnd.0 as isize;
            return (false, Some(ExposeAction::FocusWindow(raw)));
        }

        let dir = if vk == VK_LEFT.0 {
            Some(ExposeNavDir::Left)
        } else if vk == VK_RIGHT.0 {
            Some(ExposeNavDir::Right)
        } else if vk == VK_UP.0 {
            Some(ExposeNavDir::Up)
        } else if vk == VK_DOWN.0 {
            Some(ExposeNavDir::Down)
        } else if vk == VK_TAB.0 {
            Some(if shift {
                ExposeNavDir::Prev
            } else {
                ExposeNavDir::Next
            })
        } else {
            None
        };

        if let Some(dir) = dir {
            let next = navigate_expose_grid(self.selected_idx, self.cards.len(), dir);
            let had_hover = self.hovered.take().is_some();
            if next != self.selected_idx || had_hover {
                self.selected_idx = next;
                return (true, None);
            }
        }
        (false, None)
    }

    fn close_button_visible(&self, idx: usize) -> bool {
        self.cards.get(idx).is_some_and(|c| c.focus_t > 0.05)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<ExposeHit> {
        let count = self.cards.len();
        if count == 0 {
            return None;
        }
        let (canvas_w_i, canvas_h_i) = desired_size_for(count, self.overflow_count);
        let layouts = compute_animated_expose_layouts(
            count,
            self.overflow_count,
            canvas_w_i.max(2) as f32,
            canvas_h_i.max(2) as f32,
            self.open_anim.value,
        );
        for (idx, layout) in layouts.iter().enumerate() {
            if self.close_button_visible(idx) && point_in_rect(x, y, layout.close_rect) {
                return Some(ExposeHit::CloseButton(idx));
            }
            if point_in_rect(x, y, layout.card_rect) || point_in_rect(x, y, layout.pill_rect) {
                return Some(ExposeHit::Card(idx));
            }
        }
        None
    }

    fn ensure_icon_bitmap(&mut self, gfx: &GfxContext, surface: &CompositionSurface) {
        let dc_ptr = surface.dc.as_raw() as usize;
        if self.app_icon_dc_ptr != dc_ptr {
            self.app_icon_bmp = None;
            self.app_icon_dc_ptr = dc_ptr;
            self.app_icon_dirty = true;
        }
        if self.app_icon_dirty {
            self.app_icon_dirty = false;
            self.app_icon_bmp = self.app_icon_raw.as_ref().and_then(|raw| {
                gfx.load_bitmap_from_bgra(&surface.dc, raw.width, raw.height, &raw.bgra)
                    .ok()
            });
        }
    }

    fn unregister_all_thumbnails(&mut self) {
        for card in &mut self.cards {
            unregister_thumb_handle(&mut card.thumb_handle);
            card.thumb_registered = false;
            card.last_rc_dest = None;
            card.last_opacity = None;
        }
    }
}

fn unregister_thumb_handle(handle: &mut Option<isize>) {
    if let Some(h) = handle.take() {
        if h != 0 {
            unsafe {
                let _ = DwmUnregisterThumbnail(h);
            }
        }
    }
}

/// Pure row partitioning for up to `MAX_EXPOSE_CARDS = 6` windows:
/// - 2 => `[2]`
/// - 3 => `[1, 2]` (centered pyramid)
/// - 4 => `[2, 2]`
/// - 5 => `[2, 3]` (centered pyramid)
/// - 6 => `[3, 3]`
pub fn row_counts_for(card_count: usize) -> Vec<usize> {
    match card_count.min(MAX_EXPOSE_CARDS) {
        0 => Vec::new(),
        1 => vec![1],
        2 => vec![2],
        3 => vec![1, 2],
        4 => vec![2, 2],
        5 => vec![2, 3],
        _ => vec![3, 3],
    }
}

pub fn desired_size_for(card_count: usize, overflow_count: usize) -> (i32, i32) {
    let rows = row_counts_for(card_count);
    if rows.is_empty() {
        return (0, 0);
    }
    let max_cols = rows.iter().copied().max().unwrap_or(1);
    let w = OUTER_PAD_X * 2.0 + max_cols as f32 * CARD_W + (max_cols - 1) as f32 * COL_GAP;
    let overflow_h = if overflow_count > 0 {
        OVERFLOW_GAP + OVERFLOW_PILL_H
    } else {
        0.0
    };
    let h = OUTER_PAD_TOP
        + OUTER_PAD_BOTTOM
        + rows.len() as f32 * CELL_H
        + (rows.len() - 1) as f32 * ROW_GAP
        + overflow_h;
    (w.round() as i32, h.round() as i32)
}

pub fn compute_expose_layouts(card_count: usize, overflow_count: usize) -> Vec<ExposeCardLayout> {
    let rows = row_counts_for(card_count);
    if rows.is_empty() {
        return Vec::new();
    }
    let (total_w_i, _) = desired_size_for(card_count, overflow_count);
    let total_w = total_w_i as f32;
    let mut out = Vec::with_capacity(card_count.min(MAX_EXPOSE_CARDS));

    for (row_idx, &cols_in_row) in rows.iter().enumerate() {
        let row_w = cols_in_row as f32 * CARD_W + (cols_in_row.saturating_sub(1)) as f32 * COL_GAP;
        let row_left = (total_w - row_w) * 0.5;
        let card_y = OUTER_PAD_TOP + row_idx as f32 * (CELL_H + ROW_GAP);

        for col_idx in 0..cols_in_row {
            let card_x = row_left + col_idx as f32 * (CARD_W + COL_GAP);
            let card_rect = rect_f(card_x, card_y, CARD_W, CARD_H);
            let dwm_slot = inset_rect(card_rect, DWM_SLOT_INSET);

            let pill_x = card_x + (CARD_W - PILL_W) * 0.5;
            let pill_y = card_rect.bottom + PILL_GAP;
            let pill_rect = rect_f(pill_x, pill_y, PILL_W, PILL_H);

            let close_x = pill_rect.right - CLOSE_BTN_SIZE - 4.0;
            let close_y = pill_rect.top + (PILL_H - CLOSE_BTN_SIZE) * 0.5;
            let close_rect = rect_f(close_x, close_y, CLOSE_BTN_SIZE, CLOSE_BTN_SIZE);

            out.push(ExposeCardLayout {
                card_rect,
                dwm_slot,
                pill_rect,
                close_rect,
            });
        }
    }

    out
}

pub fn overflow_pill_rect(card_count: usize, overflow_count: usize) -> Option<D2D_RECT_F> {
    if card_count == 0 || overflow_count == 0 {
        return None;
    }
    let rows = row_counts_for(card_count);
    let (total_w_i, _) = desired_size_for(card_count, overflow_count);
    let total_w = total_w_i as f32;
    let grid_bottom = OUTER_PAD_TOP
        + rows.len() as f32 * CELL_H
        + (rows.len().saturating_sub(1)) as f32 * ROW_GAP;
    let x = (total_w - OVERFLOW_PILL_W) * 0.5;
    let y = grid_bottom + OVERFLOW_GAP;
    Some(rect_f(x, y, OVERFLOW_PILL_W, OVERFLOW_PILL_H))
}

pub fn navigate_expose_grid(
    current: Option<usize>,
    card_count: usize,
    dir: ExposeNavDir,
) -> Option<usize> {
    let n = card_count.min(MAX_EXPOSE_CARDS);
    if n == 0 {
        return None;
    }
    let cur = match current {
        Some(i) if i < n => i,
        _ => return Some(0),
    };
    if n == 1 {
        return Some(0);
    }

    let rows = row_counts_for(n);
    let mut row_starts = Vec::with_capacity(rows.len());
    let mut acc = 0usize;
    for &cnt in &rows {
        row_starts.push(acc);
        acc += cnt;
    }

    let mut cur_row = 0usize;
    let mut cur_col = 0usize;
    for (r, &start) in row_starts.iter().enumerate() {
        let len = rows[r];
        if cur >= start && cur < start + len {
            cur_row = r;
            cur_col = cur - start;
            break;
        }
    }

    let next = match dir {
        ExposeNavDir::Next => (cur + 1) % n,
        ExposeNavDir::Prev => (cur + n - 1) % n,
        ExposeNavDir::Right => {
            let row_len = rows[cur_row];
            if cur_col + 1 < row_len {
                row_starts[cur_row] + cur_col + 1
            } else {
                (cur + 1) % n
            }
        }
        ExposeNavDir::Left => {
            if cur_col > 0 {
                row_starts[cur_row] + cur_col - 1
            } else {
                (cur + n - 1) % n
            }
        }
        ExposeNavDir::Down => {
            if cur_row + 1 < rows.len() {
                let target_row = cur_row + 1;
                let target_col = map_column_across_rows(cur_col, rows[cur_row], rows[target_row]);
                row_starts[target_row] + target_col
            } else {
                cur
            }
        }
        ExposeNavDir::Up => {
            if cur_row > 0 {
                let target_row = cur_row - 1;
                let target_col = map_column_across_rows(cur_col, rows[cur_row], rows[target_row]);
                row_starts[target_row] + target_col
            } else {
                cur
            }
        }
    };

    Some(next)
}

fn map_column_across_rows(col: usize, from_cols: usize, to_cols: usize) -> usize {
    if to_cols <= 1 || from_cols == 0 {
        return 0;
    }
    if from_cols == to_cols {
        return col.min(to_cols - 1);
    }
    if from_cols == 1 {
        return 0;
    }
    let ratio = (col as f32 + 0.5) * to_cols as f32 / from_cols as f32;
    (ratio.floor() as usize).min(to_cols - 1)
}

pub fn compute_animated_expose_layouts(
    card_count: usize,
    overflow_count: usize,
    canvas_w: f32,
    canvas_h: f32,
    open_val: f32,
) -> Vec<ExposeCardLayout> {
    compute_expose_layouts(card_count, overflow_count)
        .into_iter()
        .map(|l| ExposeCardLayout {
            card_rect: animated_rect(l.card_rect, canvas_w, canvas_h, open_val),
            dwm_slot: animated_rect(l.dwm_slot, canvas_w, canvas_h, open_val),
            pill_rect: animated_rect(l.pill_rect, canvas_w, canvas_h, open_val),
            close_rect: animated_rect(l.close_rect, canvas_w, canvas_h, open_val),
        })
        .collect()
}

pub fn animated_rect(base: D2D_RECT_F, canvas_w: f32, canvas_h: f32, open_val: f32) -> D2D_RECT_F {
    let t = open_val.clamp(0.0, 1.04);
    let scale = (FAN_START_SCALE + (1.0 - FAN_START_SCALE) * t).clamp(0.85, 1.04);
    let y_lift = (1.0 - t.min(1.0)) * FAN_START_Y_LIFT;
    let pivot_x = canvas_w * 0.5;
    let pivot_y = canvas_h;
    D2D_RECT_F {
        left: pivot_x + (base.left - pivot_x) * scale,
        top: pivot_y + (base.top - pivot_y) * scale + y_lift,
        right: pivot_x + (base.right - pivot_x) * scale,
        bottom: pivot_y + (base.bottom - pivot_y) * scale + y_lift,
    }
}

fn clamp_rect_to_bounds(r: D2D_RECT_F, max_w: f32, max_h: f32) -> D2D_RECT_F {
    let max_w = max_w.max(2.0);
    let max_h = max_h.max(2.0);
    let left = r.left.clamp(0.0, max_w - 1.0);
    let top = r.top.clamp(0.0, max_h - 1.0);
    let right = r.right.clamp(left + 1.0, max_w);
    let bottom = r.bottom.clamp(top + 1.0, max_h);
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

pub fn safe_aspect_fit_rect_px(
    slot_logical: D2D_RECT_F,
    src_w: i32,
    src_h: i32,
    dpi_scale: f32,
) -> RECT {
    let dpi = dpi_scale.clamp(0.5, 4.0);
    let dst_l = slot_logical.left * dpi;
    let dst_t = slot_logical.top * dpi;
    let dst_r = (slot_logical.right * dpi).max(dst_l + 1.0);
    let dst_b = (slot_logical.bottom * dpi).max(dst_t + 1.0);

    // Round strictly INWARD (ceil on left/top, floor on right/bottom) so DWM
    // rcDestination never bleeds even a subpixel onto the outer selection ring.
    let min_l = dst_l.ceil() as i32;
    let min_t = dst_t.ceil() as i32;
    let max_r = (dst_r.floor() as i32).max(min_l + 1);
    let max_b = (dst_b.floor() as i32).max(min_t + 1);

    if src_w <= 0 || src_h <= 0 {
        return RECT {
            left: min_l,
            top: min_t,
            right: max_r,
            bottom: max_b,
        };
    }

    let inner_w = (max_r - min_l) as f32;
    let inner_h = (max_b - min_t) as f32;
    let sw = src_w as f32;
    let sh = src_h as f32;
    let scale = (inner_w / sw).min(inner_h / sh);
    let fit_w = (sw * scale).clamp(1.0, inner_w);
    let fit_h = (sh * scale).clamp(1.0, inner_h);

    let fit_w_px = (fit_w.floor() as i32).clamp(1, max_r - min_l);
    let fit_h_px = (fit_h.floor() as i32).clamp(1, max_b - min_t);
    let left = min_l + ((max_r - min_l) - fit_w_px) / 2;
    let top = min_t + ((max_b - min_t) - fit_h_px) / 2;
    let right = (left + fit_w_px).clamp(left + 1, max_r);
    let bottom = (top + fit_h_px).clamp(top + 1, max_b);

    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn draw_soft_shadow(surface: &CompositionSurface, rect: D2D_RECT_F, radius: f32, intensity: f32) {
    let intensity = intensity.clamp(0.0, 1.0);
    if intensity <= 0.01 {
        return;
    }
    for i in (1..=4).rev() {
        let spread = i as f32 * 2.6;
        let y_off = i as f32 * 1.5;
        let alpha = 0.11 * (5 - i) as f32 / 4.0 * intensity;
        let rr = D2D_RECT_F {
            left: rect.left - spread,
            top: rect.top - spread * 0.35 + y_off,
            right: rect.right + spread,
            bottom: rect.bottom + spread + y_off,
        };
        surface.fill_rounded_rect(rr, radius + spread * 0.55, (0.0, 0.0, 0.0, alpha));
    }
}

fn draw_close_glyph(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    rgba: (f32, f32, f32, f32),
) {
    surface.draw_line(cx - 3.4, cy - 3.4, cx + 3.4, cy + 3.4, 1.45, rgba);
    surface.draw_line(cx + 3.4, cy - 3.4, cx - 3.4, cy + 3.4, 1.45, rgba);
}

fn draw_window_placeholder_glyph(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    rgba: (f32, f32, f32, f32),
) {
    let r = rect_f(cx - 16.0, cy - 12.0, 32.0, 24.0);
    surface.stroke_rounded_rect(r, 4.0, 1.4, rgba);
    surface.draw_line(r.left + 1.0, r.top + 6.5, r.right - 1.0, r.top + 6.5, 1.1, rgba);
    surface.fill_ellipse(r.left + 5.5, r.top + 3.4, 1.2, 1.2, rgba);
    surface.fill_ellipse(r.left + 9.2, r.top + 3.4, 1.2, 1.2, rgba);
}

fn inset_rect(r: D2D_RECT_F, delta: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left + delta,
        top: r.top + delta,
        right: r.right - delta,
        bottom: r.bottom - delta,
    }
}

fn outset_rect(r: D2D_RECT_F, delta: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left - delta,
        top: r.top - delta,
        right: r.right + delta,
        bottom: r.bottom + delta,
    }
}

fn scale_alpha(rgba: (f32, f32, f32, f32), factor: f32) -> (f32, f32, f32, f32) {
    (rgba.0, rgba.1, rgba.2, (rgba.3 * factor).clamp(0.0, 1.0))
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

fn step_lerp(current: &mut f32, target: f32, alpha: f32) -> bool {
    let diff = target - *current;
    if diff.abs() < 0.004 {
        if *current != target {
            *current = target;
            return true;
        }
        return false;
    }
    *current += diff * alpha;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_win(id: isize, active: bool) -> PreviewWindowInfo {
        PreviewWindowInfo {
            hwnd: HWND(id as *mut std::ffi::c_void),
            title: format!("Doc {id}"),
            is_active: active,
            is_minimized: false,
            is_topmost: false,
        }
    }

    fn rects_overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    #[test]
    fn row_layouts_cover_two_to_six_and_overflow_cleanly() {
        assert_eq!(row_counts_for(2), vec![2]);
        assert_eq!(row_counts_for(3), vec![1, 2]);
        assert_eq!(row_counts_for(4), vec![2, 2]);
        assert_eq!(row_counts_for(5), vec![2, 3]);
        assert_eq!(row_counts_for(6), vec![3, 3]);
        assert_eq!(row_counts_for(9), vec![3, 3]);

        // 3-card pyramid: top card [0] is horizontally centered above bottom cards [1] & [2]
        let l3 = compute_expose_layouts(3, 0);
        assert_eq!(l3.len(), 3);
        let top_cx = (l3[0].card_rect.left + l3[0].card_rect.right) * 0.5;
        let bot_mid_cx = (l3[1].card_rect.left + l3[2].card_rect.right) * 0.5;
        assert!((top_cx - bot_mid_cx).abs() < 0.01);
        assert!(l3[0].pill_rect.bottom < l3[1].card_rect.top);

        // 5-card pyramid: 2 top cards centered above 3 bottom cards
        let l5 = compute_expose_layouts(5, 0);
        assert_eq!(l5.len(), 5);
        let top5_mid = (l5[0].card_rect.left + l5[1].card_rect.right) * 0.5;
        let bot5_mid = (l5[2].card_rect.left + l5[4].card_rect.right) * 0.5;
        assert!((top5_mid - bot5_mid).abs() < 0.01);

        // >6 windows shows overflow pill below the 2x3 grid
        let mut pop = ExposePopup::new();
        let wins: Vec<_> = (1..=9).map(|i| fake_win(i, i == 1)).collect();
        pop.set_target("app.test".into(), "Test".into(), None, wins);
        assert_eq!(pop.cards.len(), MAX_EXPOSE_CARDS);
        assert_eq!(pop.overflow_count, 3);
        assert_eq!(pop.window_count(), 9);
        let ov = overflow_pill_rect(pop.cards.len(), pop.overflow_count).unwrap();
        let l6 = compute_expose_layouts(6, 3);
        let (w, h) = pop.desired_size();
        assert!(ov.top > l6[5].pill_rect.bottom);
        assert!(ov.bottom <= h as f32);
        assert!(((ov.left + ov.right) * 0.5 - w as f32 * 0.5).abs() < 0.01);
    }

    #[test]
    fn cards_pills_dwm_slots_and_close_buttons_never_overlap_or_occlude() {
        for count in 2..=6 {
            let overflow = if count == 6 { 2 } else { 0 };
            let (w, h) = desired_size_for(count, overflow);
            let layouts = compute_expose_layouts(count, overflow);
            assert_eq!(layouts.len(), count);

            for (i, l) in layouts.iter().enumerate() {
                // Canvas bounds
                assert!(l.card_rect.left >= OUTER_PAD_X - 0.01);
                assert!(l.card_rect.right <= w as f32 - OUTER_PAD_X + 0.01);
                assert!(l.pill_rect.bottom <= h as f32);

                // DWM slot is strictly inside card_rect by DWM_SLOT_INSET (zero occlusion of outer ring)
                assert!(l.dwm_slot.left >= l.card_rect.left + DWM_SLOT_INSET - 0.01);
                assert!(l.dwm_slot.top >= l.card_rect.top + DWM_SLOT_INSET - 0.01);
                assert!(l.dwm_slot.right <= l.card_rect.right - DWM_SLOT_INSET + 0.01);
                assert!(l.dwm_slot.bottom <= l.card_rect.bottom - DWM_SLOT_INSET + 0.01);

                // Title pill and close button are strictly below card_rect & disjoint from DWM slot
                assert!(l.pill_rect.top >= l.card_rect.bottom + PILL_GAP - 0.01);
                assert!(!rects_overlap(l.dwm_slot, l.pill_rect));
                assert!(!rects_overlap(l.dwm_slot, l.close_rect));

                // Close button is strictly inside its title pill
                assert!(l.close_rect.left >= l.pill_rect.left);
                assert!(l.close_rect.right <= l.pill_rect.right);
                assert!(l.close_rect.top >= l.pill_rect.top);
                assert!(l.close_rect.bottom <= l.pill_rect.bottom);

                // Non-overlapping against every other card and pill
                for (j, other) in layouts.iter().enumerate() {
                    if i == j {
                        continue;
                    }
                    assert!(!rects_overlap(l.card_rect, other.card_rect));
                    assert!(!rects_overlap(l.pill_rect, other.pill_rect));
                    assert!(!rects_overlap(l.card_rect, other.pill_rect));
                    assert!(!rects_overlap(l.close_rect, other.pill_rect));
                }
            }
        }
    }

    #[test]
    fn keyboard_2d_navigation_handles_pyramids_and_grids() {
        // 3-card pyramid: [0] / [1, 2]
        assert_eq!(navigate_expose_grid(Some(0), 3, ExposeNavDir::Down), Some(1));
        assert_eq!(navigate_expose_grid(Some(1), 3, ExposeNavDir::Right), Some(2));
        assert_eq!(navigate_expose_grid(Some(2), 3, ExposeNavDir::Left), Some(1));
        assert_eq!(navigate_expose_grid(Some(1), 3, ExposeNavDir::Up), Some(0));
        assert_eq!(navigate_expose_grid(Some(2), 3, ExposeNavDir::Up), Some(0));
        assert_eq!(navigate_expose_grid(Some(2), 3, ExposeNavDir::Next), Some(0));
        assert_eq!(navigate_expose_grid(Some(0), 3, ExposeNavDir::Prev), Some(2));

        // 4-card 2x2 grid: [0, 1] / [2, 3]
        assert_eq!(navigate_expose_grid(Some(0), 4, ExposeNavDir::Down), Some(2));
        assert_eq!(navigate_expose_grid(Some(1), 4, ExposeNavDir::Down), Some(3));
        assert_eq!(navigate_expose_grid(Some(2), 4, ExposeNavDir::Up), Some(0));
        assert_eq!(navigate_expose_grid(Some(3), 4, ExposeNavDir::Up), Some(1));

        // 5-card pyramid: [0, 1] / [2, 3, 4]
        assert_eq!(navigate_expose_grid(Some(0), 5, ExposeNavDir::Down), Some(2));
        assert_eq!(navigate_expose_grid(Some(1), 5, ExposeNavDir::Down), Some(4));
        assert_eq!(navigate_expose_grid(Some(2), 5, ExposeNavDir::Up), Some(0));
        assert_eq!(navigate_expose_grid(Some(3), 5, ExposeNavDir::Up), Some(1));
        assert_eq!(navigate_expose_grid(Some(4), 5, ExposeNavDir::Up), Some(1));

        // 6-card 2x3 grid: [0, 1, 2] / [3, 4, 5]
        assert_eq!(navigate_expose_grid(Some(1), 6, ExposeNavDir::Down), Some(4));
        assert_eq!(navigate_expose_grid(Some(5), 6, ExposeNavDir::Up), Some(2));

        // 2-card single row: Up/Down stay put, Left/Right swap
        assert_eq!(navigate_expose_grid(Some(0), 2, ExposeNavDir::Up), Some(0));
        assert_eq!(navigate_expose_grid(Some(0), 2, ExposeNavDir::Down), Some(0));
        assert_eq!(navigate_expose_grid(Some(0), 2, ExposeNavDir::Right), Some(1));
        assert_eq!(navigate_expose_grid(Some(1), 2, ExposeNavDir::Left), Some(0));
    }

    #[test]
    fn mouse_and_keyboard_actions_emit_focus_close_and_dismiss() {
        let mut pop = ExposePopup::new();
        pop.set_target(
            "app.editor".into(),
            "Editor".into(),
            None,
            vec![fake_win(101, false), fake_win(202, true), fake_win(303, false)],
        );
        // Initially selects the active window (index 1 -> HWND 202)
        assert_eq!(pop.selected_index(), Some(1));

        // Enter focuses selected window
        assert_eq!(
            pop.on_key_down(VK_RETURN.0, false),
            (false, Some(ExposeAction::FocusWindow(202)))
        );
        // Up from bottom-left (1) goes to top (0), Space focuses 101
        assert_eq!(pop.on_key_down(VK_UP.0, false), (true, None));
        assert_eq!(pop.selected_index(), Some(0));
        assert_eq!(
            pop.on_key_down(VK_SPACE.0, false),
            (false, Some(ExposeAction::FocusWindow(101)))
        );
        // Esc dismisses
        assert_eq!(
            pop.on_key_down(VK_ESCAPE.0, false),
            (false, Some(ExposeAction::Dismiss))
        );

        // Settle open_anim before settled-layout mouse hit tests
        pop.open_anim.snap(1.0);

        let layouts = compute_expose_layouts(3, 0);
        // Clicking card 2 body focuses 303
        let c2 = layouts[2].card_rect;
        let cx = (c2.left + c2.right) * 0.5;
        let cy = (c2.top + c2.bottom) * 0.5;
        assert!(pop.on_mouse_down(cx, cy));
        assert_eq!(pop.on_mouse_up(cx, cy), Some(ExposeAction::FocusWindow(303)));

        // Hover card 1 until its × close button becomes visible, then clicking × emits CloseWindow(202)
        let x1 = layouts[1].close_rect;
        let xx = (x1.left + x1.right) * 0.5;
        let xy = (x1.top + x1.bottom) * 0.5;
        assert!(pop.on_mouse_move(xx, xy));
        for _ in 0..40 {
            pop.tick(1.0 / 60.0);
        }
        assert!(pop.on_mouse_down(xx, xy));
        assert_eq!(pop.on_mouse_up(xx, xy), Some(ExposeAction::CloseWindow(202)));

        // Clicking empty transparent space between top card and left edge dismisses
        assert!(!pop.on_mouse_down(4.0, 4.0));
        assert_eq!(pop.on_mouse_up(4.0, 4.0), Some(ExposeAction::Dismiss));
    }

    #[test]
    fn hit_test_matches_animated_rects_across_fan_out_progress() {
        let mut pop = ExposePopup::new();
        pop.set_target(
            "app.anim".into(),
            "Anim".into(),
            None,
            vec![
                fake_win(10, false),
                fake_win(20, true),
                fake_win(30, false),
                fake_win(40, false),
            ],
        );
        let (w_i, h_i) = pop.desired_size();
        let (w, h) = (w_i as f32, h_i as f32);

        for t in [0.0_f32, 0.35, 0.7, 1.0] {
            pop.open_anim.snap(t);
            let anim_layouts = compute_animated_expose_layouts(4, 0, w, h, t);
            for (idx, layout) in anim_layouts.iter().enumerate() {
                let cx = (layout.card_rect.left + layout.card_rect.right) * 0.5;
                let cy = (layout.card_rect.top + layout.card_rect.bottom) * 0.5;
                assert_eq!(
                    pop.hit_test(cx, cy),
                    Some(ExposeHit::Card(idx)),
                    "card hit mismatch at t={t}, idx={idx}"
                );

                let xx = (layout.close_rect.left + layout.close_rect.right) * 0.5;
                let xy = (layout.close_rect.top + layout.close_rect.bottom) * 0.5;
                pop.cards[idx].focus_t = 0.0;
                assert_eq!(
                    pop.hit_test(xx, xy),
                    Some(ExposeHit::Card(idx)),
                    "invisible close button must not hit CloseButton at t={t}, idx={idx}"
                );
                pop.cards[idx].focus_t = 1.0;
                assert_eq!(
                    pop.hit_test(xx, xy),
                    Some(ExposeHit::CloseButton(idx)),
                    "visible close button hit mismatch at t={t}, idx={idx}"
                );
                pop.cards[idx].focus_t = 0.0;
            }
        }

        // At t = 0.0 (shifted down + scaled inward), the top-left corner of settled card 0
        // is outside the animated card 0 and must NOT falsely hit card 0.
        pop.open_anim.snap(0.0);
        let settled = compute_expose_layouts(4, 0);
        assert_eq!(
            pop.hit_test(settled[0].card_rect.left + 1.0, settled[0].card_rect.top + 1.0),
            None
        );
    }

    #[test]
    fn invisible_close_button_does_not_close_window_until_visible() {
        let mut pop = ExposePopup::new();
        pop.set_target(
            "app.close".into(),
            "CloseTest".into(),
            None,
            vec![fake_win(101, true), fake_win(202, false)],
        );
        pop.open_anim.snap(1.0);
        let layouts = compute_expose_layouts(2, 0);
        let c1_close = layouts[1].close_rect;
        let cx = (c1_close.left + c1_close.right) * 0.5;
        let cy = (c1_close.top + c1_close.bottom) * 0.5;

        // Card 1 is unselected (`focus_t == 0.0`): clicking its invisible × zone focuses, never closes!
        assert_eq!(pop.cards[1].focus_t, 0.0);
        assert!(pop.on_mouse_down(cx, cy));
        assert_eq!(pop.on_mouse_up(cx, cy), Some(ExposeAction::FocusWindow(202)));

        // Once card 1 is selected/hovered and animation reveals × (`focus_t > 0.05`), clicking closes!
        for _ in 0..40 {
            pop.tick(1.0 / 60.0);
        }
        assert!(pop.close_button_visible(1));
        assert!(pop.on_mouse_down(cx, cy));
        assert_eq!(pop.on_mouse_up(cx, cy), Some(ExposeAction::CloseWindow(202)));
    }

    #[test]
    fn unified_selection_prevents_dual_highlights_and_survives_live_refresh() {
        let mut pop = ExposePopup::new();
        pop.set_target(
            "app.multi".into(),
            "Multi".into(),
            None,
            vec![fake_win(101, true), fake_win(202, false), fake_win(303, false)],
        );
        pop.open_anim.snap(1.0);

        // Hover card 0 with mouse
        let layouts = compute_expose_layouts(3, 0);
        let c0 = layouts[0].card_rect;
        let m0 = ((c0.left + c0.right) * 0.5, (c0.top + c0.bottom) * 0.5);
        assert!(pop.on_mouse_move(m0.0, m0.1));
        assert_eq!(pop.selected_index(), Some(0));

        // Move selection via keyboard (Down -> card 1) while mouse stays parked on card 0
        assert_eq!(pop.on_key_down(VK_DOWN.0, false), (true, None));
        assert_eq!(pop.selected_index(), Some(1));
        assert_eq!(pop.hovered, None);

        // Step animations to settle: ONLY card 1 has focus_t == 1.0 (zero competing highlights)
        for _ in 0..80 {
            pop.tick(1.0 / 60.0);
        }
        assert!(pop.cards[0].focus_t < 0.01);
        assert!((pop.cards[1].focus_t - 1.0).abs() < 0.01);
        assert!(pop.cards[2].focus_t < 0.01);

        // Repeated identical mouse_pos (no real pointer delta) does not steal keyboard selection
        assert!(!pop.on_mouse_move(m0.0, m0.1));
        assert_eq!(pop.selected_index(), Some(1));

        // Slow 1-physical-pixel moves at 200% DPI (0.5 DIP increments) ARE accepted cleanly
        assert!(pop.on_mouse_move(m0.0 + 0.5, m0.1));
        assert_eq!(pop.selected_index(), Some(0));

        // Move keyboard selection back to card 1 before live refresh check
        assert_eq!(pop.on_key_down(VK_DOWN.0, false), (true, None));
        assert_eq!(pop.selected_index(), Some(1));

        // Live refresh via set_target preserves keyboard-selected HWND (202), even after card 0 closes!
        pop.set_target(
            "app.multi".into(),
            "Multi".into(),
            None,
            vec![fake_win(202, false), fake_win(303, false)],
        );
        assert_eq!(pop.selected_index(), Some(0));
        assert_eq!(pop.cards[0].info.hwnd.0 as isize, 202);
        assert_eq!(pop.hovered, None);
    }

    #[test]
    fn dwm_inward_pixel_rounding_never_bleeds_into_outer_selection_ring() {
        let layouts = compute_expose_layouts(6, 0);
        let tricky_scales = [625.0_f32 / 1056.0, 0.5, 0.73, 1.0, 1.25, 1.5, 1.75];

        for scale in tricky_scales {
            for l in &layouts {
                let rc = safe_aspect_fit_rect_px(l.dwm_slot, 1920, 1080, scale);
                let slot_l_in = (l.dwm_slot.left * scale).ceil() as i32;
                let slot_t_in = (l.dwm_slot.top * scale).ceil() as i32;
                let slot_r_in = (l.dwm_slot.right * scale).floor() as i32;
                let slot_b_in = (l.dwm_slot.bottom * scale).floor() as i32;

                assert!(rc.left >= slot_l_in, "left bleed at scale={scale}");
                assert!(rc.top >= slot_t_in, "top bleed at scale={scale}");
                assert!(rc.right <= slot_r_in, "right bleed at scale={scale}");
                assert!(rc.bottom <= slot_b_in, "bottom bleed at scale={scale}");

                // Strictly inside the card's outer border (where the 3.0 DIP ring begins)
                let ring_inner_l = (l.card_rect.left * scale).ceil() as i32;
                let ring_inner_t = (l.card_rect.top * scale).ceil() as i32;
                let ring_inner_r = (l.card_rect.right * scale).floor() as i32;
                let ring_inner_b = (l.card_rect.bottom * scale).floor() as i32;
                assert!(rc.left > ring_inner_l, "touches left ring at scale={scale}");
                assert!(rc.top > ring_inner_t, "touches top ring at scale={scale}");
                assert!(rc.right < ring_inner_r, "touches right ring at scale={scale}");
                assert!(rc.bottom < ring_inner_b, "touches bottom ring at scale={scale}");
            }
        }
    }

    #[test]
    fn narrow_viewport_scaling_and_animation_clamp_never_panic() {
        let layouts = compute_expose_layouts(6, 4);
        let (w, h) = desired_size_for(6, 4);
        for open_val in [-0.2_f32, 0.0, 0.25, 0.5, 1.0, 1.15] {
            for dpi in [0.5_f32, 0.75, 1.0, 1.5, 2.0, 3.0] {
                for l in &layouts {
                    let anim = animated_rect(l.dwm_slot, w as f32, h as f32, open_val);
                    let clamped = clamp_rect_to_bounds(anim, w as f32, h as f32);
                    let rc = safe_aspect_fit_rect_px(clamped, 1920, 1080, dpi);
                    assert!(rc.right > rc.left);
                    assert!(rc.bottom > rc.top);
                }
            }
        }
        // Extreme degenerate 0-sized slot still produces a valid non-panicking RECT
        let rc = safe_aspect_fit_rect_px(rect_f(0.0, 0.0, 0.0, 0.0), 0, 0, 0.5);
        assert!(rc.right > rc.left);
        assert!(rc.bottom > rc.top);
    }
}
