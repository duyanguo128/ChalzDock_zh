use crate::config::AppConfig;
use crate::gfx::dcomp::{
    point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext, GlassButtonStyle,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::gfx::spring::Spring;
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

pub const MAX_PREVIEW_CARDS: usize = 4;

const CARD_W: f32 = 232.0;
const CARD_H: f32 = 172.0;
const CARD_GAP: f32 = 10.0;
const OUTER_PAD: f32 = 10.0;
const OVERFLOW_FOOTER_H: f32 = 22.0;
const CARD_HEADER_H: f32 = 30.0;
const ACTION_BAR_H: f32 = 28.0;
const ACTION_BAR_CAPSULE_H: f32 = 24.0;
const SLOT_INSET: f32 = 8.0;

#[derive(Debug, Clone)]
pub struct PreviewWindowInfo {
    pub hwnd: HWND,
    pub title: String,
    pub is_active: bool,
    pub is_minimized: bool,
    pub is_topmost: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewAction {
    FocusWindow(isize),
    ToggleAlwaysOnTop(isize),
    SnapLeft(isize),
    SnapRight(isize),
    MinimizeWindow(isize),
    CloseWindow(isize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewHit {
    CardBody(usize),
    PinButton(usize),
    SnapLeftButton(usize),
    SnapRightButton(usize),
    MinimizeButton(usize),
    CloseButton(usize),
}

impl PreviewHit {
    fn card_index(self) -> usize {
        match self {
            Self::CardBody(i)
            | Self::PinButton(i)
            | Self::SnapLeftButton(i)
            | Self::SnapRightButton(i)
            | Self::MinimizeButton(i)
            | Self::CloseButton(i) => i,
        }
    }

    fn with_card_index(self, idx: usize) -> Self {
        match self {
            Self::CardBody(_) => Self::CardBody(idx),
            Self::PinButton(_) => Self::PinButton(idx),
            Self::SnapLeftButton(_) => Self::SnapLeftButton(idx),
            Self::SnapRightButton(_) => Self::SnapRightButton(idx),
            Self::MinimizeButton(_) => Self::MinimizeButton(idx),
            Self::CloseButton(_) => Self::CloseButton(idx),
        }
    }

    fn action_button_index(self) -> Option<usize> {
        match self {
            Self::CardBody(_) => None,
            Self::PinButton(_) => Some(0),
            Self::SnapLeftButton(_) => Some(1),
            Self::SnapRightButton(_) => Some(2),
            Self::MinimizeButton(_) => Some(3),
            Self::CloseButton(_) => Some(4),
        }
    }

    fn into_action(self, hwnd: HWND) -> PreviewAction {
        let raw = hwnd.0 as isize;
        match self {
            Self::CardBody(_) => PreviewAction::FocusWindow(raw),
            Self::PinButton(_) => PreviewAction::ToggleAlwaysOnTop(raw),
            Self::SnapLeftButton(_) => PreviewAction::SnapLeft(raw),
            Self::SnapRightButton(_) => PreviewAction::SnapRight(raw),
            Self::MinimizeButton(_) => PreviewAction::MinimizeWindow(raw),
            Self::CloseButton(_) => PreviewAction::CloseWindow(raw),
        }
    }
}

struct PreviewCardSlot {
    info: PreviewWindowInfo,
    thumb_handle: Option<isize>,
    thumb_registered: bool,
    last_rc_dest: Option<RECT>,
    last_opacity: Option<u8>,
    hover_t: f32,
    bar_hover_t: f32,
    bar_press_t: f32,
    action_hover_t: [f32; 5],
}

struct PreviewTextFormats {
    title: IDWriteTextFormat,
    muted: IDWriteTextFormat,
    badge: IDWriteTextFormat,
}

impl PreviewTextFormats {
    fn new(gfx: &GfxContext) -> windows::core::Result<Self> {
        Ok(Self {
            title: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            muted: gfx.create_text_format(10.5, FontWeight::Normal, TextAlign::Center, false)?,
            badge: gfx.create_text_format(10.0, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }
}

pub struct WindowPreviewPopup {
    app_id: Option<String>,
    app_name: String,
    app_icon_raw: Option<RawIcon>,
    app_icon_bmp: Option<ID2D1Bitmap1>,
    app_icon_dc_ptr: usize,
    app_icon_dirty: bool,
    cards: Vec<PreviewCardSlot>,
    overflow_count: usize,
    vertical_dock: bool,
    last_host_hwnd: Option<HWND>,
    last_dpi_scale: f32,
    thumbnails_dirty: bool,
    open_anim: Spring,
    ticked_this_frame: bool,
    mouse_pos: Option<(f32, f32)>,
    hovered: Option<PreviewHit>,
    pressed: Option<PreviewHit>,
    formats: Option<PreviewTextFormats>,
}

impl Default for WindowPreviewPopup {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WindowPreviewPopup {
    fn drop(&mut self) {
        self.unregister_all_thumbnails();
    }
}

impl WindowPreviewPopup {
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
            vertical_dock: false,
            last_host_hwnd: None,
            last_dpi_scale: 1.0,
            thumbnails_dirty: false,
            open_anim: Spring::liquid_morph(0.0),
            ticked_this_frame: false,
            mouse_pos: None,
            hovered: None,
            pressed: None,
            formats: None,
        }
    }

    pub fn app_id(&self) -> Option<&str> {
        self.app_id.as_deref()
    }

    pub fn window_count(&self) -> usize {
        self.cards.len() + self.overflow_count
    }

    pub fn set_target(
        &mut self,
        app_id: String,
        app_name: String,
        app_icon: Option<RawIcon>,
        windows: Vec<PreviewWindowInfo>,
        vertical_dock: bool,
    ) {
        let app_changed = self.app_id.as_deref() != Some(app_id.as_str());
        let overflow_count = windows.len().saturating_sub(MAX_PREVIEW_CARDS);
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
        }

        // Preserve still-valid DWM thumbnail handles when refreshing the same app to avoid flicker,
        // and immediately unregister every handle that is no longer displayed.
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
                    });
                }
            }
        }

        let mut next_cards = Vec::with_capacity(windows.len().min(MAX_PREVIEW_CARDS));
        for info in windows.into_iter().take(MAX_PREVIEW_CARDS) {
            let mut thumb_handle = None;
            let mut thumb_registered = false;
            let mut last_rc_dest = None;
            let mut last_opacity = None;
            if let Some(pos) = reused_handles.iter().position(|r| r.hwnd == info.hwnd) {
                let reused = reused_handles.swap_remove(pos);
                thumb_handle = Some(reused.handle);
                thumb_registered = reused.registered;
                last_rc_dest = reused.last_rc_dest;
                last_opacity = reused.last_opacity;
            }
            next_cards.push(PreviewCardSlot {
                info,
                thumb_handle,
                thumb_registered,
                last_rc_dest,
                last_opacity,
                hover_t: 0.0,
                bar_hover_t: 0.0,
                bar_press_t: 0.0,
                action_hover_t: [0.0; 5],
            });
        }

        // Unregister any leftover handles from windows that closed or fell past MAX_PREVIEW_CARDS.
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
        self.vertical_dock = vertical_dock;
        self.mouse_pos = None;
        self.hovered = None;
        self.pressed = preserved_press.and_then(|(hwnd, hit)| {
            self.cards
                .iter()
                .position(|slot| slot.info.hwnd == hwnd)
                .map(|idx| hit.with_card_index(idx))
        });
        self.thumbnails_dirty = true;

        if app_changed {
            self.open_anim = Spring::liquid_morph(0.25);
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
        self.mouse_pos = None;
        self.hovered = None;
        self.pressed = None;
    }

    pub fn desired_size(&self) -> (i32, i32) {
        desired_size_for(self.cards.len(), self.overflow_count, self.vertical_dock)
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
        let opacity = (self.open_anim.value.clamp(0.0, 1.0) * 255.0).round() as u8;
        let count = self.cards.len();
        let vertical = self.vertical_dock;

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

            if sz.cx <= 0 || sz.cy <= 0 {
                // Keep unregistered-fallback rendering active if source has no live surface.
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

            let card_rect = card_rect_for(idx, count, vertical);
            let slot_rect = thumbnail_slot_rect(card_rect);
            let rc_dest = compute_aspect_fit_rect_px(slot_rect, sz.cx, sz.cy, dpi_scale);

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
                    fVisible: true.into(),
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
            if (self.open_anim.value - before).abs() > 0.001 {
                self.thumbnails_dirty = true;
                active = true;
            }
        }

        let alpha = 1.0 - (-18.0 * dt).exp();
        for (idx, card) in self.cards.iter_mut().enumerate() {
            let target_card = match self.hovered {
                Some(hit) if hit.card_index() == idx => 1.0,
                _ => 0.0,
            };
            let hovered_btn = match self.hovered {
                Some(hit) if hit.card_index() == idx => hit.action_button_index(),
                _ => None,
            };
            let target_bar = if hovered_btn.is_some() { 1.0 } else { 0.0 };
            let target_press = match self.pressed {
                Some(hit) if hit.card_index() == idx && hit.action_button_index().is_some() => 1.0,
                _ => 0.0,
            };
            if step_lerp(&mut card.hover_t, target_card, alpha) {
                active = true;
            }
            if step_lerp(&mut card.bar_hover_t, target_bar, alpha) {
                active = true;
            }
            if step_lerp(&mut card.bar_press_t, target_press, alpha) {
                active = true;
            }
            for (b_idx, btn_t) in card.action_hover_t.iter_mut().enumerate() {
                let target_btn = if hovered_btn == Some(b_idx) { 1.0 } else { 0.0 };
                if step_lerp(btn_t, target_btn, alpha) {
                    active = true;
                }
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
            self.formats = PreviewTextFormats::new(gfx).ok();
        }
        self.ensure_icon_bitmap(gfx, surface);

        surface.begin_draw();

        if self.cards.is_empty() || width <= 2.0 || height <= 2.0 {
            surface.end_draw();
            return;
        }

        let tokens = ThemeTokens::from_config(cfg);
        let open_t = self.open_anim.value.clamp(0.0, 1.0);
        let base_alpha = if cfg.acrylic_backdrop {
            0.22
        } else {
            cfg.dock_opacity.clamp(0.46, 0.90)
        };
        let radius = if cfg.acrylic_backdrop { 12.0 } else { 16.0 };
        let outer_rect = rect_f(0.0, 0.0, width, height);

        surface.draw_themed_glass(
            cfg,
            SurfaceRole::DenseOverlay,
            outer_rect,
            radius,
            (base_alpha * open_t).max(0.16),
            false,
        );

        let count = self.cards.len();
        let vertical = self.vertical_dock;

        for (idx, card) in self.cards.iter().enumerate() {
            let card_r = card_rect_for(idx, count, vertical);
            let slot_r = thumbnail_slot_rect(card_r);
            let hovered = card.hover_t > 0.35;
            let active = card.info.is_active;
            let topmost = card.info.is_topmost;

            // Card container surface (recessed obsidian well / Liquid Glass card, platinum rim on hover)
            if tokens.is_liquid {
                surface.draw_themed_card(cfg, card_r, 12.0, hovered);
                if active || card.hover_t > 0.01 {
                    let rim_a = if active {
                        0.34 + 0.16 * card.hover_t
                    } else {
                        0.28 * card.hover_t
                    };
                    surface.stroke_rounded_rect(
                        inset_rect(card_r, 0.5),
                        11.5,
                        1.0,
                        (0.92, 0.94, 0.98, rim_a * open_t),
                    );
                }
            } else {
                let fill_a = (0.64 + 0.14 * card.hover_t + if active { 0.06 } else { 0.0 }) * open_t;
                surface.fill_rounded_rect(card_r, 12.0, (0.094, 0.094, 0.106, fill_a));
                let rim_a = if active {
                    0.26 + 0.18 * card.hover_t
                } else {
                    0.09 + 0.28 * card.hover_t
                };
                surface.stroke_rounded_rect(
                    inset_rect(card_r, 0.5),
                    11.5,
                    1.0,
                    (0.894, 0.894, 0.906, rim_a * open_t),
                );
            }

            // Card header (30px): 16x16 app icon + full readable title (or hovered action label) + right-side badges
            let icon_r = rect_f(card_r.left + 9.0, card_r.top + 7.0, 16.0, 16.0);
            if let Some(ref bmp) = self.app_icon_bmp {
                surface.draw_bitmap(bmp, icon_r, open_t);
            } else {
                surface.fill_rounded_rect(icon_r, 4.0, (1.0, 1.0, 1.0, 0.12 * open_t));
                if let Some(ref fmts) = self.formats {
                    let initial = self.app_name.chars().next().unwrap_or('•').to_string();
                    surface.draw_text(
                        &initial,
                        &fmts.badge,
                        icon_r,
                        scale_alpha(tokens.text_primary, open_t),
                    );
                }
            }

            // Right-side indicator badges (active dot + luminous amber/platinum mini pin when topmost)
            let mut badges_left = card_r.right - 9.0;
            let header_cy = card_r.top + CARD_HEADER_H * 0.5;
            if active {
                let dot_cx = badges_left - 3.5;
                surface.fill_ellipse(dot_cx, header_cy, 4.5, 4.5, (1.0, 1.0, 1.0, 0.16 * open_t));
                surface.fill_ellipse(dot_cx, header_cy, 2.3, 2.3, (0.94, 0.96, 1.0, 0.96 * open_t));
                badges_left -= 12.0;
            }
            if topmost {
                let pin_cx = badges_left - 4.5;
                surface.fill_ellipse(
                    pin_cx,
                    header_cy,
                    5.5,
                    5.5,
                    (0.96, 0.62, 0.04, 0.22 * open_t),
                );
                draw_mini_pin_badge(surface, pin_cx, header_cy, (1.0, 0.80, 0.34, 0.98 * open_t));
                badges_left -= 14.0;
            }

            let hovered_btn = match self.hovered {
                Some(hit) if hit.card_index() == idx => hit.action_button_index(),
                _ => None,
            };
            let title_x = card_r.left + 31.0;
            let title_w = (badges_left - title_x - 4.0).max(20.0);
            let title_r = rect_f(title_x, card_r.top + 5.0, title_w, 20.0);
            let (header_str, header_ink) = match hovered_btn {
                Some(0) => (
                    if topmost {
                        "Unpin from Top"
                    } else {
                        "Always on Top"
                    },
                    if topmost {
                        (1.0, 0.86, 0.56, 0.98)
                    } else {
                        (0.97, 0.98, 1.0, 0.98)
                    },
                ),
                Some(1) => ("Snap Left", (0.97, 0.98, 1.0, 0.98)),
                Some(2) => ("Snap Right", (0.97, 0.98, 1.0, 0.98)),
                Some(3) => ("Minimize", (0.97, 0.98, 1.0, 0.98)),
                Some(4) => ("Close", (1.0, 0.80, 0.82, 0.98)),
                _ => {
                    let s = if card.info.title.trim().is_empty() {
                        self.app_name.as_str()
                    } else {
                        card.info.title.as_str()
                    };
                    let ink = if active || hovered {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    };
                    (s, ink)
                }
            };
            if let Some(ref fmts) = self.formats {
                surface.draw_text_themed(
                    cfg,
                    header_str,
                    &fmts.title,
                    title_r,
                    scale_alpha(header_ink, open_t),
                );
            }

            // Recessed thumbnail well (strictly inside y = card.top + 32 .. card.bottom - 34)
            let well_fill = if tokens.is_liquid {
                (0.04, 0.06, 0.10, 0.48 * open_t)
            } else {
                (0.04, 0.045, 0.055, 0.72 * open_t)
            };
            surface.fill_rounded_rect(slot_r, 8.0, well_fill);
            surface.stroke_rounded_rect(
                inset_rect(slot_r, 0.5),
                7.5,
                0.85,
                (1.0, 1.0, 1.0, (0.07 + 0.06 * card.hover_t) * open_t),
            );

            // Graceful fallback when DWM thumbnail is unavailable (elevated/protected/minimized-without-surface)
            if !card.thumb_registered {
                let slot_cx = (slot_r.left + slot_r.right) * 0.5;
                let slot_cy = (slot_r.top + slot_r.bottom) * 0.5 - 10.0;
                let fb_icon = rect_f(slot_cx - 14.0, slot_cy - 14.0, 28.0, 28.0);
                if let Some(ref bmp) = self.app_icon_bmp {
                    surface.draw_bitmap(bmp, fb_icon, 0.88 * open_t);
                } else {
                    draw_window_placeholder_glyph(
                        surface,
                        slot_cx,
                        slot_cy,
                        scale_alpha(tokens.text_muted, open_t),
                    );
                }
                if let Some(ref fmts) = self.formats {
                    let msg = if card.info.is_minimized {
                        "Minimized"
                    } else {
                        "Preview unavailable"
                    };
                    let lbl_r = rect_f(
                        slot_r.left + 8.0,
                        slot_cy + 18.0,
                        slot_r.right - slot_r.left - 16.0,
                        18.0,
                    );
                    surface.draw_text_themed(
                        cfg,
                        msg,
                        &fmts.muted,
                        lbl_r,
                        scale_alpha(tokens.text_muted, open_t),
                    );
                }
            }

            // Bottom Liquid Glass 5-button Action Toolbar (completely outside DWM thumbnail rect)
            self.render_card_action_bar(surface, cfg, card_r, card, open_t);
        }

        // Compact overflow footer hint when an app has more than MAX_PREVIEW_CARDS windows
        if self.overflow_count > 0 {
            if let Some(ref fmts) = self.formats {
                let label = if self.overflow_count == 1 {
                    "+1 more window".to_string()
                } else {
                    format!("+{} more windows", self.overflow_count)
                };
                let footer_r = rect_f(
                    OUTER_PAD,
                    (height - OVERFLOW_FOOTER_H - 4.0).max(0.0),
                    (width - OUTER_PAD * 2.0).max(20.0),
                    OVERFLOW_FOOTER_H,
                );
                surface.draw_text_themed(
                    cfg,
                    &label,
                    &fmts.muted,
                    footer_r,
                    scale_alpha(tokens.text_muted, open_t),
                );
            }
        }

        surface.end_draw();
    }

    pub fn on_mouse_move(&mut self, x: f32, y: f32) -> bool {
        self.mouse_pos = Some((x, y));
        let next = self.hit_test(x, y);
        if next != self.hovered {
            self.hovered = next;
            true
        } else {
            false
        }
    }

    pub fn on_mouse_down(&mut self, x: f32, y: f32) -> bool {
        self.mouse_pos = Some((x, y));
        let hit = self.hit_test(x, y);
        self.hovered = hit;
        self.pressed = hit;
        hit.is_some()
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32) -> Option<PreviewAction> {
        self.mouse_pos = Some((x, y));
        let released = self.hit_test(x, y);
        self.hovered = released;
        let pressed = self.pressed.take()?;
        if released != Some(pressed) {
            return None;
        }
        self.cards
            .get(pressed.card_index())
            .map(|c| pressed.into_action(c.info.hwnd))
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let had_state =
            self.mouse_pos.is_some() || self.hovered.is_some() || self.pressed.is_some();
        self.mouse_pos = None;
        self.hovered = None;
        self.pressed = None;
        had_state
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<PreviewHit> {
        let count = self.cards.len();
        if count == 0 {
            return None;
        }
        let vertical = self.vertical_dock;
        for idx in 0..count {
            let card_r = card_rect_for(idx, count, vertical);
            if !point_in_rect(x, y, card_r) {
                continue;
            }
            if let Some(btn_idx) = action_bar_hit_index(card_r, x, y) {
                return Some(match btn_idx {
                    0 => PreviewHit::PinButton(idx),
                    1 => PreviewHit::SnapLeftButton(idx),
                    2 => PreviewHit::SnapRightButton(idx),
                    3 => PreviewHit::MinimizeButton(idx),
                    _ => PreviewHit::CloseButton(idx),
                });
            }
            return Some(PreviewHit::CardBody(idx));
        }
        None
    }

    fn render_card_action_bar(
        &self,
        surface: &CompositionSurface,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        card: &PreviewCardSlot,
        open_t: f32,
    ) {
        let bar_r = action_bar_rect(card_r);
        let seg_rects = card_action_button_rects(card_r);
        let bar_w = bar_r.right - bar_r.left;
        let bar_h = bar_r.bottom - bar_r.top;
        let bar_rad = bar_h * 0.5;
        let hov_t = card.bar_hover_t.clamp(0.0, 1.0);
        let press_t = card.bar_press_t.clamp(0.0, 1.0);

        surface.draw_glass_button_capsule(
            cfg,
            bar_r,
            bar_rad,
            GlassButtonStyle::DarkGlass,
            hov_t,
            press_t,
            open_t,
        );

        let scale = 1.0 + 0.025 * hov_t - 0.020 * press_t;
        let bcx = (bar_r.left + bar_r.right) * 0.5;
        let bcy = (bar_r.top + bar_r.bottom) * 0.5;
        let sw = bar_w * scale;
        let sh = bar_h * scale;
        let scaled_bar = rect_f(bcx - sw * 0.5, bcy - sh * 0.5, sw, sh);
        let scaled_rad = (bar_rad * scale).clamp(0.0, sh * 0.5);

        let scale_x = |x: f32| bcx + (x - bcx) * scale;

        // Per-segment highlights (topmost active pill + hover sheen) clipped cleanly inside the capsule
        let clipped = surface.push_rounded_clip(scaled_bar, scaled_rad);
        for (seg_idx, seg_r) in seg_rects.iter().enumerate() {
            let sl = if seg_idx == 0 {
                scaled_bar.left
            } else {
                scale_x(seg_r.left)
            };
            let sr = if seg_idx == 4 {
                scaled_bar.right
            } else {
                scale_x(seg_r.right)
            };
            let s_rect = D2D_RECT_F {
                left: sl,
                top: scaled_bar.top,
                right: sr,
                bottom: scaled_bar.bottom,
            };

            if seg_idx == 0 && card.info.is_topmost {
                surface.fill_rounded_rect(
                    s_rect,
                    0.0,
                    (0.96, 0.62, 0.04, (0.26 + 0.10 * card.action_hover_t[0]) * open_t),
                );
            }

            let seg_hov = card.action_hover_t[seg_idx].clamp(0.0, 1.0);
            if seg_hov > 0.01 {
                let col = if seg_idx == 4 {
                    (0.92, 0.28, 0.30, 0.28 * seg_hov * open_t)
                } else if seg_idx == 0 && card.info.is_topmost {
                    (0.98, 0.74, 0.22, 0.14 * seg_hov * open_t)
                } else {
                    (1.0, 1.0, 1.0, 0.13 * seg_hov * open_t)
                };
                surface.fill_rounded_rect(s_rect, 0.0, col);
            }
        }
        if clipped {
            surface.pop_rounded_clip();
        }

        // 4 delicate 1px vertical glass hairlines separating the 5 buttons
        for seg_r in seg_rects.iter().take(4) {
            let split_x = scale_x(seg_r.right);
            surface.draw_line(
                split_x,
                scaled_bar.top + 5.0,
                split_x,
                scaled_bar.bottom - 5.0,
                1.0,
                (1.0, 1.0, 1.0, 0.14 * open_t),
            );
        }

        // 5 icon-only vector glyphs (per DESIGN.md Rule #2)
        for (seg_idx, seg_r) in seg_rects.iter().enumerate() {
            let seg_hov = card.action_hover_t[seg_idx].clamp(0.0, 1.0);
            let cx = scale_x((seg_r.left + seg_r.right) * 0.5);
            let cy = bcy;
            match seg_idx {
                0 => {
                    let col = if card.info.is_topmost {
                        (1.0, 0.82, 0.34, 0.98 * open_t)
                    } else {
                        (
                            0.86 + 0.10 * seg_hov,
                            0.88 + 0.10 * seg_hov,
                            0.94 + 0.05 * seg_hov,
                            (0.76 + 0.22 * seg_hov) * open_t,
                        )
                    };
                    draw_pin_glyph(surface, cx, cy, card.info.is_topmost, col);
                }
                1 => {
                    let col = (
                        0.86 + 0.10 * seg_hov,
                        0.88 + 0.10 * seg_hov,
                        0.94 + 0.05 * seg_hov,
                        (0.76 + 0.22 * seg_hov) * open_t,
                    );
                    draw_snap_glyph(surface, cx, cy, true, col);
                }
                2 => {
                    let col = (
                        0.86 + 0.10 * seg_hov,
                        0.88 + 0.10 * seg_hov,
                        0.94 + 0.05 * seg_hov,
                        (0.76 + 0.22 * seg_hov) * open_t,
                    );
                    draw_snap_glyph(surface, cx, cy, false, col);
                }
                3 => {
                    let col = (
                        0.86 + 0.10 * seg_hov,
                        0.88 + 0.10 * seg_hov,
                        0.94 + 0.05 * seg_hov,
                        (0.76 + 0.22 * seg_hov) * open_t,
                    );
                    draw_minimize_glyph(surface, cx, cy, col);
                }
                _ => {
                    let col = if seg_hov > 0.25 {
                        (1.0, 0.95, 0.96, 0.98 * open_t)
                    } else {
                        (0.86, 0.88, 0.94, (0.76 + 0.22 * seg_hov) * open_t)
                    };
                    draw_close_glyph(surface, cx, cy, col);
                }
            }
        }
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

fn grid_dimensions(card_count: usize, vertical_dock: bool) -> (usize, usize) {
    let n = card_count.min(MAX_PREVIEW_CARDS);
    if n == 0 {
        return (0, 0);
    }
    if !vertical_dock {
        (n, 1)
    } else if n <= 2 {
        (1, n)
    } else {
        // 3..=4 windows use a compact 2x2 grid for Left/Right docks so height never overflows screen
        (2, n.div_ceil(2))
    }
}

fn desired_size_for(card_count: usize, overflow_count: usize, vertical_dock: bool) -> (i32, i32) {
    let (cols, rows) = grid_dimensions(card_count, vertical_dock);
    if cols == 0 || rows == 0 {
        return (0, 0);
    }
    let w = OUTER_PAD * 2.0 + cols as f32 * CARD_W + (cols - 1) as f32 * CARD_GAP;
    let footer = if overflow_count > 0 {
        OVERFLOW_FOOTER_H
    } else {
        0.0
    };
    let h = OUTER_PAD * 2.0 + rows as f32 * CARD_H + (rows - 1) as f32 * CARD_GAP + footer;
    (w.round() as i32, h.round() as i32)
}

fn card_rect_for(index: usize, card_count: usize, vertical_dock: bool) -> D2D_RECT_F {
    let (cols, _) = grid_dimensions(card_count, vertical_dock);
    let cols = cols.max(1);
    let col = index % cols;
    let row = index / cols;
    let x = OUTER_PAD + col as f32 * (CARD_W + CARD_GAP);
    let y = OUTER_PAD + row as f32 * (CARD_H + CARD_GAP);
    rect_f(x, y, CARD_W, CARD_H)
}

fn action_bar_rect(card_r: D2D_RECT_F) -> D2D_RECT_F {
    let strip_top = card_r.bottom - ACTION_BAR_H;
    let bar_y = strip_top + (ACTION_BAR_H - ACTION_BAR_CAPSULE_H) * 0.5;
    let bar_w = (card_r.right - card_r.left - SLOT_INSET * 2.0).max(0.0);
    rect_f(card_r.left + SLOT_INSET, bar_y, bar_w, ACTION_BAR_CAPSULE_H)
}

/// Shared 5-segment GlassButtonGroup bounds `[Pin, SnapLeft, SnapRight, Minimize, Close]`
/// used identically for paint, hover sheen, and hit-testing.
fn card_action_button_rects(card: D2D_RECT_F) -> [D2D_RECT_F; 5] {
    let bar = action_bar_rect(card);
    let w = (bar.right - bar.left).max(0.0);
    let h = (bar.bottom - bar.top).max(0.0);
    let s1 = (bar.left + w * 1.0 / 5.0).round();
    let s2 = (bar.left + w * 2.0 / 5.0).round();
    let s3 = (bar.left + w * 3.0 / 5.0).round();
    let s4 = (bar.left + w * 4.0 / 5.0).round();
    [
        rect_f(bar.left, bar.top, (s1 - bar.left).max(0.0), h),
        rect_f(s1, bar.top, (s2 - s1).max(0.0), h),
        rect_f(s2, bar.top, (s3 - s2).max(0.0), h),
        rect_f(s3, bar.top, (s4 - s3).max(0.0), h),
        rect_f(s4, bar.top, (bar.right - s4).max(0.0), h),
    ]
}

/// Resolves which action button `(0..5)` contains `(x, y)` using reverse segment order
/// so exact interior dividers resolve consistently for both hover highlights and clicks.
fn action_bar_hit_index(card_r: D2D_RECT_F, x: f32, y: f32) -> Option<usize> {
    let segs = card_action_button_rects(card_r);
    (0..5).rev().find(|&i| point_in_rect(x, y, segs[i]))
}

fn thumbnail_slot_rect(card_r: D2D_RECT_F) -> D2D_RECT_F {
    D2D_RECT_F {
        left: card_r.left + SLOT_INSET,
        top: card_r.top + CARD_HEADER_H + 2.0,
        right: card_r.right - SLOT_INSET,
        bottom: card_r.bottom - ACTION_BAR_H - 6.0,
    }
}

pub(crate) fn compute_aspect_fit_rect_px(
    slot_logical: D2D_RECT_F,
    src_w: i32,
    src_h: i32,
    dpi_scale: f32,
) -> RECT {
    let dpi = dpi_scale.clamp(0.5, 4.0);
    let dst_l = slot_logical.left * dpi;
    let dst_t = slot_logical.top * dpi;
    let dst_r = slot_logical.right * dpi;
    let dst_b = slot_logical.bottom * dpi;
    let slot_w = (dst_r - dst_l).max(1.0);
    let slot_h = (dst_b - dst_t).max(1.0);

    if src_w <= 0 || src_h <= 0 {
        return RECT {
            left: dst_l.round() as i32,
            top: dst_t.round() as i32,
            right: dst_r.round() as i32,
            bottom: dst_b.round() as i32,
        };
    }

    let sw = src_w as f32;
    let sh = src_h as f32;
    let scale = (slot_w / sw).min(slot_h / sh);
    let fit_w = (sw * scale).clamp(1.0, slot_w);
    let fit_h = (sh * scale).clamp(1.0, slot_h);

    let min_l = dst_l.floor() as i32;
    let min_t = dst_t.floor() as i32;
    let max_r = dst_r.ceil() as i32;
    let max_b = dst_b.ceil() as i32;

    let left = ((dst_l + (slot_w - fit_w) * 0.5).round() as i32).clamp(min_l, max_r - 1);
    let top = ((dst_t + (slot_h - fit_h) * 0.5).round() as i32).clamp(min_t, max_b - 1);
    let right = (left + (fit_w.round() as i32).max(1)).min(max_r);
    let bottom = (top + (fit_h.round() as i32).max(1)).min(max_b);

    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn draw_pin_glyph(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    filled: bool,
    rgba: (f32, f32, f32, f32),
) {
    // Top cap bar
    surface.fill_rounded_rect(rect_f(cx - 2.8, cy - 4.5, 5.6, 1.5), 0.75, rgba);
    if filled {
        surface.fill_rounded_rect(rect_f(cx - 2.0, cy - 3.1, 4.0, 3.9), 0.6, rgba);
    } else {
        surface.draw_line(cx - 1.6, cy - 3.0, cx - 2.0, cy + 0.8, 1.15, rgba);
        surface.draw_line(cx + 1.6, cy - 3.0, cx + 2.0, cy + 0.8, 1.15, rgba);
    }
    // Collar flange + needle point
    surface.draw_line(cx - 3.7, cy + 0.9, cx + 3.7, cy + 0.9, 1.35, rgba);
    surface.draw_line(cx, cy + 1.0, cx, cy + 4.7, 1.3, rgba);
}

fn draw_mini_pin_badge(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    rgba: (f32, f32, f32, f32),
) {
    surface.fill_rounded_rect(rect_f(cx - 2.1, cy - 3.4, 4.2, 1.2), 0.6, rgba);
    surface.fill_rounded_rect(rect_f(cx - 1.4, cy - 2.2, 2.8, 2.7), 0.5, rgba);
    surface.draw_line(cx - 2.7, cy + 0.6, cx + 2.7, cy + 0.6, 1.1, rgba);
    surface.draw_line(cx, cy + 0.7, cx, cy + 3.5, 1.1, rgba);
}

fn draw_snap_glyph(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    left_half: bool,
    rgba: (f32, f32, f32, f32),
) {
    let frame = rect_f(cx - 5.8, cy - 4.2, 11.6, 8.4);
    surface.stroke_rounded_rect(frame, 1.8, 1.15, rgba);
    let fill_x = if left_half { cx - 4.6 } else { cx + 0.4 };
    surface.fill_rounded_rect(rect_f(fill_x, cy - 3.1, 4.2, 6.2), 0.9, rgba);
}

fn draw_minimize_glyph(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    rgba: (f32, f32, f32, f32),
) {
    surface.draw_line(cx - 4.0, cy + 0.4, cx + 4.0, cy + 0.4, 1.45, rgba);
}

fn draw_close_glyph(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    rgba: (f32, f32, f32, f32),
) {
    surface.draw_line(cx - 3.2, cy - 3.2, cx + 3.2, cy + 3.2, 1.35, rgba);
    surface.draw_line(cx + 3.2, cy - 3.2, cx - 3.2, cy + 3.2, 1.35, rgba);
}

fn draw_window_placeholder_glyph(
    surface: &CompositionSurface,
    cx: f32,
    cy: f32,
    rgba: (f32, f32, f32, f32),
) {
    let r = rect_f(cx - 12.0, cy - 9.0, 24.0, 18.0);
    surface.stroke_rounded_rect(r, 3.5, 1.35, rgba);
    surface.draw_line(r.left + 1.0, r.top + 5.0, r.right - 1.0, r.top + 5.0, 1.1, rgba);
    surface.fill_ellipse(r.left + 4.5, r.top + 2.6, 1.0, 1.0, rgba);
    surface.fill_ellipse(r.left + 7.5, r.top + 2.6, 1.0, 1.0, rgba);
}

fn inset_rect(r: D2D_RECT_F, delta: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left + delta,
        top: r.top + delta,
        right: r.right - delta,
        bottom: r.bottom - delta,
    }
}

fn scale_alpha(rgba: (f32, f32, f32, f32), factor: f32) -> (f32, f32, f32, f32) {
    (rgba.0, rgba.1, rgba.2, (rgba.3 * factor).clamp(0.0, 1.0))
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

    fn fake_window(id: isize, active: bool) -> PreviewWindowInfo {
        PreviewWindowInfo {
            hwnd: HWND(id as *mut std::ffi::c_void),
            title: format!("Window {id}"),
            is_active: active,
            is_minimized: false,
            is_topmost: false,
        }
    }

    #[test]
    fn desired_size_covers_one_to_six_windows_horizontal_and_vertical() {
        let mut popup = WindowPreviewPopup::new();
        assert_eq!(popup.desired_size(), (0, 0));

        // Horizontal (Bottom/Top dock)
        let horiz_expected = [
            (1usize, (252, 192)),
            (2, (494, 192)),
            (3, (736, 192)),
            (4, (978, 192)),
            (5, (978, 214)), // capped at 4 cards + 22px overflow footer
            (6, (978, 214)),
        ];
        for (count, expected) in horiz_expected {
            let wins: Vec<_> = (1..=count as isize).map(|i| fake_window(i, i == 1)).collect();
            popup.set_target("app.test".into(), "Test".into(), None, wins, false);
            assert_eq!(popup.desired_size(), expected, "horizontal count={count}");
            assert_eq!(popup.window_count(), count);
        }

        // Vertical (Left/Right dock): 1-2 stack vertically, 3-4 use 2x2 grid capped in height
        let vert_expected = [
            (1usize, (252, 192)),
            (2, (252, 374)),
            (3, (494, 374)),
            (4, (494, 374)),
            (5, (494, 396)),
            (6, (494, 396)),
        ];
        for (count, expected) in vert_expected {
            let wins: Vec<_> = (1..=count as isize).map(|i| fake_window(i, i == 1)).collect();
            popup.set_target("app.vert".into(), "Vert".into(), None, wins, true);
            assert_eq!(popup.desired_size(), expected, "vertical count={count}");
        }
    }

    #[test]
    fn aspect_fit_centers_wide_and_tall_sources_within_physical_slot() {
        let card = card_rect_for(0, 1, false);
        let slot = thumbnail_slot_rect(card); // 216x106 logical -> 324x159 at 1.5x DPI

        // 16:9 widescreen window (1920x1080) inside 324x159 slot -> height-limited (~283x159)
        let wide = compute_aspect_fit_rect_px(slot, 1920, 1080, 1.5);
        let wide_w = wide.right - wide.left;
        let wide_h = wide.bottom - wide.top;
        assert!((wide_h - 159).abs() <= 1, "expected full height, got {wide_h}");
        assert!((wide_w as f32 / wide_h as f32 - 16.0 / 9.0).abs() < 0.03);
        assert!(wide.left >= (slot.left * 1.5).floor() as i32);
        assert!(wide.right <= (slot.right * 1.5).ceil() as i32);

        // Portrait window (600x1200) inside 216x106 slot at 1.0x DPI -> height-limited (53x106), centered horizontally
        let tall = compute_aspect_fit_rect_px(slot, 600, 1200, 1.0);
        assert_eq!(tall.bottom - tall.top, 106);
        assert_eq!(tall.right - tall.left, 53);
        let left_margin = tall.left - slot.left.round() as i32;
        let right_margin = slot.right.round() as i32 - tall.right;
        assert!((left_margin - right_margin).abs() <= 1);
    }

    #[test]
    fn action_buttons_are_inside_card_non_overlapping_and_disjoint_from_thumbnail() {
        let card = card_rect_for(0, 1, false);
        let slot = thumbnail_slot_rect(card);
        let btns = card_action_button_rects(card);

        for (i, r) in btns.iter().enumerate() {
            assert!(r.left >= card.left, "btn {i} left outside card");
            assert!(r.right <= card.right, "btn {i} right outside card");
            assert!(r.top >= card.top, "btn {i} top outside card");
            assert!(r.bottom <= card.bottom, "btn {i} bottom outside card");
            assert!(r.right > r.left && r.bottom > r.top, "btn {i} empty");

            // Strictly disjoint in Y from the DWM thumbnail rect
            assert!(
                r.top > slot.bottom,
                "btn {i} top ({}) must be strictly below thumbnail slot bottom ({})",
                r.top,
                slot.bottom
            );
        }

        // Mutually non-overlapping horizontally and contiguous edge-to-edge
        for pair in btns.windows(2) {
            assert!(
                pair[0].right <= pair[1].left,
                "buttons overlap: {} > {}",
                pair[0].right,
                pair[1].left
            );
            assert!(
                (pair[0].right - pair[1].left).abs() < 0.001,
                "unexpected horizontal gap between buttons"
            );
        }
    }

    #[test]
    fn press_and_release_hit_testing_emits_all_actions_and_checks_identity() {
        let mut popup = WindowPreviewPopup::new();
        let mut w1 = fake_window(101, true);
        w1.is_topmost = true;
        let w2 = fake_window(202, false);
        popup.set_target("app.code".into(), "Code".into(), None, vec![w1, w2], false);

        let card0 = card_rect_for(0, 2, false);
        let card1 = card_rect_for(1, 2, false);
        let btns1 = card_action_button_rects(card1);

        // Clicking card 0 thumbnail/header body -> FocusWindow(101)
        let bx = (card0.left + card0.right) * 0.5;
        let by = (card0.top + card0.bottom) * 0.5;
        assert!(popup.on_mouse_down(bx, by));
        assert_eq!(popup.on_mouse_up(bx, by), Some(PreviewAction::FocusWindow(101)));

        let header_x = card0.left + 60.0;
        let header_y = card0.top + 12.0;
        assert!(popup.on_mouse_down(header_x, header_y));
        assert_eq!(
            popup.on_mouse_up(header_x, header_y),
            Some(PreviewAction::FocusWindow(101))
        );

        // Clicking each of the 5 action buttons on card 1 emits the exact matching PreviewAction
        let expected_actions = [
            PreviewAction::ToggleAlwaysOnTop(202),
            PreviewAction::SnapLeft(202),
            PreviewAction::SnapRight(202),
            PreviewAction::MinimizeWindow(202),
            PreviewAction::CloseWindow(202),
        ];
        for (idx, (btn_r, expected)) in btns1.iter().zip(expected_actions).enumerate() {
            let cx = (btn_r.left + btn_r.right) * 0.5;
            let cy = (btn_r.top + btn_r.bottom) * 0.5;
            assert!(popup.on_mouse_down(cx, cy), "down failed for btn {idx}");
            assert_eq!(popup.on_mouse_up(cx, cy), Some(expected), "up failed for btn {idx}");
        }

        // Pressing on card 0 body but dragging to close button on card 1 -> cancelled (None)
        let close1 = btns1[4];
        let cx = (close1.left + close1.right) * 0.5;
        let cy = (close1.top + close1.bottom) * 0.5;
        assert!(popup.on_mouse_down(bx, by));
        assert_eq!(popup.on_mouse_up(cx, cy), None);

        // Mouse leave clears active press
        assert!(popup.on_mouse_down(cx, cy));
        assert!(popup.on_mouse_leave());
        assert_eq!(popup.on_mouse_up(cx, cy), None);

        // Refreshing via set_target clears pressed so click never misfires on a new HWND
        assert!(popup.on_mouse_down(cx, cy));
        popup.set_target(
            "app.code".into(),
            "Code".into(),
            None,
            vec![fake_window(303, true), fake_window(404, false)],
            false,
        );
        assert_eq!(popup.on_mouse_up(cx, cy), None);
    }

    #[test]
    fn exact_interior_divider_resolves_identically_for_hover_and_click() {
        let mut popup = WindowPreviewPopup::new();
        popup.set_target(
            "app.div".into(),
            "Div".into(),
            None,
            vec![fake_window(777, true)],
            false,
        );

        let card0 = card_rect_for(0, 1, false);
        let btns = card_action_button_rects(card0);
        let mid_y = (btns[0].top + btns[0].bottom) * 0.5;

        // Check all 4 interior divider X coordinates
        let expected_hits = [
            (btns[0].right, PreviewHit::SnapLeftButton(0), PreviewAction::SnapLeft(777)),
            (btns[1].right, PreviewHit::SnapRightButton(0), PreviewAction::SnapRight(777)),
            (btns[2].right, PreviewHit::MinimizeButton(0), PreviewAction::MinimizeWindow(777)),
            (btns[3].right, PreviewHit::CloseButton(0), PreviewAction::CloseWindow(777)),
        ];

        for (div_x, expected_hit, expected_action) in expected_hits {
            popup.on_mouse_move(div_x, mid_y);
            assert_eq!(popup.hovered, Some(expected_hit));
            assert!(popup.on_mouse_down(div_x, mid_y));
            assert_eq!(popup.hovered, Some(expected_hit));
            assert_eq!(popup.on_mouse_up(div_x, mid_y), Some(expected_action));
        }
    }

    #[test]
    fn set_target_preserves_and_remaps_held_press_unless_evicted() {
        let mut popup = WindowPreviewPopup::new();
        popup.set_target(
            "app.code".into(),
            "Code".into(),
            None,
            vec![fake_window(101, true), fake_window(202, false)],
            false,
        );

        let card1 = card_rect_for(1, 2, false);
        let btns1 = card_action_button_rects(card1);
        let snap_left_btn = btns1[1];
        let x1 = (snap_left_btn.left + snap_left_btn.right) * 0.5;
        let y1 = (snap_left_btn.top + snap_left_btn.bottom) * 0.5;

        // Hold SnapLeft on card 1 (HWND 202), refresh same order -> held press stays intact
        assert!(popup.on_mouse_down(x1, y1));
        assert_eq!(popup.pressed, Some(PreviewHit::SnapLeftButton(1)));
        let mut w2_updated = fake_window(202, false);
        w2_updated.title = "Updated Title".into();
        popup.set_target(
            "app.code".into(),
            "Code".into(),
            None,
            vec![fake_window(101, true), w2_updated],
            false,
        );
        assert_eq!(popup.pressed, Some(PreviewHit::SnapLeftButton(1)));
        assert_eq!(popup.on_mouse_up(x1, y1), Some(PreviewAction::SnapLeft(202)));

        // Hold Close on card 1 (HWND 202), card 0 closes so HWND 202 shifts to index 0 -> remaps
        let close1 = btns1[4];
        let cx1 = (close1.left + close1.right) * 0.5;
        let cy1 = (close1.top + close1.bottom) * 0.5;
        assert!(popup.on_mouse_down(cx1, cy1));
        assert_eq!(popup.pressed, Some(PreviewHit::CloseButton(1)));
        popup.set_target(
            "app.code".into(),
            "Code".into(),
            None,
            vec![fake_window(202, true)],
            false,
        );
        assert_eq!(popup.pressed, Some(PreviewHit::CloseButton(0)));

        let card0 = card_rect_for(0, 1, false);
        let close0 = card_action_button_rects(card0)[4];
        let cx0 = (close0.left + close0.right) * 0.5;
        let cy0 = (close0.top + close0.bottom) * 0.5;
        assert_eq!(
            popup.on_mouse_up(cx0, cy0),
            Some(PreviewAction::CloseWindow(202))
        );

        // Hold Close on card 0 (HWND 202), then HWND 202 is evicted -> cleared
        assert!(popup.on_mouse_down(cx0, cy0));
        popup.set_target(
            "app.code".into(),
            "Code".into(),
            None,
            vec![fake_window(303, true)],
            false,
        );
        assert_eq!(popup.pressed, None);
        assert_eq!(popup.on_mouse_up(cx0, cy0), None);
    }
}
