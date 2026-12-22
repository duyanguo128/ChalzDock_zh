use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    GlassButtonStyle, LiquidDropletParams, SurfaceRole, TextAlign, ThemeTokens,
};
use crate::gfx::spring::Spring;
use crate::sys::audio::{
    AppAudioSession, AudioController, AudioDeviceInfo, AudioState, MicUsageState,
};
use crate::sys::brightness::BrightnessController;
use crate::sys::quick_controls::{
    open_accessibility_settings, open_battery_settings, open_bluetooth_settings,
    rotate_screen, open_wifi_settings, open_windows_settings, open_windows_update,
    QuickControlsController, QuickControlsSnapshot, WifiSecurity,
};
use std::collections::HashMap;
use std::time::Instant;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_TEXT_METRICS,
};

pub const AUDIO_W: u32 = 376;
pub const AUDIO_H: u32 = 628;

const SHELL_PAD_X: f32 = 16.0;
#[cfg(test)]
const HEADER_BOTTOM_Y: f32 = 48.0;
const CONTENT_TOP_Y: f32 = 54.0;
const FOOTER_H: f32 = 48.0;
const FOOTER_BTN_H: f32 = 32.0;
const FOOTER_GROUP_W: f32 = 96.0;
const FOOTER_LEFT_GAP: f32 = 10.0;
const FOOTER_SOUND_PILL_W: f32 = 118.0;

// Live Mic-In-Use Privacy Banner (shown at top of Controls only when mic is active)
const MIC_BANNER_H: f32 = 30.0;
const MIC_BANNER_GAP: f32 = 8.0;

// Quick toggles 2x3 GlassButtonGroup grid
const TILE_GAP: f32 = 10.0;
const TILE_BOX_H: f32 = 40.0;
const TILE_CAP_GAP: f32 = 4.0;
const TILE_CAP_H: f32 = 14.0;
const TILE_ROW_GAP: f32 = 8.0;
const TILE_ROW_STRIDE: f32 = TILE_BOX_H + TILE_CAP_GAP + TILE_CAP_H + TILE_ROW_GAP;

// Focus & Tools 5-pill Liquid Glass bar
const TOOL_PILL_H: f32 = 30.0;
const TOOL_PILL_GAP: f32 = 6.0;
const TOOL_PILL_BOTTOM_GAP: f32 = 8.0;

// Unified translucent sliders plate (Display, Output, Input)
const SLIDER_PLATE_PAD_Y: f32 = 10.0;
const SLIDER_HEADER_H: f32 = 16.0;
const SLIDER_TRACK_BAND_H: f32 = 22.0;
const SLIDER_ROW_STRIDE: f32 = 47.0;
const SLIDER_TRACK_H: f32 = 7.0;
const SLIDER_THUMB_INSET: f32 = 10.0;
const COMPACT_SLIDER_THUMB_INSET: f32 = 8.0;
// App Volume Mixer (single clean translucent plate, no per-row heavy borders)
const APP_PLATE_PAD_Y: f32 = 8.0;
const APP_ROW_H: f32 = 44.0;
const APP_ROW_GAP: f32 = 5.0;
const APP_ROW_STRIDE: f32 = APP_ROW_H + APP_ROW_GAP;
const APP_TRACK_H: f32 = 6.0;

// Subpages
const WIFI_ROW_H: f32 = 46.0;
const WIFI_ROW_STRIDE: f32 = 48.0;
const WIFI_PASSWORD_CARD_H: f32 = 118.0;
const BT_ROW_H: f32 = 44.0;
const BT_ROW_STRIDE: f32 = 46.0;
const DEVICE_ROW_H: f32 = 36.0;
const DEVICE_ROW_STRIDE: f32 = 38.0;

// Liquid Glass accent colors
const APPLE_BLUE_RGBA: (f32, f32, f32, f32) = (38.0 / 255.0, 132.0 / 255.0, 1.0, 0.96);
const APPLE_BLUE_RGB: (f32, f32, f32) = (0.15, 0.52, 1.0);
const LIGHT_GLASS_INK: (f32, f32, f32, f32) = (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, 0.98);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioPopupOutcome {
    None,
    OpenSoundSettings,
    ToggleDnd,
    CycleAwake,
    StartColorPicker,
    StartRegionSnip,
    StartTextExtract,
    MicMuteToggled(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioTab {
    Controls,
    Devices,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlPage {
    Main,
    WifiPicker,
    BluetoothPicker,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HitAction {
    SwitchTab(AudioTab),
    BackToMain,
    ToggleWifi,
    OpenWifiPicker,
    WifiScan,
    ConnectWifi {
        interface_guid: [u8; 16],
        raw_ssid: Vec<u8>,
        ssid: String,
        profile_name: Option<String>,
        has_profile: bool,
        security: WifiSecurity,
    },
    DisconnectWifi {
        interface_guid: [u8; 16],
        raw_ssid: Vec<u8>,
    },
    TogglePasswordVisibility,
    CancelWifiPassword,
    SubmitWifiPassword,
    ToggleBluetooth,
    OpenBluetoothPicker,
    RefreshQuickControls,
    ToggleNightLight,
    ToggleEnergySaver,
    RotateScreenLeft,
    RotateScreenRight,
    OpenAccessibilitySettings,
    OpenWifiSettings,
    OpenBluetoothSettings,
    ToggleBluetoothDevice {
        address: u64,
        connected: bool,
    },
    ToggleOutputMute,
    ToggleMicMute,
    OpenBatterySettings,
    OpenWindowsUpdate,
    OpenWindowsSettings,
    ToggleAppMute(usize),
    SelectDevice(String),
    OpenSoundSettings,
    ToggleDnd,
    CycleAwake,
    StartColorPicker,
    StartRegionSnip,
    StartTextExtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DragTarget {
    Brightness,
    Output,
    Mic,
    App(usize),
}

#[derive(Debug, Clone, Copy)]
struct SliderAnimState {
    thumb_pos: Spring,
    lens_open: Spring,
    drag_vel_smooth: f32,
    last_track_w: f32,
}

impl SliderAnimState {
    fn new(initial_val: f32, track_w: f32) -> Self {
        Self {
            thumb_pos: Spring::liquid_thumb(initial_val),
            lens_open: Spring::liquid_morph(0.0),
            drag_vel_smooth: 0.0,
            last_track_w: track_w.max(1.0),
        }
    }

    fn step(&mut self, dt: f32) -> bool {
        let mut moved = false;
        if self.thumb_pos.step(dt) {
            moved = true;
        }
        if self.lens_open.step(dt) {
            moved = true;
        }
        let inst_vel = self.thumb_pos.velocity * self.last_track_w;
        let alpha = (dt.clamp(0.001, 0.033) * 18.0).min(1.0);
        self.drag_vel_smooth += (inst_vel - self.drag_vel_smooth) * alpha;
        if self.drag_vel_smooth.abs() < 1.5 && self.thumb_pos.velocity.abs() < 0.02 {
            self.drag_vel_smooth = 0.0;
        } else {
            moved = true;
        }
        moved
    }

    fn is_settled(&self) -> bool {
        self.thumb_pos.is_settled()
            && self.lens_open.is_settled()
            && self.drag_vel_smooth.abs() < 1.5
    }
}

#[derive(Debug, Clone, Copy)]
struct ToggleAnimState {
    pos: Spring,
    morph: Spring,
}

struct SliderTrack {
    rect: D2D_RECT_F,
    hit_rect: D2D_RECT_F,
    target: DragTarget,
    thumb_inset: f32,
}

#[derive(Debug, Clone, Copy)]
struct UnfoldTransform {
    scale: f32,
    offset_y: f32,
    pivot_x: f32,
    pivot_y: f32,
}

impl UnfoldTransform {
    fn identity(w: f32, h: f32) -> Self {
        Self {
            scale: 1.0,
            offset_y: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.5,
        }
    }

    fn is_active(&self) -> bool {
        self.scale < 0.999 || self.offset_y.abs() > 0.01
    }

    fn to_logical(self, x: f32, y: f32) -> (f32, f32) {
        if !self.is_active() || self.scale <= 0.01 {
            return (x, y);
        }
        (
            (x - self.pivot_x) / self.scale + self.pivot_x,
            (y - self.offset_y - self.pivot_y) / self.scale + self.pivot_y,
        )
    }

    #[cfg(test)]
    fn to_rendered(self, lx: f32, ly: f32) -> (f32, f32) {
        (
            (lx - self.pivot_x) * self.scale + self.pivot_x,
            (ly - self.pivot_y) * self.scale + self.pivot_y + self.offset_y,
        )
    }
}

fn wipe_password(s: &mut String) {
    let cap = s.capacity();
    if cap > 0 {
        unsafe {
            let ptr = s.as_mut_vec().as_mut_ptr();
            for i in 0..cap {
                std::ptr::write_volatile(ptr.add(i), 0);
            }
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
    s.clear();
}

fn can_submit_password(security: WifiSecurity, password: &str) -> bool {
    let bytes = password.as_bytes();
    if !bytes.iter().all(|b| (0x20..=0x7E).contains(b)) {
        return false;
    }
    match bytes.len() {
        8..=63 => true,
        64 if security == WifiSecurity::Wpa2Psk => bytes.iter().all(|b| b.is_ascii_hexdigit()),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WifiPasswordPrompt {
    interface_guid: [u8; 16],
    raw_ssid: Vec<u8>,
    ssid: String,
    security: WifiSecurity,
    password: String,
    show_password: bool,
}

impl Drop for WifiPasswordPrompt {
    fn drop(&mut self) {
        wipe_password(&mut self.password);
    }
}

impl WifiPasswordPrompt {
    fn new(
        interface_guid: [u8; 16],
        raw_ssid: Vec<u8>,
        ssid: String,
        security: WifiSecurity,
    ) -> Self {
        Self {
            interface_guid,
            raw_ssid,
            ssid,
            security,
            password: String::with_capacity(65),
            show_password: false,
        }
    }

    fn handle_char(&mut self, ch: char) -> bool {
        if ch == '\x08' {
            let len = self.password.len();
            if len == 0 {
                return false;
            }
            unsafe {
                let bytes = self.password.as_mut_vec();
                std::ptr::write_volatile(&mut bytes[len - 1], 0);
                std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
                bytes.set_len(len - 1);
            }
            return true;
        }
        let max_chars = if self.security == WifiSecurity::Wpa2Psk {
            64
        } else {
            63
        };
        if (' '..='~').contains(&ch) && self.password.len() < max_chars {
            self.password.push(ch);
            return true;
        }
        false
    }

    fn can_submit(&self) -> bool {
        can_submit_password(self.security, &self.password)
    }

    fn display_text(&self) -> String {
        if self.show_password {
            self.password.clone()
        } else {
            "•".repeat(self.password.chars().count())
        }
    }
}

/// Computes the exact morphing thumb dimensions `(width, height)` and opaque white fill opacity
/// for a `liquidglass.onemorethink.dev` `RangeSlider`.
///
/// - Standard slider: `30×17px` crisp white stadium pill at rest (`lens_open = 0`), morphing to
///   `52×28px` clear HLSL refracting crystal lens while held/dragged (`lens_open = 1`), with
///   liquid velocity squash & stretch (`+min(|vel|*0.012, 8.0)` width, `-min(|vel|*0.005, 3.0)` height).
/// - Compact App Mixer slider: `24×14px` at rest → `44×24px` refracting lens while dragged.
fn range_slider_thumb_geometry(lens_open: f32, drag_vel_px: f32, compact: bool) -> (f32, f32, f32) {
    let t = lens_open.clamp(0.0, 1.0);
    let speed = drag_vel_px.abs();
    let (rest_w, rest_h, drag_w, drag_h, stretch_w, squash_h) = if compact {
        (
            24.0_f32,
            14.0_f32,
            44.0_f32,
            24.0_f32,
            (speed * 0.010).min(6.5) * t,
            (speed * 0.004).min(2.5) * t,
        )
    } else {
        (
            30.0_f32,
            17.0_f32,
            52.0_f32,
            28.0_f32,
            (speed * 0.012).min(8.0) * t,
            (speed * 0.005).min(3.0) * t,
        )
    };
    let w = rest_w + (drag_w - rest_w) * t + stretch_w;
    let h = (rest_h + (drag_h - rest_h) * t - squash_h).max(10.0);
    let white_alpha = (1.0 - t * 1.15).clamp(0.0, 1.0);
    (w, h, white_alpha)
}

/// Computes the Control Center popover unfold scale, vertical offset, and outer glass shell rect
/// for an `open_anim` progress in `0.0..=1.0`.
fn open_unfold_layout(open_t: f32, w: f32, h: f32) -> (f32, f32, D2D_RECT_F) {
    let t = open_t.clamp(0.0, 1.0);
    let scale = 0.94 + 0.06 * t;
    let y_off = 12.0 * (1.0 - t);
    let sw = w * scale;
    let sh = h * scale;
    let left = (w - sw) * 0.5;
    let top = (h - sh) * 0.5 + y_off;
    (scale, y_off, rect_f(left, top, sw, sh))
}

/// Computes the traveling `GlassTabs` pill geometry (`rect`, `in_flight` 0..1) from `tab_lens_x`.
fn glass_tabs_lens_geometry(
    seg_bg: D2D_RECT_F,
    tab_lens_x: &Spring,
) -> (D2D_RECT_F, f32) {
    let pad = 3.0;
    let inner_w = (seg_bg.right - seg_bg.left) - pad * 2.0;
    let tab_w = inner_w * 0.5;
    let tab_h = (seg_bg.bottom - seg_bg.top) - pad * 2.0;
    let t = tab_lens_x.value.clamp(-0.08, 1.08);
    let in_flight = (((tab_lens_x.value - tab_lens_x.target).abs() * 2.6)
        + (tab_lens_x.velocity.abs() * 0.14))
        .clamp(0.0, 1.0);

    let extra_w = 5.5 * in_flight;
    let extra_h = 3.0 * in_flight;
    let pill_w = tab_w + extra_w;
    let pill_h = tab_h + extra_h;
    let cx = seg_bg.left + pad + tab_w * 0.5 + t * tab_w;
    let cy = (seg_bg.top + seg_bg.bottom) * 0.5;
    let lens_rect = rect_f(cx - pill_w * 0.5, cy - pill_h * 0.5, pill_w, pill_h);
    (lens_rect, in_flight)
}

pub struct AudioPopupView {
    pub visible: bool,
    pub surface: CompositionSurface,
    dwrite: IDWriteFactory,
    pub w: f32,
    pub h: f32,
    tab: AudioTab,
    page: ControlPage,
    wifi_password_prompt: Option<WifiPasswordPrompt>,
    caret_epoch: Instant,
    outputs: Vec<AudioDeviceInfo>,
    inputs: Vec<AudioDeviceInfo>,
    sessions: Vec<AppAudioSession>,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
    hits: Vec<(D2D_RECT_F, HitAction)>,
    sliders: Vec<SliderTrack>,
    dragging: Option<DragTarget>,
    drag_start_pos: Option<(f32, f32)>,
    drag_moved: bool,
    awake_badge: Option<String>,
    mic_usage: MicUsageState,
    list_scroll_y: f32,
    max_list_scroll_y: f32,
    unfold_transform: UnfoldTransform,

    // Liquid Glass spring physics
    open_anim: Spring,
    needs_open_unfold: bool,
    tab_lens_x: Spring,
    tab_hover: Spring,
    tile_hover: [Spring; 6],
    tile_press: [Spring; 6],
    tile_active: [Spring; 6],
    tool_hover: [Spring; 5],
    tool_press: [Spring; 5],
    tool_focus_active: Spring,
    tool_awake_active: Spring,
    footer_left_hover: Spring,
    footer_left_press: Spring,
    footer_group_hover: Spring,
    footer_group_press: Spring,
    sub_back_hover: Spring,
    sub_scan_hover: Spring,
    slider_anims: HashMap<DragTarget, SliderAnimState>,
    toggle_anims: HashMap<&'static str, ToggleAnimState>,

    pressed_action: Option<HitAction>,
    mouse_pos: Option<(f32, f32)>,
    fmt_hdr: IDWriteTextFormat,
    fmt_sec: IDWriteTextFormat,
    fmt_name: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_pct: IDWriteTextFormat,
    fmt_tab: IDWriteTextFormat,
    fmt_cap: IDWriteTextFormat,
}

impl AudioPopupView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
        acrylic: bool,
    ) -> windows::core::Result<Self> {
        let pw = (AUDIO_W as f32 * dpi_scale).round() as u32;
        let ph = (AUDIO_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }

        let hover_spring = || Spring::new(0.0, 380.0, 30.0);
        let press_spring = || Spring::new(0.0, 520.0, 34.0);
        let active_spring = || Spring::liquid_morph(0.0);

        Ok(Self {
            visible: false,
            surface,
            dwrite: gfx.dwrite.clone(),
            w: AUDIO_W as f32,
            h: AUDIO_H as f32,
            tab: AudioTab::Controls,
            page: ControlPage::Main,
            wifi_password_prompt: None,
            caret_epoch: Instant::now(),
            outputs: Vec::new(),
            inputs: Vec::new(),
            sessions: Vec::new(),
            gpu_icons: HashMap::new(),
            hits: Vec::new(),
            sliders: Vec::new(),
            dragging: None,
            drag_start_pos: None,
            drag_moved: false,
            awake_badge: None,
            mic_usage: MicUsageState::default(),
            list_scroll_y: 0.0,
            max_list_scroll_y: 0.0,
            unfold_transform: UnfoldTransform::identity(AUDIO_W as f32, AUDIO_H as f32),
            open_anim: Spring::new(1.0, 340.0, 36.0),
            needs_open_unfold: true,
            tab_lens_x: Spring::new(0.0, 360.0, 29.0),
            tab_hover: hover_spring(),
            tile_hover: [
                hover_spring(),
                hover_spring(),
                hover_spring(),
                hover_spring(),
                hover_spring(),
                hover_spring(),
            ],
            tile_press: [
                press_spring(),
                press_spring(),
                press_spring(),
                press_spring(),
                press_spring(),
                press_spring(),
            ],
            tile_active: [
                active_spring(),
                active_spring(),
                active_spring(),
                active_spring(),
                active_spring(),
                active_spring(),
            ],
            tool_hover: std::array::from_fn(|_| hover_spring()),
            tool_press: std::array::from_fn(|_| press_spring()),
            tool_focus_active: active_spring(),
            tool_awake_active: active_spring(),
            footer_left_hover: hover_spring(),
            footer_left_press: press_spring(),
            footer_group_hover: hover_spring(),
            footer_group_press: press_spring(),
            sub_back_hover: hover_spring(),
            sub_scan_hover: hover_spring(),
            slider_anims: HashMap::new(),
            toggle_anims: HashMap::new(),
            pressed_action: None,
            mouse_pos: None,
            fmt_hdr: gfx.create_text_format(15.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_sec: gfx.create_text_format(10.5, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_name: gfx.create_text_format(12.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_sub: gfx.create_text_format(10.5, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_pct: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Right, false)?,
            fmt_tab: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_cap: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Center, false)?,
        })
    }

    /// Triggers the smooth Popover spring unfold animation (`0.94 -> 1.0` scale, `12px -> 0px` Y).
    pub fn on_open(&mut self) {
        self.open_anim.value = 0.0;
        self.open_anim.velocity = 0.0;
        self.open_anim.target = 1.0;
        self.needs_open_unfold = false;
        let (scale, offset_y, _) = open_unfold_layout(0.0, self.w, self.h);
        self.unfold_transform = UnfoldTransform {
            scale,
            offset_y,
            pivot_x: self.w * 0.5,
            pivot_y: self.h * 0.5,
        };
        self.list_scroll_y = 0.0;
        self.max_list_scroll_y = 0.0;
        self.tab_lens_x
            .snap(if self.tab == AudioTab::Devices { 1.0 } else { 0.0 });
        for i in 0..6 {
            self.tile_hover[i].snap(0.0);
            self.tile_press[i].snap(0.0);
        }
        for i in 0..5 {
            self.tool_hover[i].snap(0.0);
            self.tool_press[i].snap(0.0);
        }
        self.footer_left_hover.snap(0.0);
        self.footer_left_press.snap(0.0);
        self.footer_group_hover.snap(0.0);
        self.footer_group_press.snap(0.0);
        self.sub_back_hover.snap(0.0);
        self.sub_scan_hover.snap(0.0);
    }

    #[allow(dead_code)]
    pub fn set_awake_badge(&mut self, badge: Option<String>) {
        self.awake_badge = badge;
    }

    pub fn set_mic_usage(&mut self, state: MicUsageState) {
        self.mic_usage = state;
    }

    pub fn reset_page(&mut self) {
        self.page = ControlPage::Main;
        self.pressed_action = None;
        self.list_scroll_y = 0.0;
        self.max_list_scroll_y = 0.0;
        self.tile_active[4].snap(0.0);
        self.cancel_password();
        if !self.visible {
            self.needs_open_unfold = true;
        }
    }

    #[allow(dead_code)]
    pub fn on_scroll(&mut self, delta: f32) -> bool {
        let step = match (self.tab, self.page) {
            (AudioTab::Devices, _) => DEVICE_ROW_STRIDE,
            (AudioTab::Controls, ControlPage::WifiPicker) => WIFI_ROW_STRIDE,
            (AudioTab::Controls, ControlPage::BluetoothPicker) => BT_ROW_STRIDE,
            (AudioTab::Controls, ControlPage::Main) => APP_ROW_STRIDE,
        };
        let next = apply_scroll_delta(self.list_scroll_y, self.max_list_scroll_y, delta, step);
        if (next - self.list_scroll_y).abs() > 0.01 {
            self.list_scroll_y = next;
            true
        } else {
            false
        }
    }

    pub fn has_password_prompt(&self) -> bool {
        self.wifi_password_prompt.is_some()
    }

    pub fn on_char(&mut self, ch: char) -> bool {
        let Some(ref mut prompt) = self.wifi_password_prompt else {
            return false;
        };
        let changed = prompt.handle_char(ch);
        if changed {
            self.caret_epoch = Instant::now();
        }
        changed
    }

    pub fn cancel_password(&mut self) -> bool {
        if let Some(mut prompt) = self.wifi_password_prompt.take() {
            wipe_password(&mut prompt.password);
            true
        } else {
            false
        }
    }

    pub fn submit_password(&mut self, qc: &QuickControlsController) -> bool {
        let can_submit = self
            .wifi_password_prompt
            .as_ref()
            .is_some_and(WifiPasswordPrompt::can_submit);
        if !can_submit {
            return false;
        }
        let Some(mut prompt) = self.wifi_password_prompt.take() else {
            return false;
        };
        let raw_ssid = std::mem::take(&mut prompt.raw_ssid);
        let password = std::mem::take(&mut prompt.password);
        qc.connect_wifi_with_password(
            prompt.interface_guid,
            raw_ssid,
            prompt.security,
            password,
        );
        true
    }

    pub fn step_animations(&mut self, dt: f32) -> bool {
        if self.visible && self.needs_open_unfold {
            self.on_open();
        }
        let mut animating = false;

        if self.open_anim.step(dt) {
            animating = true;
        }
        if self.tab_lens_x.step(dt) {
            animating = true;
        }
        if self.tab_hover.step(dt) {
            animating = true;
        }
        for i in 0..6 {
            if self.tile_hover[i].step(dt) {
                animating = true;
            }
            if self.tile_press[i].step(dt) {
                animating = true;
            }
            if self.tile_active[i].step(dt) {
                animating = true;
            }
        }
        for i in 0..5 {
            if self.tool_hover[i].step(dt) {
                animating = true;
            }
            if self.tool_press[i].step(dt) {
                animating = true;
            }
        }
        if self.tool_focus_active.step(dt) {
            animating = true;
        }
        if self.tool_awake_active.step(dt) {
            animating = true;
        }
        for sp in [
            &mut self.footer_left_hover,
            &mut self.footer_left_press,
            &mut self.footer_group_hover,
            &mut self.footer_group_press,
            &mut self.sub_back_hover,
            &mut self.sub_scan_hover,
        ] {
            if sp.step(dt) {
                animating = true;
            }
        }

        let active_drag = if self.drag_moved { self.dragging } else { None };
        for (target, anim) in &mut self.slider_anims {
            anim.lens_open.target = if active_drag == Some(*target) {
                1.0
            } else {
                0.0
            };
            if anim.step(dt) {
                animating = true;
            }
        }

        for anim in self.toggle_anims.values_mut() {
            if anim.pos.step(dt) {
                animating = true;
            }
            let in_flight =
                (anim.pos.value - anim.pos.target).abs() > 0.045 || anim.pos.velocity.abs() > 0.35;
            anim.morph.target = if in_flight { 1.0 } else { 0.0 };
            if anim.morph.step(dt) {
                animating = true;
            }
        }
        animating
    }

    pub fn has_active_animations(&self) -> bool {
        !self.open_anim.is_settled()
            || !self.tab_lens_x.is_settled()
            || !self.tab_hover.is_settled()
            || self.tile_hover.iter().any(|s| !s.is_settled())
            || self.tile_press.iter().any(|s| !s.is_settled())
            || self.tile_active.iter().any(|s| !s.is_settled())
            || self.tool_hover.iter().any(|s| !s.is_settled())
            || self.tool_press.iter().any(|s| !s.is_settled())
            || !self.tool_focus_active.is_settled()
            || !self.tool_awake_active.is_settled()
            || !self.footer_left_hover.is_settled()
            || !self.footer_left_press.is_settled()
            || !self.footer_group_hover.is_settled()
            || !self.footer_group_press.is_settled()
            || !self.sub_back_hover.is_settled()
            || !self.sub_scan_hover.is_settled()
            || self.slider_anims.values().any(|a| !a.is_settled())
            || self
                .toggle_anims
                .values()
                .any(|a| !a.pos.is_settled() || !a.morph.is_settled())
    }

    pub fn refresh(&mut self, audio: &mut AudioController) {
        self.outputs = audio.list_devices(false);
        self.inputs = audio.list_devices(true);
        self.sessions = audio.list_app_sessions();
        self.dragging = None;
        self.drag_start_pos = None;
        self.drag_moved = false;
        for anim in self.slider_anims.values_mut() {
            anim.lens_open.target = 0.0;
        }
        self.pressed_action = None;
        if !self.visible {
            self.needs_open_unfold = true;
        }
    }

    pub fn on_mouse_move(
        &mut self,
        x: f32,
        y: f32,
        audio: &mut AudioController,
        brightness: &BrightnessController,
    ) -> bool {
        self.mouse_pos = Some((x, y));
        let (lx, ly) = self.unfold_transform.to_logical(x, y);
        if let Some(target) = self.dragging {
            if !self.drag_moved {
                let moved = self
                    .drag_start_pos
                    .map(|(sx, sy)| (lx - sx).hypot(ly - sy) >= 3.0)
                    .unwrap_or(true);
                if !moved {
                    return false;
                }
                self.drag_moved = true;
            }
            for sl in &self.sliders {
                if sl.target == target {
                    let frac = slider_x_to_frac(lx, sl.rect, sl.thumb_inset);
                    let (min_x, max_x) = slider_travel_bounds(sl.rect, sl.thumb_inset);
                    let travel_w = (max_x - min_x).max(1.0);
                    let anim = self
                        .slider_anims
                        .entry(target)
                        .or_insert_with(|| SliderAnimState::new(frac, travel_w));
                    anim.last_track_w = travel_w;
                    anim.thumb_pos.target = frac;
                    anim.lens_open.target = 1.0;
                    self.apply_slider(target, frac, audio, brightness);
                    return true;
                }
            }
        }
        false
    }

    pub fn on_mouse_leave(&mut self) {
        self.mouse_pos = None;
    }

    pub fn cancel_drag(&mut self) {
        self.dragging = None;
        self.drag_start_pos = None;
        self.drag_moved = false;
        for anim in self.slider_anims.values_mut() {
            anim.lens_open.target = 0.0;
        }
        self.pressed_action = None;
    }

    pub fn on_mouse_down(
        &mut self,
        x: f32,
        y: f32,
        audio: &mut AudioController,
        brightness: &BrightnessController,
    ) -> bool {
        self.mouse_pos = Some((x, y));
        let (lx, ly) = self.unfold_transform.to_logical(x, y);
        self.pressed_action = None;
        if self.tab == AudioTab::Controls && self.page == ControlPage::Main {
            for sl in &self.sliders {
                if matches!(sl.target, DragTarget::Brightness) && !brightness.supported() {
                    continue;
                }
                if point_in_rect(lx, ly, sl.hit_rect) {
                    self.dragging = Some(sl.target);
                    self.drag_start_pos = Some((lx, ly));
                    self.drag_moved = true;
                    let frac = slider_x_to_frac(lx, sl.rect, sl.thumb_inset);
                    let (min_x, max_x) = slider_travel_bounds(sl.rect, sl.thumb_inset);
                    let travel_w = (max_x - min_x).max(1.0);
                    let anim = self
                        .slider_anims
                        .entry(sl.target)
                        .or_insert_with(|| SliderAnimState::new(frac, travel_w));
                    anim.last_track_w = travel_w;
                    anim.thumb_pos.target = frac;
                    anim.lens_open.target = 1.0;
                    self.apply_slider(sl.target, frac, audio, brightness);
                    return true;
                }
            }
        }
        for (r, act) in self.hits.iter().rev() {
            if point_in_rect(lx, ly, *r) {
                self.pressed_action = Some(act.clone());
                break;
            }
        }
        false
    }

    /// Returns an `AudioPopupOutcome` when mouse releases.
    pub fn on_mouse_up(
        &mut self,
        x: f32,
        y: f32,
        audio: &mut AudioController,
        qc: &QuickControlsController,
    ) -> AudioPopupOutcome {
        let (lx, ly) = self.unfold_transform.to_logical(x, y);
        let pressed = self.pressed_action.take();
        if let Some(target) = self.dragging.take() {
            let moved = self.drag_moved;
            let start_pos = self.drag_start_pos.take();
            self.drag_moved = false;
            if let Some(anim) = self.slider_anims.get_mut(&target) {
                anim.lens_open.target = 0.0;
            }
            if should_toggle_slider_icon_mute(target, moved, start_pos, lx, ly, &self.sliders) {
                match target {
                    DragTarget::Output => audio.toggle_mute(),
                    DragTarget::Mic => {
                        let next_muted = audio.toggle_mic_mute_state();
                        self.mic_usage.muted = next_muted;
                        return AudioPopupOutcome::MicMuteToggled(next_muted);
                    }
                    _ => {}
                }
            }
            return AudioPopupOutcome::None;
        }
        let Some(matched) = resolve_release_action(pressed, &self.hits, lx, ly) else {
            return AudioPopupOutcome::None;
        };
        self.handle_action(matched, audio, qc)
    }

    fn handle_action(
        &mut self,
        matched: HitAction,
        audio: &mut AudioController,
        qc: &QuickControlsController,
    ) -> AudioPopupOutcome {
        let outcome = outcome_for_hit_action(&matched);
        match matched {
            HitAction::SwitchTab(t) => {
                self.tab = t;
                self.tab_lens_x.target = if t == AudioTab::Devices { 1.0 } else { 0.0 };
                self.page = ControlPage::Main;
                self.list_scroll_y = 0.0;
                self.max_list_scroll_y = 0.0;
                self.cancel_password();
            }
            HitAction::BackToMain => {
                self.page = ControlPage::Main;
                self.list_scroll_y = 0.0;
                self.max_list_scroll_y = 0.0;
                self.cancel_password();
            }
            HitAction::ToggleWifi => qc.toggle_wifi(),
            HitAction::OpenWifiPicker => {
                self.page = ControlPage::WifiPicker;
                self.list_scroll_y = 0.0;
                self.max_list_scroll_y = 0.0;
                self.cancel_password();
                qc.request_wifi_scan();
            }
            HitAction::WifiScan => qc.request_wifi_scan(),
            HitAction::ConnectWifi {
                interface_guid,
                raw_ssid,
                ssid,
                profile_name,
                has_profile,
                security,
            } => {
                if has_profile {
                    self.cancel_password();
                    qc.connect_wifi(interface_guid, raw_ssid, profile_name);
                } else if security == WifiSecurity::Open {
                    self.cancel_password();
                    qc.connect_wifi_with_password(
                        interface_guid,
                        raw_ssid,
                        WifiSecurity::Open,
                        String::new(),
                    );
                } else if security == WifiSecurity::Enterprise {
                    self.cancel_password();
                    qc.connect_wifi_with_password(
                        interface_guid,
                        raw_ssid,
                        WifiSecurity::Enterprise,
                        String::new(),
                    );
                } else {
                    self.wifi_password_prompt = Some(WifiPasswordPrompt::new(
                        interface_guid,
                        raw_ssid,
                        ssid,
                        security,
                    ));
                    self.caret_epoch = Instant::now();
                }
            }
            HitAction::DisconnectWifi {
                interface_guid,
                raw_ssid,
            } => {
                self.cancel_password();
                qc.disconnect_wifi(interface_guid, raw_ssid);
            }
            HitAction::TogglePasswordVisibility => {
                if let Some(ref mut prompt) = self.wifi_password_prompt {
                    prompt.show_password = !prompt.show_password;
                    self.caret_epoch = Instant::now();
                }
            }
            HitAction::CancelWifiPassword => {
                self.cancel_password();
            }
            HitAction::SubmitWifiPassword => {
                self.submit_password(qc);
            }
            HitAction::ToggleBluetooth => qc.toggle_bluetooth(),
            HitAction::OpenBluetoothPicker => {
                self.page = ControlPage::BluetoothPicker;
                self.list_scroll_y = 0.0;
                self.max_list_scroll_y = 0.0;
                qc.request_refresh();
            }
            HitAction::RefreshQuickControls => qc.request_refresh(),
            HitAction::ToggleNightLight => qc.toggle_night_light(),
            HitAction::ToggleEnergySaver => qc.toggle_energy_saver(),
            HitAction::RotateScreenLeft => {
                let _ = rotate_screen(false);
            }
            HitAction::RotateScreenRight => {
                let _ = rotate_screen(true);
            }
            HitAction::OpenAccessibilitySettings => open_accessibility_settings(),
            HitAction::OpenWifiSettings => open_wifi_settings(),
            HitAction::OpenBluetoothSettings => open_bluetooth_settings(),
            HitAction::ToggleBluetoothDevice { address, connected } => {
                qc.toggle_bluetooth_device(address, connected);
            }
            HitAction::ToggleOutputMute => audio.toggle_mute(),
            HitAction::ToggleMicMute => {
                let next_muted = audio.toggle_mic_mute_state();
                self.mic_usage.muted = next_muted;
                return AudioPopupOutcome::MicMuteToggled(next_muted);
            }
            HitAction::OpenBatterySettings => open_battery_settings(),
            HitAction::OpenWindowsUpdate => open_windows_update(),
            HitAction::OpenWindowsSettings => open_windows_settings(),
            HitAction::ToggleAppMute(i) => {
                if let Some(s) = self.sessions.get_mut(i) {
                    s.toggle_mute();
                }
            }
            HitAction::SelectDevice(id) => {
                if audio.set_default_device(&id) {
                    self.refresh(audio);
                }
            }
            HitAction::OpenSoundSettings
            | HitAction::ToggleDnd
            | HitAction::CycleAwake
            | HitAction::StartColorPicker
            | HitAction::StartRegionSnip
            | HitAction::StartTextExtract => {}
        }
        outcome
    }

    fn apply_slider(
        &mut self,
        target: DragTarget,
        frac: f32,
        audio: &mut AudioController,
        brightness: &BrightnessController,
    ) {
        match target {
            DragTarget::Brightness => {
                if brightness.supported() {
                    brightness.set_percent((frac * 100.0).round().clamp(0.0, 100.0) as u8);
                }
            }
            DragTarget::Output => audio.set_volume(frac),
            DragTarget::Mic => audio.set_mic_volume(frac),
            DragTarget::App(idx) => {
                if let Some(s) = self.sessions.get_mut(idx) {
                    s.set_volume(frac);
                }
            }
        }
    }

    fn logical_mouse_pos(&self) -> Option<(f32, f32)> {
        self.mouse_pos
            .map(|(mx, my)| self.unfold_transform.to_logical(mx, my))
    }

    fn is_hovered(&self, r: D2D_RECT_F) -> bool {
        self.logical_mouse_pos()
            .map(|(lx, ly)| point_in_rect(lx, ly, r))
            .unwrap_or(false)
    }

    fn is_action_pressed(&self, action: &HitAction) -> bool {
        self.pressed_action.as_ref() == Some(action)
    }

    pub fn render(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        state: AudioState,
        brightness_pct: Option<u8>,
        qc: &QuickControlsSnapshot,
    ) {
        if self.visible && self.needs_open_unfold {
            self.on_open();
        }

        for s in &self.sessions {
            if !self.gpu_icons.contains_key(&s.id) {
                if let Some(ref raw) = s.icon {
                    if let Ok(bmp) =
                        gfx.load_bitmap_from_bgra(&self.surface.dc, raw.width, raw.height, &raw.bgra)
                    {
                        self.gpu_icons.insert(s.id.clone(), bmp);
                    }
                }
            }
        }

        self.hits.clear();
        self.sliders.clear();
        self.surface.begin_draw();

        let open_t = self.open_anim.value.clamp(0.0, 1.0);
        let (unfold_scale, unfold_y_off, shell_rect) = open_unfold_layout(open_t, self.w, self.h);
        self.unfold_transform = UnfoldTransform {
            scale: unfold_scale,
            offset_y: unfold_y_off,
            pivot_x: self.w * 0.5,
            pivot_y: self.h * 0.5,
        };

        let alpha = if cfg.acrylic_backdrop {
            0.20
        } else {
            cfg.dock_opacity.clamp(0.42, 0.90)
        };
        let base_radius = if cfg.acrylic_backdrop { 12.0 } else { 24.0 };
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::ControlCenterTray,
            shell_rect,
            base_radius * unfold_scale,
            alpha,
            false,
        );

        let apply_transform = self.unfold_transform.is_active();
        if apply_transform {
            let mat = Matrix3x2 {
                M11: unfold_scale,
                M12: 0.0,
                M21: 0.0,
                M22: unfold_scale,
                M31: self.unfold_transform.pivot_x * (1.0 - unfold_scale),
                M32: self.unfold_transform.pivot_y * (1.0 - unfold_scale) + unfold_y_off,
            };
            unsafe {
                self.surface.dc.SetTransform(&mat);
            }
        }

        self.draw_header(cfg, qc);

        match (self.tab, self.page) {
            (AudioTab::Devices, _) => self.draw_devices_tab(cfg),
            (AudioTab::Controls, ControlPage::Main) => {
                self.draw_controls_tab(cfg, state, brightness_pct, qc);
            }
            (AudioTab::Controls, ControlPage::WifiPicker) => self.draw_wifi_picker(cfg, qc),
            (AudioTab::Controls, ControlPage::BluetoothPicker) => {
                self.draw_bluetooth_picker(cfg, qc)
            }
        }

        self.draw_footer(cfg, qc);

        if apply_transform {
            unsafe {
                self.surface.dc.SetTransform(&Matrix3x2::identity());
            }
        }
        self.surface.end_draw();
    }

    fn draw_list_scrollbar(&self, viewport: D2D_RECT_F, scroll_y: f32, max_scroll: f32) {
        if max_scroll <= 0.5 {
            return;
        }
        let vp_h = (viewport.bottom - viewport.top).max(1.0);
        let track_pad = 8.0;
        let track_h = (vp_h - track_pad * 2.0).max(16.0);
        let total_h = vp_h + max_scroll;
        let thumb_h = ((vp_h / total_h) * track_h).clamp(20.0, track_h);
        let frac = (scroll_y / max_scroll).clamp(0.0, 1.0);
        let thumb_y = viewport.top + track_pad + frac * (track_h - thumb_h);
        self.surface.fill_rounded_rect(
            rect_f(viewport.right - 5.0, thumb_y, 2.5, thumb_h),
            1.25,
            (1.0, 1.0, 1.0, 0.28),
        );
    }

    fn draw_glass_plate(&self, rect: D2D_RECT_F, radius: f32) {
        // Decluttered translucent glass plate: subtle 0.10 dark glass fill + faint 1px specular hairline
        self.surface
            .fill_rounded_rect(rect, radius, (0.04, 0.05, 0.08, 0.11));
        self.surface
            .stroke_rounded_rect(rect, radius, 0.9, (1.0, 1.0, 1.0, 0.10));
        let sheen_l = rect.left + radius * 0.8;
        let sheen_r = rect.right - radius * 0.8;
        if sheen_r > sheen_l + 4.0 {
            self.surface.draw_line(
                sheen_l,
                rect.top + 1.0,
                sheen_r,
                rect.top + 1.0,
                0.8,
                (1.0, 1.0, 1.0, 0.16),
            );
        }
    }

    fn draw_header(&mut self, cfg: &AppConfig, qc: &QuickControlsSnapshot) {
        let tokens = ThemeTokens::from_config(cfg);

        if self.tab == AudioTab::Controls && self.page != ControlPage::Main {
            let (title, is_wifi) = match self.page {
                ControlPage::WifiPicker => (tr!("Wi-Fi"), true),
                ControlPage::BluetoothPicker => (tr!("Bluetooth"), false),
                ControlPage::Main => unreachable!(),
            };

            // Back GlassButton capsule
            let back_r = rect_f(SHELL_PAD_X, 12.0, 126.0, 28.0);
            let back_hov = self.is_hovered(back_r);
            let back_press = self.is_action_pressed(&HitAction::BackToMain);
            self.sub_back_hover.target = if back_hov { 1.0 } else { 0.0 };
            self.surface.draw_glass_button_capsule(
                cfg,
                back_r,
                14.0,
                GlassButtonStyle::DarkGlass,
                self.sub_back_hover.value,
                if back_press { 1.0 } else { 0.0 },
                1.0,
            );
            let ax = back_r.left + 14.0;
            let ay = back_r.top + 14.0;
            let arrow_col = (0.96, 0.98, 1.0, 0.98);
            self.surface
                .draw_line(ax - 3.5, ay, ax + 4.5, ay, 1.5, arrow_col);
            self.surface
                .draw_line(ax - 3.5, ay, ax + 0.5, ay - 3.8, 1.5, arrow_col);
            self.surface
                .draw_line(ax - 3.5, ay, ax + 0.5, ay + 3.8, 1.5, arrow_col);
            self.surface.draw_text_themed(
                cfg,
                title,
                &self.fmt_name,
                rect_f(back_r.left + 26.0, back_r.top + 5.0, 92.0, 18.0),
                (0.98, 0.99, 1.0, 1.0),
            );
            self.hits.push((back_r, HitAction::BackToMain));

            // Right-side icon-only circular Scan / Refresh GlassButton
            let scan_r = rect_f(self.w - SHELL_PAD_X - 78.0, 12.0, 28.0, 28.0);
            let scan_hov = self.is_hovered(scan_r);
            let scan_act = if is_wifi {
                HitAction::WifiScan
            } else {
                HitAction::RefreshQuickControls
            };
            let scan_press = self.is_action_pressed(&scan_act);
            self.sub_scan_hover.target = if scan_hov { 1.0 } else { 0.0 };
            self.surface.draw_glass_button_capsule(
                cfg,
                scan_r,
                14.0,
                GlassButtonStyle::DarkGlass,
                self.sub_scan_hover.value,
                if scan_press { 1.0 } else { 0.0 },
                1.0,
            );
            let rcx = scan_r.left + 14.0;
            let rcy = scan_r.top + 14.0;
            let rcol = if is_wifi && qc.wifi_scanning {
                APPLE_BLUE_RGBA
            } else {
                (0.94, 0.96, 1.0, 0.96)
            };
            self.surface.draw_arc(rcx, rcy, 5.4, -55.0, 275.0, 1.45, rcol);
            let tip_x = rcx + 5.4 * 0.5736;
            let tip_y = rcy - 5.4 * 0.8192;
            self.surface
                .draw_line(tip_x - 3.5, tip_y + 0.4, tip_x + 0.3, tip_y + 0.2, 1.4, rcol);
            self.surface
                .draw_line(tip_x + 0.3, tip_y - 3.2, tip_x + 0.3, tip_y + 0.2, 1.4, rcol);
            self.hits.push((scan_r, scan_act));

            // Right-side On/Off spring toggle switch with live HLSL Liquid Glass lens morph
            let toggle_r = rect_f(self.w - SHELL_PAD_X - 44.0, 14.0, 44.0, 24.0);
            let is_on = if is_wifi { qc.wifi_on } else { qc.bt_on };
            let toggle_key = if is_wifi { "sub_wifi" } else { "sub_bt" };
            let target = if is_on { 1.0 } else { 0.0 };
            let anim = self
                .toggle_anims
                .entry(toggle_key)
                .or_insert_with(|| ToggleAnimState {
                    pos: Spring::liquid_thumb(target),
                    morph: Spring::liquid_morph(0.0),
                });
            if (anim.pos.target - target).abs() > 0.5 {
                anim.morph.target = 1.0;
            }
            anim.pos.target = target;
            let t = anim.pos.value.clamp(0.0, 1.0);
            let morph = anim.morph.value.clamp(0.0, 1.0);
            let stretch_x = ((anim.pos.velocity * 20.0).abs() / 320.0).clamp(0.0, 0.32);

            let toggle_hov = self.is_hovered(toggle_r);
            let off_col = if toggle_hov {
                (1.0, 1.0, 1.0, 0.22)
            } else {
                (1.0, 1.0, 1.0, 0.14)
            };
            let on_col = APPLE_BLUE_RGBA;
            let swell = morph * 1.0;
            let pill = rect_f(
                toggle_r.left - swell * 0.5,
                toggle_r.top - swell * 0.5,
                44.0 + swell,
                24.0 + swell,
            );
            let pill_r = (24.0 + swell) * 0.5;
            self.surface
                .fill_rounded_rect(pill, pill_r, lerp_rgba(off_col, on_col, t));
            self.surface.stroke_rounded_rect(
                pill,
                pill_r,
                0.9,
                (1.0, 1.0, 1.0, 0.18 + 0.18 * morph),
            );

            let knob_cx = toggle_r.left + 12.0 + t * 20.0;
            let knob_cy = toggle_r.top + 12.0;
            let disc_a = (1.0 - morph * 1.15).clamp(0.0, 1.0);
            if disc_a > 0.01 {
                self.surface.fill_ellipse(
                    knob_cx,
                    knob_cy + 0.8,
                    8.6,
                    8.6,
                    (0.0, 0.0, 0.02, 0.20 * disc_a),
                );
                self.surface.fill_ellipse(
                    knob_cx,
                    knob_cy,
                    8.4,
                    8.4,
                    (0.98, 0.99, 1.0, 0.98 * disc_a),
                );
            }
            if morph > 0.04 {
                let rx = (8.8 + morph * 5.0) * (1.0 + stretch_x);
                let ry = (8.8 + morph * 3.0) / (1.0 + stretch_x * 0.55);
                let drop_rect = rect_f(knob_cx - rx, knob_cy - ry, rx * 2.0, ry * 2.0);
                self.surface.draw_liquid_lens_over_surface(
                    cfg,
                    LiquidDropletParams {
                        rect: drop_rect,
                        radius: ry.min(rx),
                        opacity: morph,
                        accent_rgb: APPLE_BLUE_RGB,
                        accent_strength: 0.44 * morph,
                        sheer_center: 1.0,
                    },
                );
            }
            self.hits.push((
                toggle_r,
                if is_wifi {
                    HitAction::ToggleWifi
                } else {
                    HitAction::ToggleBluetooth
                },
            ));
            return;
        }

        // Main Header: Crisp "Control Center" (15.5px SemiBold) on left + GlassTabs ("Travel") on right
        self.surface.draw_text_themed(
            cfg,
            tr!("Control Center"),
            &self.fmt_hdr,
            rect_f(SHELL_PAD_X + 2.0, 14.0, 168.0, 26.0),
            tokens.text_primary,
        );

        let seg_bg = rect_f(self.w - SHELL_PAD_X - 150.0, 13.0, 150.0, 28.0);
        let seg_hov = self.is_hovered(seg_bg);
        self.tab_hover.target = if seg_hov { 1.0 } else { 0.0 };
        self.tab_lens_x.target = if self.tab == AudioTab::Devices {
            1.0
        } else {
            0.0
        };

        // Sleek smoked glass track for GlassTabs
        self.surface
            .fill_rounded_rect(seg_bg, 14.0, (0.06, 0.07, 0.10, 0.34));
        self.surface
            .stroke_rounded_rect(seg_bg, 14.0, 0.9, (1.0, 1.0, 1.0, 0.14));

        let tab_controls = rect_f(seg_bg.left + 3.0, seg_bg.top + 3.0, 72.0, 22.0);
        let tab_dev = rect_f(seg_bg.left + 75.0, seg_bg.top + 3.0, 72.0, 22.0);

        let (lens_rect, in_flight) = glass_tabs_lens_geometry(seg_bg, &self.tab_lens_x);
        let lens_r = ((lens_rect.bottom - lens_rect.top) * 0.5).max(1.0);

        // Resting LightGlass pill fades slightly as the traveling HLSL crystal lens takes over in flight
        let rest_pill_op = (1.0 - in_flight * 0.72).clamp(0.0, 1.0);
        if rest_pill_op > 0.02 {
            self.surface.draw_glass_button_capsule(
                cfg,
                lens_rect,
                lens_r,
                GlassButtonStyle::LightGlass,
                self.tab_hover.value * 0.7,
                0.0,
                rest_pill_op,
            );
        }

        // Draw tab labels cleanly before in-flight optical lens refraction
        for (r, label, kind) in [
            (tab_controls, tr!("Controls"), AudioTab::Controls),
            (tab_dev, tr!("Devices"), AudioTab::Devices),
        ] {
            let active = self.tab == kind;
            let hov = self.is_hovered(r);
            if !active && hov {
                self.surface
                    .fill_rounded_rect(r, 11.0, (1.0, 1.0, 1.0, 0.08));
            }
            let text_col = if active {
                lerp_rgba(LIGHT_GLASS_INK, (1.0, 1.0, 1.0, 0.96), in_flight * 0.75)
            } else if hov {
                (0.96, 0.98, 1.0, 0.94)
            } else {
                (0.84, 0.88, 0.95, 0.82)
            };
            self.surface
                .draw_text(label, &self.fmt_tab, r, text_col);
            self.hits.push((r, HitAction::SwitchTab(kind)));
        }

        // Live HLSL refracting lens glides physically over the tab bar while traveling
        if in_flight > 0.04 {
            self.surface.draw_liquid_lens_over_surface(
                cfg,
                LiquidDropletParams {
                    rect: lens_rect,
                    radius: lens_r,
                    opacity: in_flight,
                    accent_rgb: (0.86, 0.93, 1.0),
                    accent_strength: 0.36,
                    sheer_center: 1.0,
                },
            );
        }
    }

    fn draw_mic_privacy_banner(&mut self, cfg: &AppConfig, y: f32, content_w: f32) {
        let banner_r = rect_f(SHELL_PAD_X, y, content_w, MIC_BANNER_H);
        let cy = y + MIC_BANNER_H * 0.5;
        let muted = self.mic_usage.muted;
        let (r, g, b) = if muted {
            (0.95, 0.36, 0.38)
        } else {
            (1.0, 0.48, 0.16)
        };

        // Translucent tinted glass pill
        self.surface
            .fill_rounded_rect(banner_r, 12.0, (0.06, 0.06, 0.08, 0.42));
        self.surface
            .fill_rounded_rect(banner_r, 12.0, (r, g, b, if muted { 0.15 } else { 0.17 }));
        self.surface.stroke_rounded_rect(
            banner_r,
            12.0,
            1.0,
            (r, g, b, if muted { 0.42 } else { 0.48 }),
        );

        // Left glowing orange privacy dot + crisp mic vector icon
        let dot_x = banner_r.left + 14.0;
        if !muted {
            self.surface
                .fill_ellipse(dot_x, cy, 5.2, 5.2, (r, g, b, 0.32));
        }
        self.surface
            .fill_ellipse(dot_x, cy, 2.8, 2.8, (r, g, b, if muted { 0.78 } else { 0.98 }));

        let mcx = banner_r.left + 30.0;
        let mic_col = if muted {
            (1.0, 0.74, 0.76, 0.96)
        } else {
            (1.0, 0.88, 0.74, 0.98)
        };
        self.surface
            .fill_rounded_rect(rect_f(mcx - 2.0, cy - 5.2, 4.0, 6.6), 2.0, mic_col);
        self.surface
            .draw_arc(mcx, cy - 0.8, 3.8, 10.0, 160.0, 1.25, mic_col);
        self.surface
            .draw_line(mcx, cy + 3.0, mcx, cy + 5.0, 1.25, mic_col);
        self.surface
            .draw_line(mcx - 2.3, cy + 5.0, mcx + 2.3, cy + 5.0, 1.25, mic_col);
        if muted {
            self.surface.draw_line(
                mcx - 4.6,
                cy + 4.6,
                mcx + 4.6,
                cy - 4.6,
                1.45,
                (1.0, 0.44, 0.46, 0.98),
            );
        }

        // Right 1-click Mute / Unmute glass pill button
        let btn_w = 58.0;
        let btn_h = 22.0;
        let btn_r = rect_f(
            banner_r.right - btn_w - 5.0,
            cy - btn_h * 0.5,
            btn_w,
            btn_h,
        );
        let btn_hov = self.is_hovered(btn_r);
        self.surface.fill_rounded_rect(
            btn_r,
            11.0,
            (r, g, b, if btn_hov { 0.34 } else { 0.22 }),
        );
        self.surface.stroke_rounded_rect(
            btn_r,
            11.0,
            0.9,
            (r, g, b, if btn_hov { 0.76 } else { 0.52 }),
        );
        self.surface.draw_text(
            if muted { tr!("Unmute") } else { tr!("Mute") },
            &self.fmt_cap,
            rect_f(btn_r.left, btn_r.top + 4.0, btn_w, 14.0),
            if muted {
                (1.0, 0.84, 0.86, 0.98)
            } else {
                (1.0, 0.92, 0.82, 0.98)
            },
        );
        self.hits.push((btn_r, HitAction::ToggleMicMute));

        // Center live app status label
        let label = mic_privacy_banner_label(&self.mic_usage);
        let text_x = banner_r.left + 42.0;
        let text_w = (btn_r.left - 8.0 - text_x).max(20.0);
        self.surface.draw_text_themed(
            cfg,
            &label,
            &self.fmt_name,
            rect_f(text_x, y + 6.5, text_w, 17.0),
            if muted {
                (1.0, 0.80, 0.82, 0.96)
            } else {
                (1.0, 0.94, 0.86, 0.98)
            },
        );
    }

    fn draw_controls_tab(
        &mut self,
        cfg: &AppConfig,
        state: AudioState,
        brightness_pct: Option<u8>,
        qc: &QuickControlsSnapshot,
    ) {
        let tokens = ThemeTokens::from_config(cfg);
        let footer_y = self.h - FOOTER_H;
        let content_w = self.w - SHELL_PAD_X * 2.0;
        let tile_w = (content_w - TILE_GAP * 2.0) / 3.0;
        let mut y = CONTENT_TOP_Y;

        // 0. Live Mic-In-Use Privacy Banner (macOS Sequoia style — only when a mic is active)
        if self.mic_usage.active {
            self.draw_mic_privacy_banner(cfg, y, content_w);
            y += MIC_BANNER_H + MIC_BANNER_GAP;
        }

        // 1. Quick Toggles 2x3 Grid — GlassButtonGroup ("Press & Swell")
        let wifi_cap = if qc.wifi_on {
            qc.wifi_ssid
                .as_deref()
                .unwrap_or(tr!("Not connected"))
                .to_string()
        } else {
            tr!("Wi-Fi").to_string()
        };
        let bt_cap = if qc.bt_on {
            qc.bt_connected_name
                .as_deref()
                .unwrap_or(tr!("Bluetooth"))
                .to_string()
        } else {
            tr!("Bluetooth").to_string()
        };

        // Row 1: Wi-Fi | >, Bluetooth | >, Night light
        self.draw_split_tile(
            cfg,
            0,
            SHELL_PAD_X,
            y,
            tile_w,
            qc.wifi_on,
            GlassButtonStyle::TintedGlass {
                r: 28,
                g: 132,
                b: 255,
            },
            0,
            &wifi_cap,
            HitAction::ToggleWifi,
            HitAction::OpenWifiPicker,
        );
        self.draw_split_tile(
            cfg,
            1,
            SHELL_PAD_X + tile_w + TILE_GAP,
            y,
            tile_w,
            qc.bt_on,
            GlassButtonStyle::TintedGlass {
                r: 28,
                g: 132,
                b: 255,
            },
            1,
            &bt_cap,
            HitAction::ToggleBluetooth,
            HitAction::OpenBluetoothPicker,
        );
        self.draw_single_tile(
            cfg,
            2,
            SHELL_PAD_X + (tile_w + TILE_GAP) * 2.0,
            y,
            tile_w,
            qc.night_light,
            GlassButtonStyle::TintedGlass {
                r: 229,
                g: 149,
                b: 26,
            },
            2,
            tr!("Night light"),
            HitAction::ToggleNightLight,
        );
        y += TILE_ROW_STRIDE;

        // Row 2: Energy saver, Screen rotation, Accessibility | >
        self.draw_single_tile(
            cfg,
            3,
            SHELL_PAD_X,
            y,
            tile_w,
            qc.energy_saver,
            GlassButtonStyle::LightGlass,
            3,
            tr!("Energy saver"),
            HitAction::ToggleEnergySaver,
        );
        self.draw_split_tile(
            cfg,
            4,
            SHELL_PAD_X + tile_w + TILE_GAP,
            y,
            tile_w,
            false,
            GlassButtonStyle::LightGlass,
            4,
            tr!("Screen rotation"),
            HitAction::RotateScreenLeft,
            HitAction::RotateScreenRight,
        );
        self.draw_split_tile(
            cfg,
            5,
            SHELL_PAD_X + (tile_w + TILE_GAP) * 2.0,
            y,
            tile_w,
            false,
            GlassButtonStyle::LightGlass,
            5,
            tr!("Accessibility"),
            HitAction::OpenAccessibilitySettings,
            HitAction::OpenAccessibilitySettings,
        );
        y += TILE_ROW_STRIDE;

        // 1b. Focus & Tools 5-pill Liquid Glass bar (Focus | Awake | Color | Snip | OCR)
        self.draw_focus_tools_bar(cfg, y);
        y += TOOL_PILL_H + TOOL_PILL_BOTTOM_GAP;

        // 2. Sliders Plate (DISPLAY, OUTPUT, INPUT) — ONE clean translucent glass plate, NO nested boxes
        let bri_supported = brightness_pct.is_some();
        let bri_pct_txt = brightness_pct
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| tr!("N/A").to_string());
        let bri_level = brightness_pct.map(|p| f32::from(p) / 100.0).unwrap_or(0.0);

        let def_out = self
            .outputs
            .iter()
            .find(|d| d.is_default)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| tr!("Default Output").to_string());
        let out_pct_txt = if state.muted {
            tr!("Mute").to_string()
        } else {
            format!("{}%", (state.volume * 100.0).round() as i32)
        };

        let def_in = self
            .inputs
            .iter()
            .find(|d| d.is_default)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| tr!("No Microphone").to_string());
        let mic_level = if state.has_mic { state.mic_volume } else { 0.0 };
        let mic_muted = state.mic_muted || !state.has_mic;
        let mic_pct_txt = if mic_muted {
            tr!("Mute").to_string()
        } else {
            format!("{}%", (mic_level * 100.0).round() as i32)
        };

        let plate_h = SLIDER_PLATE_PAD_Y * 2.0 + SLIDER_ROW_STRIDE * 2.0 + SLIDER_HEADER_H + 3.0 + SLIDER_TRACK_BAND_H;
        let plate_r = rect_f(SHELL_PAD_X, y, content_w, plate_h);
        self.draw_glass_plate(plate_r, 16.0);

        let inner_x = plate_r.left + 14.0;
        let inner_w = content_w - 28.0;
        let mut sy = plate_r.top + SLIDER_PLATE_PAD_Y;

        self.draw_range_slider_section(
            cfg,
            inner_x,
            sy,
            inner_w,
            tr!("DISPLAY"),
            tr!("Brightness"),
            &bri_pct_txt,
            bri_level,
            !bri_supported,
            0,
            DragTarget::Brightness,
        );
        sy += SLIDER_ROW_STRIDE;

        self.draw_range_slider_section(
            cfg,
            inner_x,
            sy,
            inner_w,
            tr!("OUTPUT"),
            &def_out,
            &out_pct_txt,
            state.volume,
            state.muted,
            1,
            DragTarget::Output,
        );
        sy += SLIDER_ROW_STRIDE;

        self.draw_range_slider_section(
            cfg,
            inner_x,
            sy,
            inner_w,
            tr!("INPUT"),
            &def_in,
            &mic_pct_txt,
            mic_level,
            mic_muted,
            2,
            DragTarget::Mic,
        );

        y = plate_r.bottom + 10.0;

        // 3. App Volume Mixer — ONE clean translucent container, hairline dividers, RangeSliders
        self.surface.draw_text_themed(
            cfg,
            tr!("APP VOLUME MIXER"),
            &self.fmt_sec,
            rect_f(SHELL_PAD_X + 2.0, y, 180.0, 15.0),
            (0.76, 0.82, 0.90, 0.86),
        );
        y += 19.0;

        let max_bottom = footer_y - 8.0;
        if self.sessions.is_empty() {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            let empty_h = (max_bottom - y).clamp(44.0, 56.0);
            if y + empty_h <= max_bottom + 0.5 {
                let empty_plate = rect_f(SHELL_PAD_X, y, content_w, empty_h);
                self.draw_glass_plate(empty_plate, 16.0);
                self.surface.draw_text_themed(
                    cfg,
                    tr!("No active audio apps right now"),
                    &self.fmt_sub,
                    rect_f(
                        empty_plate.left + 14.0,
                        empty_plate.top + (empty_h - 18.0) * 0.5,
                        content_w - 28.0,
                        18.0,
                    ),
                    tokens.text_muted,
                );
            }
            return;
        }

        let avail_h = (max_bottom - y).max(0.0);
        if avail_h < APP_PLATE_PAD_Y * 2.0 + APP_ROW_H {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            return;
        }

        let session_count = self.sessions.len();
        let content_h = APP_PLATE_PAD_Y * 2.0
            + (session_count as f32) * APP_ROW_H
            + (session_count.saturating_sub(1) as f32) * APP_ROW_GAP;
        let mixer_h = content_h.min(avail_h);
        let max_scroll = (content_h - mixer_h).max(0.0);
        self.max_list_scroll_y = max_scroll;
        self.list_scroll_y = self.list_scroll_y.clamp(0.0, max_scroll);

        let mixer_plate = rect_f(SHELL_PAD_X, y, content_w, mixer_h);
        self.draw_glass_plate(mixer_plate, 16.0);

        let clipped = self.surface.push_rounded_clip(mixer_plate, 16.0);
        let row_left = mixer_plate.left + 12.0;
        let row_w = content_w - 24.0;

        for idx in 0..session_count {
            let ry = mixer_plate.top + APP_PLATE_PAD_Y - self.list_scroll_y
                + (idx as f32) * APP_ROW_STRIDE;
            let row_bounds = rect_f(row_left, ry, row_w, APP_ROW_H);
            if clip_rect_to_viewport(row_bounds, mixer_plate).is_none() {
                continue;
            }
            if idx > 0 {
                let div_y = ry - APP_ROW_GAP * 0.5;
                self.surface.draw_line(
                    row_left + 32.0,
                    div_y,
                    row_left + row_w,
                    div_y,
                    0.75,
                    (1.0, 1.0, 1.0, 0.07),
                );
            }

            let (id, name, vol, muted) = {
                let s = &self.sessions[idx];
                (s.id.clone(), s.name.clone(), s.volume, s.muted)
            };

            let icon_r = rect_f(row_left, ry + 10.0, 24.0, 24.0);
            let icon_hit = clip_rect_to_viewport(icon_r, mixer_plate);
            if icon_hit.is_some_and(|hr| self.is_hovered(hr)) {
                self.surface.fill_rounded_rect(
                    rect_f(icon_r.left - 2.0, icon_r.top - 2.0, 28.0, 28.0),
                    8.0,
                    (1.0, 1.0, 1.0, 0.12),
                );
            }
            if let Some(bmp) = self.gpu_icons.get(&id) {
                self.surface
                    .draw_bitmap(bmp, icon_r, if muted { 0.40 } else { 1.0 });
            } else {
                self.surface
                    .fill_rounded_rect(icon_r, 6.0, (1.0, 1.0, 1.0, 0.12));
                self.surface.draw_text_themed(
                    cfg,
                    &name.chars().next().unwrap_or('A').to_string(),
                    &self.fmt_tab,
                    icon_r,
                    tokens.text_primary,
                );
            }
            if muted {
                // Crisp muted indicator dot + slash on bottom-right corner of app icon
                let bx = icon_r.right - 3.5;
                let by = icon_r.bottom - 3.5;
                self.surface
                    .fill_ellipse(bx, by, 5.2, 5.2, (0.90, 0.28, 0.30, 0.96));
                self.surface.draw_line(
                    bx - 2.2,
                    by - 2.2,
                    bx + 2.2,
                    by + 2.2,
                    1.3,
                    (1.0, 1.0, 1.0, 0.98),
                );
            }
            if let Some(hr) = icon_hit {
                self.hits.push((hr, HitAction::ToggleAppMute(idx)));
            }

            let text_x = row_left + 34.0;
            let text_w = row_w - 34.0;
            self.surface.draw_text_themed(
                cfg,
                &name,
                &self.fmt_name,
                rect_f(text_x, ry + 3.0, text_w - 50.0, 16.0),
                if muted {
                    tokens.text_muted
                } else {
                    tokens.text_primary
                },
            );
            let pct_txt = if muted {
                tr!("Muted").to_string()
            } else {
                format!("{}%", (vol * 100.0).round() as i32)
            };
            self.surface.draw_text_themed(
                cfg,
                &pct_txt,
                &self.fmt_pct,
                rect_f(text_x + text_w - 48.0, ry + 3.0, 48.0, 16.0),
                if muted {
                    (0.95, 0.45, 0.45, 0.96)
                } else {
                    tokens.text_secondary
                },
            );

            let track = rect_f(text_x, ry + 28.0, text_w - 2.0, APP_TRACK_H);
            self.draw_range_slider_track(
                cfg,
                track,
                vol,
                muted,
                DragTarget::App(idx),
                true,
                Some(mixer_plate),
            );
        }

        if clipped {
            self.surface.pop_rounded_clip();
        }
        self.draw_list_scrollbar(mixer_plate, self.list_scroll_y, max_scroll);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_split_tile(
        &mut self,
        cfg: &AppConfig,
        idx: usize,
        x: f32,
        y: f32,
        w: f32,
        active: bool,
        active_style: GlassButtonStyle,
        icon_kind: u8,
        caption: &str,
        left_act: HitAction,
        right_act: HitAction,
    ) {
        let box_r = rect_f(x, y, w, TILE_BOX_H);
        let (split_x, left_r, right_r) = split_button_bounds(box_r, 0.64);
        let hov_l = self.is_hovered(left_r);
        let hov_r = self.is_hovered(right_r);
        let hov_any = hov_l || hov_r;
        let press_any = self.is_action_pressed(&left_act) || self.is_action_pressed(&right_act);

        self.tile_hover[idx].target = if hov_any { 1.0 } else { 0.0 };
        self.tile_press[idx].target = if press_any { 1.0 } else { 0.0 };
        self.tile_active[idx].target = if active { 1.0 } else { 0.0 };

        let hover_t = self.tile_hover[idx].value.clamp(0.0, 1.0);
        let press_t = self.tile_press[idx].value.clamp(0.0, 1.0);
        let active_t = self.tile_active[idx].value.clamp(0.0, 1.0);
        let radius = TILE_BOX_H * 0.5;

        if active_t < 0.99 {
            self.surface.draw_glass_button_capsule(
                cfg,
                box_r,
                radius,
                GlassButtonStyle::DarkGlass,
                hover_t,
                press_t,
                1.0 - active_t * 0.55,
            );
        }
        if active_t > 0.01 {
            self.surface.draw_glass_button_capsule(
                cfg,
                box_r,
                radius,
                active_style,
                hover_t,
                press_t,
                active_t,
            );
        }

        // Compute exact scaled capsule rect while sharing the exact hit-test divider X (`split_x`)
        let scale = 1.0 + 0.025 * hover_t - 0.020 * press_t;
        let cx = x + w * 0.5;
        let cy = y + TILE_BOX_H * 0.5;
        let sw = w * scale;
        let sh = TILE_BOX_H * scale;
        let scaled_r = rect_f(cx - sw * 0.5, cy - sh * 0.5, sw, sh);
        let scaled_rad = (radius * scale).clamp(0.0, sh * 0.5);

        // Subtle inner specular highlight following whichever half is hovered
        if hover_t > 0.02 && (hov_l || hov_r) {
            let clipped = self.surface.push_rounded_clip(scaled_r, scaled_rad);
            let half_rect = if hov_l {
                rect_f(scaled_r.left, scaled_r.top, (split_x - scaled_r.left).max(0.0), sh)
            } else {
                rect_f(split_x, scaled_r.top, (scaled_r.right - split_x).max(0.0), sh)
            };
            self.surface
                .fill_rounded_rect(half_rect, 0.0, (1.0, 1.0, 1.0, 0.095 * hover_t));
            if clipped {
                self.surface.pop_rounded_clip();
            }
        }

        let is_light_active = matches!(active_style, GlassButtonStyle::LightGlass) && active_t > 0.5;
        let ink = if is_light_active {
            LIGHT_GLASS_INK
        } else {
            (0.97, 0.98, 1.0, 0.98)
        };
        let div_col = if is_light_active {
            (0.08, 0.10, 0.14, 0.18)
        } else {
            (1.0, 1.0, 1.0, 0.18 + 0.12 * active_t)
        };

        // Delicate 1px vertical GlassButtonGroupSeparator hairline at shared `split_x`
        self.surface.draw_line(
            split_x,
            scaled_r.top + 8.0,
            split_x,
            scaled_r.bottom - 8.0,
            1.0,
            div_col,
        );

        let icx = scaled_r.left + (split_x - scaled_r.left) * 0.5;
        self.draw_tile_icon(icx, cy, icon_kind, ink);

        // Right chevron '>'
        let chx = split_x + (scaled_r.right - split_x) * 0.5 - 1.5;
        self.surface
            .draw_line(chx, cy - 3.8, chx + 3.8, cy, 1.45, ink);
        self.surface
            .draw_line(chx + 3.8, cy, chx, cy + 3.8, 1.45, ink);

        let cap_col = if active {
            (0.98, 0.99, 1.0, 0.96)
        } else {
            (0.84, 0.88, 0.95, 0.84)
        };
        self.surface.draw_text_themed(
            cfg,
            caption,
            &self.fmt_cap,
            rect_f(x + 1.0, y + TILE_BOX_H + TILE_CAP_GAP, w - 2.0, TILE_CAP_H),
            cap_col,
        );

        self.hits.push((left_r, left_act));
        self.hits.push((right_r, right_act));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_single_tile(
        &mut self,
        cfg: &AppConfig,
        idx: usize,
        x: f32,
        y: f32,
        w: f32,
        active: bool,
        active_style: GlassButtonStyle,
        icon_kind: u8,
        caption: &str,
        act: HitAction,
    ) {
        let box_r = rect_f(x, y, w, TILE_BOX_H);
        let hov = self.is_hovered(box_r);
        let pressed = self.is_action_pressed(&act);

        self.tile_hover[idx].target = if hov { 1.0 } else { 0.0 };
        self.tile_press[idx].target = if pressed { 1.0 } else { 0.0 };
        self.tile_active[idx].target = if active { 1.0 } else { 0.0 };

        let hover_t = self.tile_hover[idx].value.clamp(0.0, 1.0);
        let press_t = self.tile_press[idx].value.clamp(0.0, 1.0);
        let active_t = self.tile_active[idx].value.clamp(0.0, 1.0);
        let radius = TILE_BOX_H * 0.5;

        if active_t < 0.99 {
            self.surface.draw_glass_button_capsule(
                cfg,
                box_r,
                radius,
                GlassButtonStyle::DarkGlass,
                hover_t,
                press_t,
                1.0 - active_t * 0.55,
            );
        }
        if active_t > 0.01 {
            self.surface.draw_glass_button_capsule(
                cfg,
                box_r,
                radius,
                active_style,
                hover_t,
                press_t,
                active_t,
            );
        }

        let ink = if matches!(active_style, GlassButtonStyle::LightGlass) {
            lerp_rgba((0.97, 0.98, 1.0, 0.98), LIGHT_GLASS_INK, active_t)
        } else {
            (0.97, 0.98, 1.0, 0.98)
        };

        let icx = x + w * 0.5;
        let icy = y + TILE_BOX_H * 0.5;
        self.draw_tile_icon(icx, icy, icon_kind, ink);

        let cap_col = if active {
            (0.98, 0.99, 1.0, 0.96)
        } else {
            (0.84, 0.88, 0.95, 0.84)
        };
        self.surface.draw_text_themed(
            cfg,
            caption,
            &self.fmt_cap,
            rect_f(x + 1.0, y + TILE_BOX_H + TILE_CAP_GAP, w - 2.0, TILE_CAP_H),
            cap_col,
        );

        self.hits.push((box_r, act));
    }

    fn draw_tile_icon(&self, icx: f32, icy: f32, kind: u8, col: (f32, f32, f32, f32)) {
        match kind {
            0 => {
                // Wi-Fi concentric arcs + dot
                self.surface
                    .draw_arc(icx, icy + 5.0, 9.0, -135.0, 90.0, 1.45, col);
                self.surface
                    .draw_arc(icx, icy + 5.0, 5.6, -135.0, 90.0, 1.45, col);
                self.surface.fill_ellipse(icx, icy + 5.0, 1.4, 1.4, col);
            }
            1 => {
                // Bluetooth rune
                self.surface
                    .draw_line(icx, icy - 6.5, icx, icy + 6.5, 1.4, col);
                self.surface
                    .draw_line(icx, icy - 6.5, icx + 3.8, icy - 2.8, 1.4, col);
                self.surface
                    .draw_line(icx + 3.8, icy - 2.8, icx - 3.4, icy + 3.2, 1.4, col);
                self.surface
                    .draw_line(icx, icy + 6.5, icx + 3.8, icy + 2.8, 1.4, col);
                self.surface
                    .draw_line(icx + 3.8, icy + 2.8, icx - 3.4, icy - 3.2, 1.4, col);
            }
            2 => {
                // Night light: warm crescent moon
                self.surface
                    .draw_arc(icx - 1.0, icy, 6.2, 42.0, 276.0, 1.5, col);
                self.surface
                    .draw_arc(icx + 2.6, icy - 1.4, 4.4, 70.0, 190.0, 1.35, col);
            }
            3 => {
                // Energy saver: battery outline + leaf stem
                self.surface.stroke_rounded_rect(
                    rect_f(icx - 7.5, icy - 4.5, 13.5, 9.0),
                    2.2,
                    1.35,
                    col,
                );
                self.surface
                    .fill_rounded_rect(rect_f(icx + 6.5, icy - 2.0, 1.8, 4.0), 0.9, col);
                self.surface
                    .draw_line(icx - 3.5, icy + 1.8, icx + 2.5, icy - 2.0, 1.35, col);
                self.surface
                    .draw_line(icx - 0.5, icy + 1.5, icx + 2.5, icy - 2.0, 1.35, col);
            }
            4 => {
                // Screen rotation: left/right rotate arrows split by the tile divider
                self.surface.stroke_rounded_rect(
                    rect_f(icx - 6.8, icy - 5.2, 13.6, 9.2),
                    2.0,
                    1.35,
                    col,
                );
                self.surface
                    .draw_arc(icx - 3.0, icy - 1.0, 3.0, -60.0, 230.0, 1.3, col);
                self.surface
                    .draw_line(icx - 5.6, icy - 2.6, icx - 3.1, icy - 1.1, 1.3, col);
                self.surface
                    .draw_arc(icx + 3.0, icy - 1.0, 3.0, 120.0, 230.0, 1.3, col);
                self.surface
                    .draw_line(icx + 5.6, icy - 2.6, icx + 3.1, icy - 1.1, 1.3, col);
            }
            _ => {
                // Accessibility: human figure inside ring
                self.surface.stroke_ellipse(icx, icy, 7.2, 7.2, 1.3, col);
                self.surface.fill_ellipse(icx, icy - 3.1, 1.35, 1.35, col);
                self.surface
                    .draw_line(icx - 3.6, icy - 0.8, icx + 3.6, icy - 0.8, 1.3, col);
                self.surface
                    .draw_line(icx, icy - 0.8, icx, icy + 2.2, 1.3, col);
                self.surface
                    .draw_line(icx, icy + 2.2, icx - 2.4, icy + 4.6, 1.3, col);
                self.surface
                    .draw_line(icx, icy + 2.2, icx + 2.4, icy + 4.6, 1.3, col);
            }
        }
    }

    fn draw_focus_tools_bar(&mut self, cfg: &AppConfig, y: f32) {
        let rects = focus_tools_pill_bounds(self.w, y);
        let awake_label = self.awake_badge.as_deref().unwrap_or(tr!("Awake")).to_string();
        let awake_active = self.awake_badge.is_some();
        let specs: [(usize, &str, bool, HitAction); 5] = [
            (0, tr!("Focus"), cfg.dnd_enabled, HitAction::ToggleDnd),
            (1, awake_label.as_str(), awake_active, HitAction::CycleAwake),
            (2, tr!("Color"), false, HitAction::StartColorPicker),
            (3, tr!("Snip"), false, HitAction::StartRegionSnip),
            (4, tr!("OCR"), false, HitAction::StartTextExtract),
        ];
        self.tool_focus_active.target = if cfg.dnd_enabled { 1.0 } else { 0.0 };
        self.tool_awake_active.target = if awake_active { 1.0 } else { 0.0 };
        let focus_active_t = self.tool_focus_active.value.clamp(0.0, 1.0);
        let awake_active_t = self.tool_awake_active.value.clamp(0.0, 1.0);
        let radius = TOOL_PILL_H * 0.5;
        let ink = (0.97, 0.98, 1.0, 0.98);

        for (idx, label, is_active, action) in specs {
            let pill_r = rects[idx];
            let hov = self.is_hovered(pill_r);
            let press = self.is_action_pressed(&action);
            self.tool_hover[idx].target = if hov { 1.0 } else { 0.0 };
            self.tool_press[idx].target = if press { 1.0 } else { 0.0 };

            let hover_t = self.tool_hover[idx].value.clamp(0.0, 1.0);
            let press_t = self.tool_press[idx].value.clamp(0.0, 1.0);

            let (active_t, tint_rgb) = match idx {
                0 => (focus_active_t, Some((139u8, 92u8, 246u8))),
                1 => (awake_active_t, Some((229u8, 149u8, 26u8))),
                _ => (0.0, None),
            };

            if let Some((r, g, b)) = tint_rgb {
                if active_t < 0.99 {
                    self.surface.draw_glass_button_capsule(
                        cfg,
                        pill_r,
                        radius,
                        GlassButtonStyle::DarkGlass,
                        hover_t,
                        press_t,
                        1.0 - active_t * 0.55,
                    );
                }
                if active_t > 0.01 {
                    self.surface.draw_glass_button_capsule(
                        cfg,
                        pill_r,
                        radius,
                        GlassButtonStyle::TintedGlass { r, g, b },
                        hover_t,
                        press_t,
                        active_t,
                    );
                }
            } else {
                self.surface.draw_glass_button_capsule(
                    cfg,
                    pill_r,
                    radius,
                    GlassButtonStyle::DarkGlass,
                    hover_t,
                    press_t,
                    1.0,
                );
            }

            let pill_w = (pill_r.right - pill_r.left).max(0.0);
            let icon_w = 11.0;
            let icon_gap = 3.5;
            let text_w = measure_text_width(&self.dwrite, &self.fmt_sec, label)
                .unwrap_or(32.0)
                .min((pill_w - icon_w - icon_gap - 10.0).max(0.0));
            let group_w = icon_w + icon_gap + text_w;
            let start_x = ((pill_w - group_w) * 0.5).max(5.0);
            let icx = pill_r.left + start_x + icon_w * 0.5;
            let icy = pill_r.top + TOOL_PILL_H * 0.5;
            self.draw_focus_tool_icon(icx, icy, idx, ink);

            let text_col = if (idx == 0 || idx == 1) && (is_active || active_t > 0.5) {
                (1.0, 1.0, 1.0, 0.98)
            } else {
                ink
            };
            let text_x = pill_r.left + start_x + icon_w + icon_gap;
            let avail_text_w = (pill_r.right - 4.0 - text_x).max(0.0);
            self.surface.draw_text_themed(
                cfg,
                label,
                &self.fmt_sec,
                rect_f(text_x, pill_r.top, avail_text_w, TOOL_PILL_H),
                text_col,
            );

            self.hits.push((pill_r, action));
        }
    }

    fn draw_focus_tool_icon(&self, icx: f32, icy: f32, kind: usize, col: (f32, f32, f32, f32)) {
        match kind {
            0 => {
                // Focus: crisp crescent moon (11px box)
                self.surface
                    .draw_arc(icx - 0.5, icy, 4.6, 42.0, 276.0, 1.3, col);
                self.surface
                    .draw_arc(icx + 2.1, icy - 1.1, 3.3, 70.0, 190.0, 1.2, col);
            }
            1 => {
                // Awake: crisp vector coffee-cup glyph (11px box)
                self.surface.stroke_rounded_rect(
                    rect_f(icx - 4.2, icy - 0.5, 6.4, 5.0),
                    1.8,
                    1.25,
                    col,
                );
                self.surface
                    .draw_arc(icx + 2.2, icy + 1.8, 1.8, -90.0, 180.0, 1.2, col);
                self.surface
                    .draw_line(icx - 2.1, icy - 2.1, icx - 1.6, icy - 4.3, 1.1, col);
                self.surface
                    .draw_line(icx + 0.3, icy - 2.1, icx + 0.8, icy - 4.3, 1.1, col);
            }
            2 => {
                // Color: crisp vector eyedropper (11px box)
                self.surface
                    .fill_ellipse(icx + 3.1, icy - 3.1, 1.9, 1.9, col);
                self.surface
                    .draw_line(icx - 0.5, icy - 3.2, icx + 3.2, icy + 0.5, 1.3, col);
                self.surface
                    .draw_line(icx + 0.2, icy - 2.1, icx - 4.3, icy + 2.4, 1.2, col);
                self.surface
                    .draw_line(icx + 2.1, icy - 0.2, icx - 2.4, icy + 4.3, 1.2, col);
                self.surface
                    .draw_line(icx - 4.3, icy + 2.4, icx - 4.9, icy + 4.9, 1.2, col);
                self.surface
                    .draw_line(icx - 2.4, icy + 4.3, icx - 4.9, icy + 4.9, 1.2, col);
            }
            3 => {
                // Snip: crisp vector crop/frame brackets + center crosshair (11px box)
                self.surface
                    .draw_line(icx - 5.0, icy - 1.7, icx - 5.0, icy - 4.8, 1.25, col);
                self.surface
                    .draw_line(icx - 5.0, icy - 4.8, icx - 1.9, icy - 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 1.9, icy - 4.8, icx + 5.0, icy - 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 5.0, icy - 4.8, icx + 5.0, icy - 1.7, 1.25, col);
                self.surface
                    .draw_line(icx - 5.0, icy + 1.7, icx - 5.0, icy + 4.8, 1.25, col);
                self.surface
                    .draw_line(icx - 5.0, icy + 4.8, icx - 1.9, icy + 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 1.9, icy + 4.8, icx + 5.0, icy + 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 5.0, icy + 4.8, icx + 5.0, icy + 1.7, 1.25, col);
                self.surface
                    .draw_line(icx - 1.9, icy, icx + 1.9, icy, 1.15, col);
                self.surface
                    .draw_line(icx, icy - 1.9, icx, icy + 1.9, 1.15, col);
            }
            _ => {
                // OCR: crisp scan-text frame glyph (11px box)
                self.surface
                    .draw_line(icx - 5.0, icy - 2.3, icx - 5.0, icy - 4.8, 1.25, col);
                self.surface
                    .draw_line(icx - 5.0, icy - 4.8, icx - 2.3, icy - 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 2.3, icy - 4.8, icx + 5.0, icy - 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 5.0, icy - 4.8, icx + 5.0, icy - 2.3, 1.25, col);
                self.surface
                    .draw_line(icx - 5.0, icy + 2.3, icx - 5.0, icy + 4.8, 1.25, col);
                self.surface
                    .draw_line(icx - 5.0, icy + 4.8, icx - 2.3, icy + 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 2.3, icy + 4.8, icx + 5.0, icy + 4.8, 1.25, col);
                self.surface
                    .draw_line(icx + 5.0, icy + 4.8, icx + 5.0, icy + 2.3, 1.25, col);
                self.surface
                    .draw_line(icx - 2.5, icy - 1.9, icx + 2.5, icy - 1.9, 1.15, col);
                self.surface
                    .draw_line(icx - 2.5, icy, icx + 2.5, icy, 1.15, col);
                self.surface
                    .draw_line(icx - 2.5, icy + 1.9, icx + 1.2, icy + 1.9, 1.15, col);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_range_slider_section(
        &mut self,
        cfg: &AppConfig,
        x: f32,
        y: f32,
        w: f32,
        sec_label: &str,
        sub_label: &str,
        pct_txt: &str,
        val: f32,
        muted_or_unsupported: bool,
        icon_kind: u8,
        target: DragTarget,
    ) {
        let tokens = ThemeTokens::from_config(cfg);
        let sec_w = sec_label.len() as f32 * 6.8 + 8.0;
        self.surface.draw_text_themed(
            cfg,
            sec_label,
            &self.fmt_sec,
            rect_f(x, y, sec_w, SLIDER_HEADER_H),
            (0.76, 0.82, 0.90, 0.86),
        );
        self.surface.draw_text_themed(
            cfg,
            &format!("·  {sub_label}"),
            &self.fmt_sub,
            rect_f(x + sec_w, y, (w - sec_w - 50.0).max(20.0), SLIDER_HEADER_H),
            (0.92, 0.95, 1.0, 0.92),
        );
        let pct_col = if muted_or_unsupported && icon_kind != 0 {
            (0.95, 0.45, 0.45, 0.96)
        } else if muted_or_unsupported {
            (0.62, 0.66, 0.74, 0.60)
        } else {
            tokens.text_primary
        };
        self.surface.draw_text_themed(
            cfg,
            pct_txt,
            &self.fmt_pct,
            rect_f(x + w - 48.0, y - 0.5, 48.0, SLIDER_HEADER_H + 1.0),
            pct_col,
        );

        let row_cy = y + SLIDER_HEADER_H + 3.0 + SLIDER_TRACK_BAND_H * 0.5;

        // Flanking left icon (clickable to mute/unmute for Output & Input)
        let left_icon_r = rect_f(x - 3.0, row_cy - 11.0, 22.0, 22.0);
        let left_hov = self.is_hovered(left_icon_r);
        let mute_action = match target {
            DragTarget::Output => Some(HitAction::ToggleOutputMute),
            DragTarget::Mic => Some(HitAction::ToggleMicMute),
            _ => None,
        };
        if mute_action.is_some() && left_hov {
            self.surface
                .fill_rounded_rect(left_icon_r, 11.0, (1.0, 1.0, 1.0, 0.13));
        }
        let left_col = if muted_or_unsupported && icon_kind != 0 {
            (0.96, 0.45, 0.45, 0.96)
        } else if left_hov && mute_action.is_some() {
            (1.0, 1.0, 1.0, 0.98)
        } else {
            (0.84, 0.89, 0.96, 0.82)
        };
        self.draw_slider_flank_icon(x + 8.0, row_cy, icon_kind, false, left_col);
        if let Some(act) = mute_action {
            self.hits.push((left_icon_r, act));
        }

        // Flanking right icon
        let right_col = if muted_or_unsupported {
            (0.64, 0.69, 0.78, 0.52)
        } else {
            (0.92, 0.96, 1.0, 0.90)
        };
        self.draw_slider_flank_icon(x + w - 8.0, row_cy, icon_kind, true, right_col);

        // Slim 7px rounded track between the flanking icons
        let track_left = x + 26.0;
        let track_w = (w - 52.0).max(40.0);
        let track = rect_f(
            track_left,
            row_cy - SLIDER_TRACK_H * 0.5,
            track_w,
            SLIDER_TRACK_H,
        );
        self.draw_range_slider_track(cfg, track, val, muted_or_unsupported, target, false, None);
    }

    fn draw_slider_flank_icon(
        &self,
        cx: f32,
        cy: f32,
        icon_kind: u8,
        is_max_side: bool,
        col: (f32, f32, f32, f32),
    ) {
        match (icon_kind, is_max_side) {
            (0, false) => {
                // Dim / moon icon on left of Brightness
                self.surface.draw_arc(cx + 0.5, cy, 4.6, 52.0, 260.0, 1.35, col);
                self.surface
                    .draw_arc(cx + 2.8, cy - 1.1, 3.2, 82.0, 175.0, 1.2, col);
            }
            (0, true) => {
                // Radiant sun icon on right of Brightness
                self.surface.stroke_ellipse(cx, cy, 2.7, 2.7, 1.3, col);
                for i in 0..8 {
                    let a = (i as f32 * 45.0).to_radians();
                    self.surface.draw_line(
                        cx + 4.3 * a.cos(),
                        cy + 4.3 * a.sin(),
                        cx + 5.9 * a.cos(),
                        cy + 5.9 * a.sin(),
                        1.25,
                        col,
                    );
                }
            }
            (1, false) => {
                // Mute speaker icon on left of Output
                self.surface.draw_speaker_icon(cx - 7.5, cy, 0.0, true, col);
            }
            (1, true) => {
                // Speaker with sound waves on right of Output
                self.surface.draw_speaker_icon(cx - 7.5, cy, 0.85, false, col);
            }
            (_, false) => {
                // Mic-off icon on left of Input
                self.draw_mic_vector(cx, cy, true, col);
            }
            (_, true) => {
                // Active mic icon on right of Input
                self.draw_mic_vector(cx, cy, false, col);
            }
        }
    }

    fn draw_mic_vector(&self, cx: f32, cy: f32, muted: bool, col: (f32, f32, f32, f32)) {
        self.surface
            .fill_rounded_rect(rect_f(cx - 2.2, cy - 5.4, 4.4, 7.2), 2.2, col);
        self.surface.stroke_rounded_rect(
            rect_f(cx - 4.1, cy - 2.3, 8.2, 6.8),
            3.8,
            1.2,
            col,
        );
        self.surface
            .draw_line(cx, cy + 4.5, cx, cy + 6.8, 1.2, col);
        self.surface
            .draw_line(cx - 2.6, cy + 6.8, cx + 2.6, cy + 6.8, 1.2, col);
        if muted {
            self.surface
                .draw_line(cx - 4.8, cy - 4.8, cx + 4.8, cy + 5.6, 1.4, col);
        }
    }

    /// Renders an authentic `liquidglass.onemorethink.dev` `RangeSlider` track + morphing thumb:
    /// - Slim dark translucent unfilled rail + vibrant `#2684FF` Apple Liquid Glass active fill
    /// - Crisp luminous white stadium pill at rest (`30×17px` / compact `24×14px`)
    /// - Morphs into a live D3D11 HLSL refracting crystal lens (`52×28px` / compact `44×24px`)
    ///   with velocity squash & stretch via `draw_liquid_lens_over_surface`, bending the real
    ///   blue/dark track underneath at 120 FPS!
    #[allow(clippy::too_many_arguments)]
    fn draw_range_slider_track(
        &mut self,
        cfg: &AppConfig,
        track: D2D_RECT_F,
        val: f32,
        muted_or_unsupported: bool,
        target: DragTarget,
        compact: bool,
        clip_viewport: Option<D2D_RECT_F>,
    ) {
        let track_w = (track.right - track.left).max(1.0);
        let track_h = track.bottom - track.top;
        let track_r = track_h * 0.5;
        let track_cy = track.top + track_h * 0.5;
        let thumb_inset = if compact {
            COMPACT_SLIDER_THUMB_INSET
        } else {
            SLIDER_THUMB_INSET
        };
        let (min_x, max_x) = slider_travel_bounds(track, thumb_inset);
        let travel_w = (max_x - min_x).max(1.0);
        let v = if muted_or_unsupported {
            0.0
        } else {
            val.clamp(0.0, 1.0)
        };
        let is_active_drag = self.dragging == Some(target) && self.drag_moved;

        let anim = self
            .slider_anims
            .entry(target)
            .or_insert_with(|| SliderAnimState::new(v, travel_w));
        anim.last_track_w = travel_w;
        anim.thumb_pos.target = v;
        anim.lens_open.target = if is_active_drag { 1.0 } else { 0.0 };

        let vis_v = anim.thumb_pos.value.clamp(0.0, 1.0);
        let lens_open = anim.lens_open.value.clamp(0.0, 1.0);
        let drag_vel = anim.drag_vel_smooth;

        // 1. Slim unfilled translucent track
        self.surface
            .fill_rounded_rect(track, track_r, (1.0, 1.0, 1.0, 0.16));

        // 2. Vibrant Apple blue active fill (reaches exact thumb center so HLSL lens refracts the live edge!)
        let thumb_cx = slider_frac_to_x(vis_v, track, thumb_inset);
        let fill_w = if vis_v >= 0.995 {
            track_w
        } else if vis_v > 0.004 {
            (thumb_cx - track.left).clamp(track_h, track_w)
        } else {
            0.0
        };
        if fill_w > 0.0 {
            let fill_col = if muted_or_unsupported {
                (1.0, 1.0, 1.0, 0.22)
            } else {
                APPLE_BLUE_RGBA
            };
            self.surface.fill_rounded_rect(
                rect_f(track.left, track.top, fill_w, track_h),
                track_r,
                fill_col,
            );
        }

        // 3. Morphing RangeSlider Thumb (Rest White Pill <-> Live HLSL Refracting Liquid Glass Lens)
        let (thumb_w, thumb_h, white_alpha) =
            range_slider_thumb_geometry(lens_open, drag_vel, compact);
        let thumb_r = thumb_h * 0.5;
        let thumb_rect = rect_f(
            thumb_cx - thumb_w * 0.5,
            track_cy - thumb_h * 0.5,
            thumb_w,
            thumb_h,
        );

        // Grounded soft shadow beneath thumb
        let shadow_op = (1.0 - lens_open * 0.35).clamp(0.4, 1.0);
        self.surface.fill_rounded_rect(
            rect_f(
                thumb_rect.left - 1.2,
                thumb_rect.top + 1.4,
                thumb_w + 2.4,
                thumb_h + 1.6,
            ),
            thumb_r + 1.2,
            (0.0, 0.0, 0.03, 0.22 * shadow_op),
        );

        // Rest luminous white stadium pill (fades out cleanly as lens_open rises)
        if white_alpha > 0.01 {
            let pill_op = if muted_or_unsupported {
                0.78 * white_alpha
            } else {
                0.98 * white_alpha
            };
            self.surface
                .fill_rounded_rect(thumb_rect, thumb_r, (0.98, 0.99, 1.0, pill_op));
            self.surface.stroke_rounded_rect(
                thumb_rect,
                thumb_r,
                0.85,
                (1.0, 1.0, 1.0, 0.72 * white_alpha),
            );
            let lip_l = thumb_rect.left + thumb_r * 0.65;
            let lip_r = thumb_rect.right - thumb_r * 0.65;
            if lip_r > lip_l + 2.0 {
                self.surface.draw_line(
                    lip_l,
                    thumb_rect.top + 1.1,
                    lip_r,
                    thumb_rect.top + 1.1,
                    0.8,
                    (1.0, 1.0, 1.0, 0.85 * white_alpha),
                );
            }
        }

        // Live HLSL Backbuffer-Refracting Liquid Glass Lens while held / dragged!
        if lens_open > 0.05 && !muted_or_unsupported {
            self.surface.draw_liquid_lens_over_surface(
                cfg,
                LiquidDropletParams {
                    rect: thumb_rect,
                    radius: thumb_r,
                    opacity: lens_open,
                    accent_rgb: APPLE_BLUE_RGB,
                    accent_strength: 0.42,
                    sheer_center: 1.0,
                },
            );
        }

        // Generous grab band covering the rendered 0%/100% thumb while staying clear of flanking mute icons
        let grab_rect = rect_f(
            track.left - 5.0,
            track.top - 9.0,
            (track.right - track.left) + 10.0,
            (track.bottom - track.top) + 18.0,
        );
        let clipped_grab = match clip_viewport {
            Some(vp) => clip_rect_to_viewport(grab_rect, vp),
            None => Some(grab_rect),
        };
        if let Some(hit_rect) = clipped_grab {
            self.sliders.push(SliderTrack {
                rect: track,
                hit_rect,
                target,
                thumb_inset,
            });
        }
    }

    fn draw_wifi_picker(&mut self, cfg: &AppConfig, qc: &QuickControlsSnapshot) {
        let tokens = ThemeTokens::from_config(cfg);
        let footer_y = self.h - FOOTER_H;
        let max_bottom = footer_y - 8.0;
        let content_w = self.w - SHELL_PAD_X * 2.0;
        let mut y = CONTENT_TOP_Y;

        if let Some(ref ssid) = qc.wifi_connecting_ssid {
            let banner = rect_f(SHELL_PAD_X, y, content_w, 26.0);
            self.surface
                .fill_rounded_rect(banner, 12.0, (0.15, 0.52, 1.0, 0.22));
            self.surface
                .stroke_rounded_rect(banner, 12.0, 0.8, (0.45, 0.76, 1.0, 0.35));
            self.surface.draw_text_themed(
                cfg,
                &tr!("Connecting to {ssid}…").replace("{ssid}", ssid),
                &self.fmt_sub,
                rect_f(banner.left + 12.0, banner.top + 4.0, content_w - 24.0, 18.0),
                (0.90, 0.96, 1.0, 0.98),
            );
            y += 32.0;
        } else if let Some(ref note) = qc.status_note {
            let banner = rect_f(SHELL_PAD_X, y, content_w, 26.0);
            self.draw_glass_plate(banner, 12.0);
            self.surface.draw_text_themed(
                cfg,
                note,
                &self.fmt_sub,
                rect_f(banner.left + 12.0, banner.top + 4.0, content_w - 24.0, 18.0),
                tokens.text_secondary,
            );
            y += 32.0;
        }

        if !qc.wifi_on {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            let empty_plate = rect_f(SHELL_PAD_X, y + 16.0, content_w, 108.0);
            self.draw_glass_plate(empty_plate, 16.0);
            self.surface.draw_text_themed(
                cfg,
                tr!("Wi-Fi is turned off"),
                &self.fmt_name,
                rect_f(
                    empty_plate.left + 18.0,
                    empty_plate.top + 22.0,
                    content_w - 36.0,
                    20.0,
                ),
                tokens.text_secondary,
            );
            let btn = rect_f(empty_plate.left + 18.0, empty_plate.top + 54.0, 144.0, 34.0);
            let hov = self.is_hovered(btn);
            let pressed = self.is_action_pressed(&HitAction::ToggleWifi);
            self.surface.draw_glass_button_capsule(
                cfg,
                btn,
                17.0,
                GlassButtonStyle::TintedGlass {
                    r: 28,
                    g: 132,
                    b: 255,
                },
                if hov { 1.0 } else { 0.0 },
                if pressed { 1.0 } else { 0.0 },
                1.0,
            );
            self.surface
                .draw_text(tr!("Turn On Wi-Fi"), &self.fmt_tab, btn, (1.0, 1.0, 1.0, 0.98));
            self.hits.push((btn, HitAction::ToggleWifi));
            return;
        }

        if let Some(prompt) = self.wifi_password_prompt.as_ref() {
            let ssid = prompt.ssid.clone();
            let mut display_text = prompt.display_text();
            let is_empty = prompt.password.is_empty();
            let show_password = prompt.show_password;
            let can_submit = prompt.can_submit();

            let card = rect_f(SHELL_PAD_X, y, content_w, WIFI_PASSWORD_CARD_H);
            self.draw_glass_plate(card, 16.0);

            self.surface.draw_text(
                &tr!("Join {ssid}").replace("{ssid}", &ssid),
                &self.fmt_name,
                rect_f(card.left + 14.0, card.top + 10.0, content_w - 28.0, 18.0),
                (0.97, 0.98, 1.0, 1.0),
            );

            let input_r = rect_f(card.left + 12.0, card.top + 35.0, content_w - 24.0, 32.0);
            self.surface
                .fill_rounded_rect(input_r, 10.0, (0.04, 0.05, 0.08, 0.56));
            self.surface
                .stroke_rounded_rect(input_r, 10.0, 0.9, (1.0, 1.0, 1.0, 0.22));

            let eye_r = rect_f(input_r.right - 30.0, input_r.top + 2.0, 28.0, 28.0);
            if self.is_hovered(eye_r) {
                self.surface
                    .fill_rounded_rect(eye_r, 8.0, (1.0, 1.0, 1.0, 0.12));
            }
            let ecx = (eye_r.left + eye_r.right) * 0.5;
            let ecy = (eye_r.top + eye_r.bottom) * 0.5;
            let ecol = (0.88, 0.92, 0.98, 0.94);
            self.surface
                .draw_arc(ecx, ecy + 3.0, 7.5, -135.0, 90.0, 1.3, ecol);
            self.surface
                .draw_arc(ecx, ecy - 3.0, 7.5, 45.0, 90.0, 1.3, ecol);
            self.surface.fill_ellipse(ecx, ecy, 2.0, 2.0, ecol);
            if !show_password {
                self.surface
                    .draw_line(ecx - 6.0, ecy + 5.0, ecx + 6.0, ecy - 5.0, 1.35, ecol);
            }
            self.hits.push((eye_r, HitAction::TogglePasswordVisibility));

            let text_r = rect_f(
                input_r.left + 10.0,
                input_r.top + 6.0,
                input_r.right - input_r.left - 44.0,
                20.0,
            );
            let caret_visible = (self.caret_epoch.elapsed().as_millis() / 530).is_multiple_of(2);
            if is_empty {
                self.surface.draw_text(
                    tr!("Enter network password"),
                    &self.fmt_sub,
                    rect_f(
                        text_r.left,
                        input_r.top + 7.5,
                        text_r.right - text_r.left,
                        18.0,
                    ),
                    (0.62, 0.66, 0.74, 0.85),
                );
                if caret_visible {
                    self.surface.draw_line(
                        text_r.left + 1.0,
                        input_r.top + 7.5,
                        text_r.left + 1.0,
                        input_r.bottom - 7.5,
                        1.5,
                        (0.96, 0.97, 1.0, 1.0),
                    );
                }
            } else {
                let text_w_avail = (text_r.right - text_r.left - 4.0).max(20.0);
                let (mut shown, measured_w) =
                    fit_password_tail(&display_text, text_w_avail, |s| {
                        measure_text_width(&self.dwrite, &self.fmt_name, s)
                            .unwrap_or_else(|| s.chars().count() as f32 * 7.2)
                    });
                self.surface.draw_text_sensitive(
                    &shown,
                    &self.fmt_name,
                    text_r,
                    (0.96, 0.97, 1.0, 1.0),
                );
                wipe_password(&mut shown);
                if caret_visible {
                    let caret_x =
                        (text_r.left + measured_w.max(0.0) + 1.5).min(text_r.right - 1.5);
                    self.surface.draw_line(
                        caret_x,
                        input_r.top + 7.5,
                        caret_x,
                        input_r.bottom - 7.5,
                        1.5,
                        (0.96, 0.97, 1.0, 1.0),
                    );
                }
            }

            let btn_y = card.top + 78.0;
            let connect_r = rect_f(card.right - 104.0, btn_y, 92.0, 28.0);
            let cancel_r = rect_f(connect_r.left - 36.0, btn_y, 28.0, 28.0);

            let cancel_hov = self.is_hovered(cancel_r);
            let cancel_press = self.is_action_pressed(&HitAction::CancelWifiPassword);
            self.surface.draw_glass_button_capsule(
                cfg,
                cancel_r,
                14.0,
                GlassButtonStyle::DarkGlass,
                if cancel_hov { 1.0 } else { 0.0 },
                if cancel_press { 1.0 } else { 0.0 },
                1.0,
            );
            let ccx = (cancel_r.left + cancel_r.right) * 0.5;
            let ccy = (cancel_r.top + cancel_r.bottom) * 0.5;
            let ccol = if cancel_hov {
                (0.98, 0.99, 1.0, 1.0)
            } else {
                (0.90, 0.94, 1.0, 0.92)
            };
            self.surface
                .draw_line(ccx - 4.2, ccy - 4.2, ccx + 4.2, ccy + 4.2, 1.5, ccol);
            self.surface
                .draw_line(ccx + 4.2, ccy - 4.2, ccx - 4.2, ccy + 4.2, 1.5, ccol);
            self.hits.push((cancel_r, HitAction::CancelWifiPassword));

            let connect_hov = can_submit && self.is_hovered(connect_r);
            let connect_press = can_submit && self.is_action_pressed(&HitAction::SubmitWifiPassword);
            if can_submit {
                self.surface.draw_glass_button_capsule(
                    cfg,
                    connect_r,
                    14.0,
                    GlassButtonStyle::LightGlass,
                    if connect_hov { 1.0 } else { 0.0 },
                    if connect_press { 1.0 } else { 0.0 },
                    1.0,
                );
                self.surface
                    .draw_text(tr!("Connect"), &self.fmt_tab, connect_r, LIGHT_GLASS_INK);
                self.hits.push((connect_r, HitAction::SubmitWifiPassword));
            } else {
                self.surface
                    .fill_rounded_rect(connect_r, 14.0, (1.0, 1.0, 1.0, 0.06));
                self.surface.draw_text(
                    tr!("Connect"),
                    &self.fmt_tab,
                    connect_r,
                    (0.64, 0.68, 0.76, 0.50),
                );
            }

            y += WIFI_PASSWORD_CARD_H + 8.0;
            wipe_password(&mut display_text);
        }

        if qc.wifi_networks.is_empty() {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            let empty_plate = rect_f(SHELL_PAD_X, y, content_w, 52.0);
            self.draw_glass_plate(empty_plate, 16.0);
            self.surface.draw_text(
                if qc.wifi_scanning {
                    tr!("Scanning for nearby Wi-Fi networks…")
                } else {
                    tr!("No Wi-Fi networks found")
                },
                &self.fmt_sub,
                rect_f(empty_plate.left + 14.0, empty_plate.top + 17.0, content_w - 28.0, 18.0),
                (0.76, 0.80, 0.88, 0.92),
            );
            return;
        }

        let avail_h = (max_bottom - y).max(0.0);
        if avail_h < 12.0 + WIFI_ROW_H {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            return;
        }

        let content_h = 12.0
            + (qc.wifi_networks.len() as f32) * WIFI_ROW_STRIDE
            - (WIFI_ROW_STRIDE - WIFI_ROW_H);
        let list_h = content_h.min(avail_h);
        let max_scroll = (content_h - list_h).max(0.0);
        self.max_list_scroll_y = max_scroll;
        self.list_scroll_y = self.list_scroll_y.clamp(0.0, max_scroll);

        let list_plate = rect_f(SHELL_PAD_X, y, content_w, list_h);
        self.draw_glass_plate(list_plate, 16.0);

        let clipped = self.surface.push_rounded_clip(list_plate, 16.0);
        for (i, net) in qc.wifi_networks.iter().enumerate() {
            let ry = list_plate.top + 6.0 - self.list_scroll_y + (i as f32) * WIFI_ROW_STRIDE;
            let r = rect_f(list_plate.left + 6.0, ry, content_w - 12.0, WIFI_ROW_H);
            let Some(hit_r) = clip_rect_to_viewport(r, list_plate) else {
                continue;
            };
            if i > 0 {
                self.surface.draw_line(
                    list_plate.left + 44.0,
                    ry - 1.0,
                    list_plate.right - 12.0,
                    ry - 1.0,
                    0.75,
                    (1.0, 1.0, 1.0, 0.07),
                );
            }
            let hov = self.is_hovered(hit_r);
            if net.connected {
                self.surface.fill_rounded_rect(
                    r,
                    11.0,
                    if hov {
                        (0.15, 0.52, 1.0, 0.30)
                    } else {
                        (0.15, 0.52, 1.0, 0.22)
                    },
                );
                self.surface
                    .stroke_rounded_rect(r, 11.0, 0.85, (0.45, 0.76, 1.0, 0.44));
            } else if hov {
                self.surface
                    .fill_rounded_rect(r, 11.0, (1.0, 1.0, 1.0, 0.09));
            }

            // Signal strength arcs
            let icx = r.left + 18.0;
            let icy = r.top + WIFI_ROW_H * 0.5 + 5.0;
            let active_col = if net.connected {
                (0.55, 0.84, 1.0, 1.0)
            } else {
                (0.94, 0.96, 1.0, 0.95)
            };
            let dim_col = (1.0, 1.0, 1.0, 0.20);
            self.surface.fill_ellipse(icx, icy, 1.3, 1.3, active_col);
            self.surface.draw_arc(
                icx,
                icy,
                4.8,
                -135.0,
                90.0,
                1.35,
                if net.signal_pct >= 25 { active_col } else { dim_col },
            );
            self.surface.draw_arc(
                icx,
                icy,
                8.2,
                -135.0,
                90.0,
                1.35,
                if net.signal_pct >= 55 { active_col } else { dim_col },
            );
            self.surface.draw_arc(
                icx,
                icy,
                11.6,
                -135.0,
                90.0,
                1.35,
                if net.signal_pct >= 80 { active_col } else { dim_col },
            );

            if net.secured {
                let lx = r.right - 18.0;
                let ly = r.top + 16.0;
                let lcol = (0.78, 0.83, 0.92, 0.85);
                self.surface
                    .draw_arc(lx, ly - 1.5, 2.6, -180.0, 180.0, 1.15, lcol);
                self.surface
                    .fill_rounded_rect(rect_f(lx - 3.5, ly - 0.5, 7.0, 5.5), 1.2, lcol);
            }

            let text_w = r.right - r.left - if net.secured { 70.0 } else { 48.0 };
            self.surface.draw_text(
                &net.ssid,
                &self.fmt_name,
                rect_f(r.left + 38.0, r.top + 5.0, text_w, 18.0),
                (0.97, 0.98, 1.0, 1.0),
            );

            let (sub_txt, sub_col) = if net.connected {
                (tr!("Connected · Click to disconnect"), (0.55, 0.84, 1.0, 0.98))
            } else if net.has_profile {
                (tr!("Saved · Click to connect"), (0.76, 0.80, 0.88, 0.90))
            } else if net.security == WifiSecurity::Open {
                (tr!("Open · Click to connect"), (0.76, 0.80, 0.88, 0.90))
            } else if net.security == WifiSecurity::Enterprise {
                (tr!("Enterprise · Click to connect"), (0.68, 0.72, 0.80, 0.84))
            } else {
                (tr!("Secured · Click to enter password"), (0.68, 0.72, 0.80, 0.84))
            };
            self.surface.draw_text(
                sub_txt,
                &self.fmt_sub,
                rect_f(r.left + 38.0, r.top + 24.0, text_w, 16.0),
                sub_col,
            );

            self.hits.push((
                hit_r,
                if net.connected {
                    HitAction::DisconnectWifi {
                        interface_guid: net.interface_guid,
                        raw_ssid: net.raw_ssid.clone(),
                    }
                } else {
                    HitAction::ConnectWifi {
                        interface_guid: net.interface_guid,
                        raw_ssid: net.raw_ssid.clone(),
                        ssid: net.ssid.clone(),
                        profile_name: net.profile_name.clone(),
                        has_profile: net.has_profile,
                        security: net.security,
                    }
                },
            ));
        }
        if clipped {
            self.surface.pop_rounded_clip();
        }
        self.draw_list_scrollbar(list_plate, self.list_scroll_y, max_scroll);
    }

    fn draw_bluetooth_picker(&mut self, cfg: &AppConfig, qc: &QuickControlsSnapshot) {
        let tokens = ThemeTokens::from_config(cfg);
        let footer_y = self.h - FOOTER_H;
        let max_bottom = footer_y - 8.0;
        let content_w = self.w - SHELL_PAD_X * 2.0;
        let y = CONTENT_TOP_Y;

        if !qc.bt_on {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            let empty_plate = rect_f(SHELL_PAD_X, y + 16.0, content_w, 108.0);
            self.draw_glass_plate(empty_plate, 16.0);
            self.surface.draw_text_themed(
                cfg,
                tr!("Bluetooth is turned off"),
                &self.fmt_name,
                rect_f(
                    empty_plate.left + 18.0,
                    empty_plate.top + 22.0,
                    content_w - 36.0,
                    20.0,
                ),
                tokens.text_secondary,
            );
            let btn = rect_f(empty_plate.left + 18.0, empty_plate.top + 54.0, 162.0, 34.0);
            let hov = self.is_hovered(btn);
            let pressed = self.is_action_pressed(&HitAction::ToggleBluetooth);
            self.surface.draw_glass_button_capsule(
                cfg,
                btn,
                17.0,
                GlassButtonStyle::TintedGlass {
                    r: 28,
                    g: 132,
                    b: 255,
                },
                if hov { 1.0 } else { 0.0 },
                if pressed { 1.0 } else { 0.0 },
                1.0,
            );
            self.surface.draw_text(
                tr!("Turn On Bluetooth"),
                &self.fmt_tab,
                btn,
                (1.0, 1.0, 1.0, 0.98),
            );
            self.hits.push((btn, HitAction::ToggleBluetooth));
            return;
        }

        if qc.bt_devices.is_empty() {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            let empty_plate = rect_f(SHELL_PAD_X, y, content_w, 52.0);
            self.draw_glass_plate(empty_plate, 16.0);
            self.surface.draw_text(
                tr!("No paired Bluetooth devices"),
                &self.fmt_sub,
                rect_f(
                    empty_plate.left + 14.0,
                    empty_plate.top + 17.0,
                    content_w - 28.0,
                    18.0,
                ),
                (0.76, 0.80, 0.88, 0.92),
            );
            return;
        }

        let avail_h = (max_bottom - y).max(0.0);
        if avail_h < 12.0 + BT_ROW_H {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            return;
        }

        let content_h = 12.0
            + (qc.bt_devices.len() as f32) * BT_ROW_STRIDE
            - (BT_ROW_STRIDE - BT_ROW_H);
        let list_h = content_h.min(avail_h);
        let max_scroll = (content_h - list_h).max(0.0);
        self.max_list_scroll_y = max_scroll;
        self.list_scroll_y = self.list_scroll_y.clamp(0.0, max_scroll);

        let list_plate = rect_f(SHELL_PAD_X, y, content_w, list_h);
        self.draw_glass_plate(list_plate, 16.0);

        let clipped = self.surface.push_rounded_clip(list_plate, 16.0);
        for (i, dev) in qc.bt_devices.iter().enumerate() {
            let ry = list_plate.top + 6.0 - self.list_scroll_y + (i as f32) * BT_ROW_STRIDE;
            let r = rect_f(list_plate.left + 6.0, ry, content_w - 12.0, BT_ROW_H);
            let Some(hit_r) = clip_rect_to_viewport(r, list_plate) else {
                continue;
            };
            if i > 0 {
                self.surface.draw_line(
                    list_plate.left + 44.0,
                    ry - 1.0,
                    list_plate.right - 12.0,
                    ry - 1.0,
                    0.75,
                    (1.0, 1.0, 1.0, 0.07),
                );
            }
            let hov = self.is_hovered(hit_r);
            if dev.connected {
                self.surface.fill_rounded_rect(
                    r,
                    11.0,
                    if hov {
                        (0.15, 0.52, 1.0, 0.30)
                    } else {
                        (0.15, 0.52, 1.0, 0.22)
                    },
                );
                self.surface
                    .stroke_rounded_rect(r, 11.0, 0.85, (0.45, 0.76, 1.0, 0.44));
            } else if hov {
                self.surface
                    .fill_rounded_rect(r, 11.0, (1.0, 1.0, 1.0, 0.09));
            }

            let icx = r.left + 18.0;
            let icy = r.top + BT_ROW_H * 0.5;
            let bt_col = if dev.connected {
                (0.55, 0.84, 1.0, 1.0)
            } else {
                (0.90, 0.93, 0.98, 0.92)
            };
            self.draw_tile_icon(icx, icy, 1, bt_col);

            self.surface.draw_text(
                &dev.name,
                &self.fmt_name,
                rect_f(r.left + 38.0, r.top + 5.0, r.right - r.left - 48.0, 18.0),
                (0.97, 0.98, 1.0, 1.0),
            );

            let is_busy = qc.bt_busy_address == Some(dev.address);
            let (sub_txt, sub_col) = if is_busy {
                (
                    if dev.connected {
                        tr!("Disconnecting…")
                    } else {
                        tr!("Connecting…")
                    },
                    (0.55, 0.84, 1.0, 0.98),
                )
            } else if dev.connected {
                (tr!("Connected · Click to disconnect"), (0.55, 0.84, 1.0, 0.98))
            } else {
                (tr!("Paired · Click to connect"), (0.74, 0.78, 0.86, 0.88))
            };
            self.surface.draw_text(
                sub_txt,
                &self.fmt_sub,
                rect_f(r.left + 38.0, r.top + 23.0, r.right - r.left - 48.0, 16.0),
                sub_col,
            );

            self.hits.push((
                hit_r,
                HitAction::ToggleBluetoothDevice {
                    address: dev.address,
                    connected: dev.connected,
                },
            ));
        }
        if clipped {
            self.surface.pop_rounded_clip();
        }
        self.draw_list_scrollbar(list_plate, self.list_scroll_y, max_scroll);
    }

    fn draw_devices_tab(&mut self, cfg: &AppConfig) {
        let footer_y = self.h - FOOTER_H;
        let max_bottom = footer_y - 8.0;
        let content_w = self.w - SHELL_PAD_X * 2.0;
        let avail_h = (max_bottom - CONTENT_TOP_Y).max(0.0);
        let viewport = rect_f(SHELL_PAD_X, CONTENT_TOP_Y, content_w, avail_h);

        let group_plate_h = |count: usize| -> f32 {
            if count == 0 {
                42.0
            } else {
                12.0 + (count as f32) * DEVICE_ROW_STRIDE - (DEVICE_ROW_STRIDE - DEVICE_ROW_H)
            }
        };
        let outs = self.outputs.clone();
        let ins = self.inputs.clone();
        let total_h =
            2.0 + 20.0 + group_plate_h(outs.len()) + 14.0 + 20.0 + group_plate_h(ins.len()) + 4.0;
        let max_scroll = (total_h - avail_h).max(0.0);
        self.max_list_scroll_y = max_scroll;
        self.list_scroll_y = self.list_scroll_y.clamp(0.0, max_scroll);

        let clip_r = rect_f(SHELL_PAD_X - 2.0, CONTENT_TOP_Y, content_w + 4.0, avail_h);
        let clipped = self.surface.push_rounded_clip(clip_r, 14.0);
        let mut y = CONTENT_TOP_Y + 2.0 - self.list_scroll_y;

        self.surface.draw_text_themed(
            cfg,
            tr!("OUTPUT DEVICES"),
            &self.fmt_sec,
            rect_f(SHELL_PAD_X + 2.0, y, content_w, 15.0),
            (0.76, 0.82, 0.90, 0.86),
        );
        y += 20.0;

        y = self.draw_device_group_plate(cfg, y, viewport, content_w, &outs);
        y += 14.0;

        self.surface.draw_text_themed(
            cfg,
            tr!("INPUT DEVICES"),
            &self.fmt_sec,
            rect_f(SHELL_PAD_X + 2.0, y, content_w, 15.0),
            (0.76, 0.82, 0.90, 0.86),
        );
        y += 20.0;

        let _ = self.draw_device_group_plate(cfg, y, viewport, content_w, &ins);

        if clipped {
            self.surface.pop_rounded_clip();
        }
        self.draw_list_scrollbar(viewport, self.list_scroll_y, max_scroll);
    }

    fn draw_device_group_plate(
        &mut self,
        cfg: &AppConfig,
        y: f32,
        viewport: D2D_RECT_F,
        content_w: f32,
        devices: &[AudioDeviceInfo],
    ) -> f32 {
        let tokens = ThemeTokens::from_config(cfg);
        if devices.is_empty() {
            let empty_plate = rect_f(SHELL_PAD_X, y, content_w, 42.0);
            if clip_rect_to_viewport(empty_plate, viewport).is_some() {
                self.draw_glass_plate(empty_plate, 16.0);
                self.surface.draw_text_themed(
                    cfg,
                    tr!("No devices available"),
                    &self.fmt_sub,
                    rect_f(
                        empty_plate.left + 14.0,
                        empty_plate.top + 12.0,
                        content_w - 28.0,
                        18.0,
                    ),
                    tokens.text_muted,
                );
            }
            return empty_plate.bottom;
        }

        let plate_h = 12.0
            + (devices.len() as f32) * DEVICE_ROW_STRIDE
            - (DEVICE_ROW_STRIDE - DEVICE_ROW_H);
        let plate_r = rect_f(SHELL_PAD_X, y, content_w, plate_h);
        if clip_rect_to_viewport(plate_r, viewport).is_none() {
            return plate_r.bottom;
        }
        self.draw_glass_plate(plate_r, 16.0);

        for (i, dev) in devices.iter().enumerate() {
            let ry = plate_r.top + 6.0 + (i as f32) * DEVICE_ROW_STRIDE;
            let r = rect_f(plate_r.left + 6.0, ry, content_w - 12.0, DEVICE_ROW_H);
            let Some(hit_r) = clip_rect_to_viewport(r, viewport) else {
                continue;
            };
            if i > 0 {
                self.surface.draw_line(
                    plate_r.left + 32.0,
                    ry - 1.0,
                    plate_r.right - 12.0,
                    ry - 1.0,
                    0.75,
                    (1.0, 1.0, 1.0, 0.07),
                );
            }
            let hov = self.is_hovered(hit_r);
            if dev.is_default {
                self.surface.fill_rounded_rect(
                    r,
                    11.0,
                    if hov {
                        (0.15, 0.52, 1.0, 0.30)
                    } else {
                        (0.15, 0.52, 1.0, 0.22)
                    },
                );
                self.surface
                    .stroke_rounded_rect(r, 11.0, 0.85, (0.45, 0.76, 1.0, 0.44));
            } else if hov {
                self.surface
                    .fill_rounded_rect(r, 11.0, (1.0, 1.0, 1.0, 0.09));
            }

            if dev.is_default {
                self.surface.fill_rounded_rect(
                    rect_f(r.left + 10.0, r.top + 14.0, 8.0, 8.0),
                    4.0,
                    APPLE_BLUE_RGBA,
                );
                self.surface.stroke_rounded_rect(
                    rect_f(r.left + 10.0, r.top + 14.0, 8.0, 8.0),
                    4.0,
                    1.0,
                    (0.85, 0.94, 1.0, 0.90),
                );
            } else {
                self.surface.stroke_rounded_rect(
                    rect_f(r.left + 10.0, r.top + 14.0, 8.0, 8.0),
                    4.0,
                    1.2,
                    (1.0, 1.0, 1.0, 0.34),
                );
            }

            self.surface.draw_text_themed(
                cfg,
                &dev.name,
                &self.fmt_name,
                rect_f(r.left + 26.0, r.top + 9.0, r.right - r.left - 36.0, 18.0),
                if dev.is_default {
                    (1.0, 1.0, 1.0, 1.0)
                } else {
                    tokens.text_secondary
                },
            );
            self.hits.push((hit_r, HitAction::SelectDevice(dev.id.clone())));
        }
        plate_r.bottom
    }

    fn draw_footer(&mut self, cfg: &AppConfig, qc: &QuickControlsSnapshot) {
        let tokens = ThemeTokens::from_config(cfg);
        let footer_y = self.h - FOOTER_H;
        let btn_h = FOOTER_BTN_H;
        let btn_y = footer_y + (FOOTER_H - btn_h) * 0.5;
        let btn_r = btn_h * 0.5;

        // Right-side Unified Icon-Only GlassButtonGroup (Sound Mixer | Windows Update | Windows Settings)
        let group_w = FOOTER_GROUP_W;
        let group_r = footer_group_rect(self.w, self.h);
        let (split1_x, split2_x, snd_r, upd_r, gear_r) = triple_button_bounds(group_r);
        let hov_seg = triple_hover_segment(group_r, self.logical_mouse_pos());
        let grp_hov = hov_seg.is_some();
        let grp_press = self.is_action_pressed(&HitAction::OpenSoundSettings)
            || self.is_action_pressed(&HitAction::OpenWindowsUpdate)
            || self.is_action_pressed(&HitAction::OpenWindowsSettings);

        self.footer_group_hover.target = if grp_hov { 1.0 } else { 0.0 };
        self.footer_group_press.target = if grp_press { 1.0 } else { 0.0 };
        let g_hov_t = self.footer_group_hover.value.clamp(0.0, 1.0);
        let g_press_t = self.footer_group_press.value.clamp(0.0, 1.0);

        self.surface.draw_glass_button_capsule(
            cfg,
            group_r,
            btn_r,
            GlassButtonStyle::DarkGlass,
            g_hov_t,
            g_press_t,
            1.0,
        );

        let scale = 1.0 + 0.025 * g_hov_t - 0.020 * g_press_t;
        let gcx_mid = (group_r.left + group_r.right) * 0.5;
        let gcy_mid = (group_r.top + group_r.bottom) * 0.5;
        let sw = group_w * scale;
        let sh = btn_h * scale;
        let scaled_grp = rect_f(gcx_mid - sw * 0.5, gcy_mid - sh * 0.5, sw, sh);
        let scaled_rad = (btn_r * scale).clamp(0.0, sh * 0.5);

        // Subtle per-segment specular hover sheen inside unified GlassButtonGroup using shared dividers
        if g_hov_t > 0.02 {
            if let Some(seg_idx) = hov_seg {
                let clipped = self.surface.push_rounded_clip(scaled_grp, scaled_rad);
                let seg = match seg_idx {
                    0 => rect_f(
                        scaled_grp.left,
                        scaled_grp.top,
                        (split1_x - scaled_grp.left).max(0.0),
                        sh,
                    ),
                    1 => rect_f(
                        split1_x,
                        scaled_grp.top,
                        (split2_x - split1_x).max(0.0),
                        sh,
                    ),
                    _ => rect_f(
                        split2_x,
                        scaled_grp.top,
                        (scaled_grp.right - split2_x).max(0.0),
                        sh,
                    ),
                };
                self.surface
                    .fill_rounded_rect(seg, 0.0, (1.0, 1.0, 1.0, 0.11 * g_hov_t));
                if clipped {
                    self.surface.pop_rounded_clip();
                }
            }
        }

        // Delicate 1px inner separator hairlines at shared `split1_x` and `split2_x`
        for sx in [split1_x, split2_x] {
            self.surface.draw_line(
                sx,
                scaled_grp.top + 7.0,
                sx,
                scaled_grp.bottom - 7.0,
                1.0,
                (1.0, 1.0, 1.0, 0.18),
            );
        }

        let gcol = (0.95, 0.97, 1.0, 0.96);
        // Sound Mixer sliders glyph (left segment)
        let scx = scaled_grp.left + sw * (1.0 / 6.0);
        let scy = gcy_mid;
        self.surface
            .draw_line(scx - 6.2, scy - 3.3, scx + 6.2, scy - 3.3, 1.35, gcol);
        self.surface
            .fill_ellipse(scx - 2.0, scy - 3.3, 1.9, 1.9, gcol);
        self.surface
            .draw_line(scx - 6.2, scy + 3.3, scx + 6.2, scy + 3.3, 1.35, gcol);
        self.surface
            .fill_ellipse(scx + 2.0, scy + 3.3, 1.9, 1.9, gcol);
        self.hits.push((snd_r, HitAction::OpenSoundSettings));

        // Windows Update twin circular sync arcs with arrowheads (middle segment)
        let ucx = scaled_grp.left + sw * 0.5;
        let ucy = gcy_mid;
        let sync_r = 5.4;
        for (start_deg, end_deg) in [(-150.0f32, -30.0f32), (30.0f32, 150.0f32)] {
            self.surface
                .draw_arc(ucx, ucy, sync_r, start_deg, 120.0, 1.4, gcol);
            let rad = end_deg.to_radians();
            let (cos_a, sin_a) = (rad.cos(), rad.sin());
            let ex = ucx + sync_r * cos_a;
            let ey = ucy + sync_r * sin_a;
            let (tx, ty) = (-sin_a, cos_a);
            let (rx, ry) = (cos_a, sin_a);
            self.surface.fill_triangle(
                (ex + tx * 1.4, ey + ty * 1.4),
                (ex - tx * 1.9 + rx * 2.1, ey - ty * 1.9 + ry * 2.1),
                (ex - tx * 1.9 - rx * 2.1, ey - ty * 1.9 - ry * 2.1),
                gcol,
            );
        }
        if qc.windows_update_pending {
            let bx = ucx + 7.2;
            let by = ucy - 6.2;
            self.surface
                .fill_ellipse(bx, by, 4.2, 4.2, (0.96, 0.62, 0.04, 0.28));
            self.surface
                .fill_ellipse(bx, by, 2.3, 2.3, (0.96, 0.62, 0.04, 1.0));
        }
        self.hits.push((upd_r, HitAction::OpenWindowsUpdate));

        // Windows Settings gear glyph (right segment)
        let gear_cx = scaled_grp.left + sw * (5.0 / 6.0);
        let gear_cy = gcy_mid;
        self.surface
            .stroke_ellipse(gear_cx, gear_cy, 3.9, 3.9, 1.4, gcol);
        for i in 0..8 {
            let a = (i as f32 * 45.0).to_radians();
            self.surface.draw_line(
                gear_cx + 5.0 * a.cos(),
                gear_cy + 5.0 * a.sin(),
                gear_cx + 6.9 * a.cos(),
                gear_cy + 6.9 * a.sin(),
                1.45,
                gcol,
            );
        }
        self.hits.push((gear_r, HitAction::OpenWindowsSettings));

        // Left-side contextual GlassButton pill
        if self.tab == AudioTab::Controls && self.page == ControlPage::WifiPicker {
            let link_r = rect_f(
                SHELL_PAD_X,
                btn_y,
                group_r.left - SHELL_PAD_X - FOOTER_LEFT_GAP,
                btn_h,
            );
            let hov = self.is_hovered(link_r);
            let press = self.is_action_pressed(&HitAction::OpenWifiSettings);
            self.footer_left_hover.target = if hov { 1.0 } else { 0.0 };
            self.footer_left_press.target = if press { 1.0 } else { 0.0 };
            self.surface.draw_glass_button_capsule(
                cfg,
                link_r,
                btn_r,
                GlassButtonStyle::DarkGlass,
                self.footer_left_hover.value,
                self.footer_left_press.value,
                1.0,
            );
            self.surface.draw_text_themed(
                cfg,
                tr!("More Wi-Fi Settings  ↗"),
                &self.fmt_sub,
                rect_f(
                    link_r.left + 12.0,
                    link_r.top + 6.0,
                    link_r.right - link_r.left - 24.0,
                    20.0,
                ),
                tokens.text_secondary,
            );
            self.hits.push((link_r, HitAction::OpenWifiSettings));
            return;
        }

        if self.tab == AudioTab::Controls && self.page == ControlPage::BluetoothPicker {
            let link_r = rect_f(
                SHELL_PAD_X,
                btn_y,
                group_r.left - SHELL_PAD_X - FOOTER_LEFT_GAP,
                btn_h,
            );
            let hov = self.is_hovered(link_r);
            let press = self.is_action_pressed(&HitAction::OpenBluetoothSettings);
            self.footer_left_hover.target = if hov { 1.0 } else { 0.0 };
            self.footer_left_press.target = if press { 1.0 } else { 0.0 };
            self.surface.draw_glass_button_capsule(
                cfg,
                link_r,
                btn_r,
                GlassButtonStyle::DarkGlass,
                self.footer_left_hover.value,
                self.footer_left_press.value,
                1.0,
            );
            self.surface.draw_text_themed(
                cfg,
                tr!("Manage Bluetooth Devices  ↗"),
                &self.fmt_sub,
                rect_f(
                    link_r.left + 12.0,
                    link_r.top + 6.0,
                    link_r.right - link_r.left - 24.0,
                    20.0,
                ),
                tokens.text_secondary,
            );
            self.hits.push((link_r, HitAction::OpenBluetoothSettings));
            return;
        }

        if let Some(pct) = qc.battery_pct {
            let bat_r = rect_f(SHELL_PAD_X, btn_y, 84.0, btn_h);
            let bat_hov = self.is_hovered(bat_r);
            let bat_press = self.is_action_pressed(&HitAction::OpenBatterySettings);
            self.footer_left_hover.target = if bat_hov { 1.0 } else { 0.0 };
            self.footer_left_press.target = if bat_press { 1.0 } else { 0.0 };
            self.surface.draw_glass_button_capsule(
                cfg,
                bat_r,
                btn_r,
                GlassButtonStyle::DarkGlass,
                self.footer_left_hover.value,
                self.footer_left_press.value,
                1.0,
            );

            let bx = bat_r.left + 11.0;
            let by = bat_r.top + 10.5;
            let b_col = (0.96, 0.98, 1.0, 0.96);
            self.surface
                .stroke_rounded_rect(rect_f(bx, by, 19.0, 11.0), 2.5, 1.2, b_col);
            self.surface
                .fill_rounded_rect(rect_f(bx + 19.5, by + 3.2, 2.0, 4.6), 1.0, b_col);
            let fill_w = (15.0 * (f32::from(pct) / 100.0)).clamp(2.0, 15.0);
            let fill_col = if qc.battery_charging {
                (0.40, 0.88, 0.62, 0.96)
            } else if pct <= 20 {
                (0.95, 0.40, 0.40, 0.96)
            } else {
                (0.96, 0.98, 1.0, 0.95)
            };
            self.surface
                .fill_rounded_rect(rect_f(bx + 2.0, by + 2.0, fill_w, 7.0), 1.2, fill_col);

            if qc.battery_charging {
                let lx = bx + 9.5;
                let ly = by + 5.5;
                let bolt = (0.05, 0.08, 0.12, 0.98);
                self.surface
                    .draw_line(lx + 1.5, ly - 3.5, lx - 1.5, ly + 0.3, 1.3, bolt);
                self.surface
                    .draw_line(lx - 1.5, ly + 0.3, lx + 1.2, ly + 0.3, 1.3, bolt);
                self.surface
                    .draw_line(lx + 1.2, ly + 0.3, lx - 1.2, ly + 3.5, 1.3, bolt);
            }

            self.surface.draw_text_themed(
                cfg,
                &format!("{pct}%"),
                &self.fmt_name,
                rect_f(bx + 25.0, bat_r.top + 6.5, 44.0, 20.0),
                b_col,
            );
            self.hits.push((bat_r, HitAction::OpenBatterySettings));

            if let Some(ref note) = qc.status_note {
                let note_l = bat_r.right + 8.0;
                let note_w = (group_r.left - 8.0 - note_l).max(0.0);
                if note_w > 40.0 {
                    let note_r = rect_f(note_l, btn_y + 3.0, note_w, 26.0);
                    self.surface
                        .fill_rounded_rect(note_r, 13.0, (1.0, 1.0, 1.0, 0.07));
                    self.surface.draw_text_themed(
                        cfg,
                        note,
                        &self.fmt_sub,
                        rect_f(note_r.left + 8.0, note_r.top + 4.0, note_w - 16.0, 18.0),
                        tokens.text_secondary,
                    );
                }
            }
        } else {
            let link_r = rect_f(SHELL_PAD_X, btn_y, FOOTER_SOUND_PILL_W, btn_h);
            let link_hov = self.is_hovered(link_r);
            let link_press = self.is_action_pressed(&HitAction::OpenSoundSettings);
            self.footer_left_hover.target = if link_hov { 1.0 } else { 0.0 };
            self.footer_left_press.target = if link_press { 1.0 } else { 0.0 };
            self.surface.draw_glass_button_capsule(
                cfg,
                link_r,
                btn_r,
                GlassButtonStyle::DarkGlass,
                self.footer_left_hover.value,
                self.footer_left_press.value,
                1.0,
            );
            self.surface.draw_text_themed(
                cfg,
                tr!("Sound Settings  ↗"),
                &self.fmt_sub,
                rect_f(
                    link_r.left + 10.0,
                    link_r.top + 6.0,
                    FOOTER_SOUND_PILL_W - 20.0,
                    20.0,
                ),
                tokens.text_secondary,
            );
            self.hits.push((link_r, HitAction::OpenSoundSettings));

            if let Some(ref note) = qc.status_note {
                let note_l = link_r.right + 8.0;
                let note_w = (group_r.left - 8.0 - note_l).max(0.0);
                if note_w > 40.0 {
                    let note_r = rect_f(note_l, btn_y + 3.0, note_w, 26.0);
                    self.surface
                        .fill_rounded_rect(note_r, 13.0, (1.0, 1.0, 1.0, 0.07));
                    self.surface.draw_text_themed(
                        cfg,
                        note,
                        &self.fmt_sub,
                        rect_f(note_r.left + 8.0, note_r.top + 4.0, note_w - 16.0, 18.0),
                        tokens.text_secondary,
                    );
                }
            }
        }
    }
}

fn resolve_release_action(
    pressed: Option<HitAction>,
    hits: &[(D2D_RECT_F, HitAction)],
    x: f32,
    y: f32,
) -> Option<HitAction> {
    let pressed_act = pressed?;
    for (r, act) in hits.iter().rev() {
        if point_in_rect(x, y, *r) {
            return if *act == pressed_act {
                Some(act.clone())
            } else {
                None
            };
        }
    }
    None
}

fn should_toggle_slider_icon_mute(
    target: DragTarget,
    drag_moved: bool,
    start_pos: Option<(f32, f32)>,
    release_x: f32,
    release_y: f32,
    sliders: &[SliderTrack],
) -> bool {
    if drag_moved || !matches!(target, DragTarget::Output | DragTarget::Mic) {
        return false;
    }
    let Some((sx, sy)) = start_pos else {
        return false;
    };
    if (release_x - sx).hypot(release_y - sy) >= 3.0 {
        return false;
    }
    let Some(sl) = sliders.iter().find(|s| s.target == target) else {
        return false;
    };
    let icon_rect = rect_f(
        sl.rect.left,
        sl.rect.top,
        28.0_f32.min(sl.rect.right - sl.rect.left),
        sl.rect.bottom - sl.rect.top,
    );
    point_in_rect(sx, sy, icon_rect) && point_in_rect(release_x, release_y, icon_rect)
}

/// Shared slider thumb travel start/end X coordinates `(min_x, max_x)` used identically
/// by thumb rendering and pointer-to-value conversion so clicking the rendered `0%` / `100%`
/// thumb centers maps cleanly to `0.0` / `1.0`.
fn slider_travel_bounds(track: D2D_RECT_F, inset: f32) -> (f32, f32) {
    let w = (track.right - track.left).max(0.0);
    let eff_inset = inset.clamp(0.0, w * 0.5);
    (track.left + eff_inset, track.right - eff_inset)
}

fn slider_frac_to_x(frac: f32, track: D2D_RECT_F, inset: f32) -> f32 {
    let (min_x, max_x) = slider_travel_bounds(track, inset);
    min_x + frac.clamp(0.0, 1.0) * (max_x - min_x)
}

fn slider_x_to_frac(x: f32, track: D2D_RECT_F, inset: f32) -> f32 {
    let (min_x, max_x) = slider_travel_bounds(track, inset);
    let span = max_x - min_x;
    if span <= f32::EPSILON {
        return if x >= max_x { 1.0 } else { 0.0 };
    }
    ((x - min_x) / span).clamp(0.0, 1.0)
}

/// Shared split-button divider X and `(left_rect, right_rect)` used identically for
/// hairline painting, half-hover highlighting, and hit-testing.
fn mic_privacy_banner_label(state: &MicUsageState) -> String {
    let app = state.app_name.as_deref().map(str::trim).unwrap_or("");
    match (state.muted, app.is_empty()) {
        (false, false) => tr!("{app} · Using Mic").replace("{app}", app),
        (false, true) => tr!("Microphone Active").to_string(),
        (true, false) => tr!("{app} · Mic Muted").replace("{app}", app),
        (true, true) => tr!("Microphone Muted").to_string(),
    }
}

fn outcome_for_hit_action(action: &HitAction) -> AudioPopupOutcome {
    match action {
        HitAction::OpenSoundSettings => AudioPopupOutcome::OpenSoundSettings,
        HitAction::ToggleDnd => AudioPopupOutcome::ToggleDnd,
        HitAction::CycleAwake => AudioPopupOutcome::CycleAwake,
        HitAction::StartColorPicker => AudioPopupOutcome::StartColorPicker,
        HitAction::StartRegionSnip => AudioPopupOutcome::StartRegionSnip,
        HitAction::StartTextExtract => AudioPopupOutcome::StartTextExtract,
        _ => AudioPopupOutcome::None,
    }
}

fn focus_tools_pill_bounds(w: f32, y: f32) -> [D2D_RECT_F; 5] {
    let content_w = w - SHELL_PAD_X * 2.0;
    let pill_w = (content_w - TOOL_PILL_GAP * 4.0) / 5.0;
    std::array::from_fn(|i| {
        rect_f(
            SHELL_PAD_X + (pill_w + TOOL_PILL_GAP) * i as f32,
            y,
            pill_w,
            TOOL_PILL_H,
        )
    })
}

fn split_button_bounds(rect: D2D_RECT_F, ratio: f32) -> (f32, D2D_RECT_F, D2D_RECT_F) {
    let w = (rect.right - rect.left).max(0.0);
    let h = (rect.bottom - rect.top).max(0.0);
    let split_x = (rect.left + w * ratio.clamp(0.0, 1.0)).round();
    let left_r = rect_f(rect.left, rect.top, (split_x - rect.left).max(0.0), h);
    let right_r = rect_f(split_x, rect.top, (rect.right - split_x).max(0.0), h);
    (split_x, left_r, right_r)
}

/// Shared 3-segment GlassButtonGroup dividers `(split1_x, split2_x)` and segment rects
/// `(seg1, seg2, seg3)` used identically for segment hover sheen, vertical hairlines, and hit-testing.
fn triple_button_bounds(
    rect: D2D_RECT_F,
) -> (f32, f32, D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
    let w = (rect.right - rect.left).max(0.0);
    let h = (rect.bottom - rect.top).max(0.0);
    let split1_x = (rect.left + w / 3.0).round();
    let split2_x = (rect.left + (w * 2.0) / 3.0).round();
    let seg1 = rect_f(rect.left, rect.top, (split1_x - rect.left).max(0.0), h);
    let seg2 = rect_f(split1_x, rect.top, (split2_x - split1_x).max(0.0), h);
    let seg3 = rect_f(split2_x, rect.top, (rect.right - split2_x).max(0.0), h);
    (split1_x, split2_x, seg1, seg2, seg3)
}

fn footer_group_rect(w: f32, h: f32) -> D2D_RECT_F {
    let footer_y = h - FOOTER_H;
    let btn_y = footer_y + (FOOTER_H - FOOTER_BTN_H) * 0.5;
    rect_f(w - SHELL_PAD_X - FOOTER_GROUP_W, btn_y, FOOTER_GROUP_W, FOOTER_BTN_H)
}

/// Resolves which 3-segment footer button `(0, 1, 2)` is hovered in exact reverse hit order
/// (`seg3` -> `seg2` -> `seg1`), matching `hits.iter().rev()` tie-breaking at `split1_x` / `split2_x`.
fn triple_hover_segment(group_r: D2D_RECT_F, pos: Option<(f32, f32)>) -> Option<usize> {
    let (mx, my) = pos?;
    let (_, _, seg1, seg2, seg3) = triple_button_bounds(group_r);
    if point_in_rect(mx, my, seg3) {
        Some(2)
    } else if point_in_rect(mx, my, seg2) {
        Some(1)
    } else if point_in_rect(mx, my, seg1) {
        Some(0)
    } else {
        None
    }
}

/// Clips `rect` strictly to `viewport`, returning `None` when completely outside.
fn clip_rect_to_viewport(rect: D2D_RECT_F, viewport: D2D_RECT_F) -> Option<D2D_RECT_F> {
    let left = rect.left.max(viewport.left);
    let top = rect.top.max(viewport.top);
    let right = rect.right.min(viewport.right);
    let bottom = rect.bottom.min(viewport.bottom);
    if right > left + 0.5 && bottom > top + 0.5 {
        Some(D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        })
    } else {
        None
    }
}

/// Applies a mouse-wheel `delta` (Win32 `WHEEL_DELTA = 120` units) to `scroll_y` clamped
/// within `0.0..=max_scroll`.
fn apply_scroll_delta(scroll_y: f32, max_scroll: f32, delta: f32, step_px: f32) -> f32 {
    if !delta.is_finite() || max_scroll <= 0.0 {
        return 0.0;
    }
    (scroll_y - (delta / 120.0) * step_px).clamp(0.0, max_scroll)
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

fn measure_text_width(
    dwrite: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    text: &str,
) -> Option<f32> {
    if text.is_empty() {
        return Some(0.0);
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let width = unsafe {
        let layout = dwrite.CreateTextLayout(&wide, fmt, 10_000.0, 30.0).ok();
        let res = layout.and_then(|l| {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut metrics).ok()?;
            Some(metrics.widthIncludingTrailingWhitespace.max(metrics.width))
        });
        for w in &mut wide {
            std::ptr::write_volatile(w, 0);
        }
        res
    };
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    width
}

fn fit_password_tail<F: Fn(&str) -> f32>(text: &str, max_width: f32, measure: F) -> (String, f32) {
    let full_w = measure(text);
    if full_w <= max_width {
        return (text.to_string(), full_w);
    }
    for (idx, _) in text.char_indices() {
        let slice = &text[idx..];
        let w = measure(slice);
        if w <= max_width {
            return (slice.to_string(), w);
        }
    }
    (String::new(), 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_hit_math_matches_thumb_travel_bounds() {
        let track = rect_f(56.0, 200.0, 264.0, SLIDER_TRACK_H);
        for inset in [SLIDER_THUMB_INSET, COMPACT_SLIDER_THUMB_INSET] {
            let (min_x, max_x) = slider_travel_bounds(track, inset);
            assert!((min_x - (track.left + inset)).abs() < 1e-5);
            assert!((max_x - (track.right - inset)).abs() < 1e-5);

            // Clicking the exact rendered 0% thumb center must map strictly to 0.0 (never unmute/bump)
            let zero_thumb_cx = slider_frac_to_x(0.0, track, inset);
            assert_eq!(zero_thumb_cx, min_x);
            assert_eq!(slider_x_to_frac(zero_thumb_cx, track, inset), 0.0);
            assert_eq!(slider_x_to_frac(track.left, track, inset), 0.0);
            assert_eq!(slider_x_to_frac(track.left - 10.0, track, inset), 0.0);

            // Clicking the exact rendered 100% thumb center must map strictly to 1.0
            let full_thumb_cx = slider_frac_to_x(1.0, track, inset);
            assert_eq!(full_thumb_cx, max_x);
            assert_eq!(slider_x_to_frac(full_thumb_cx, track, inset), 1.0);
            assert_eq!(slider_x_to_frac(track.right, track, inset), 1.0);
            assert_eq!(slider_x_to_frac(track.right + 10.0, track, inset), 1.0);

            // Midpoint round-trips cleanly
            let mid_x = slider_frac_to_x(0.5, track, inset);
            assert!((slider_x_to_frac(mid_x, track, inset) - 0.5).abs() < 1e-5);
        }
    }

    #[test]
    fn unfold_transform_inverse_maps_pointer_back_to_exact_logical_target() {
        let w = AUDIO_W as f32;
        let h = AUDIO_H as f32;
        let (scale, offset_y, _) = open_unfold_layout(0.25, w, h);
        let tf = UnfoldTransform {
            scale,
            offset_y,
            pivot_x: w * 0.5,
            pivot_y: h * 0.5,
        };
        assert!(tf.is_active());

        for (lx, ly) in [(24.0, 62.0), (188.0, 296.0), (350.0, 560.0)] {
            let (rx, ry) = tf.to_rendered(lx, ly);
            let (inv_x, inv_y) = tf.to_logical(rx, ry);
            assert!((inv_x - lx).abs() < 1e-4, "expected x={lx}, got {inv_x}");
            assert!((inv_y - ly).abs() < 1e-4, "expected y={ly}, got {inv_y}");
        }

        let ident = UnfoldTransform::identity(w, h);
        assert!(!ident.is_active());
        assert_eq!(ident.to_logical(123.5, 456.25), (123.5, 456.25));
    }

    #[test]
    fn split_button_bounds_share_exact_divider_between_paint_and_hits() {
        let tile = rect_f(16.0, 54.0, 108.0, TILE_BOX_H);
        let (split_x, left_r, right_r) = split_button_bounds(tile, 0.64);
        assert_eq!(left_r.left, tile.left);
        assert_eq!(left_r.right, split_x);
        assert_eq!(right_r.left, split_x);
        assert_eq!(right_r.right, tile.right);
        assert!(point_in_rect(split_x - 0.25, tile.top + 10.0, left_r));
        assert!(!point_in_rect(split_x - 0.25, tile.top + 10.0, right_r));
        assert!(point_in_rect(split_x + 0.25, tile.top + 10.0, right_r));
        assert!(!point_in_rect(split_x + 0.25, tile.top + 10.0, left_r));
    }

    #[test]
    fn list_scroll_and_viewport_clip_block_offscreen_rows() {
        let viewport = rect_f(16.0, 54.0, 344.0, 200.0);
        // Row completely above viewport -> clipped away (unclickable)
        let above = rect_f(22.0, 4.0, 332.0, WIFI_ROW_H);
        assert!(clip_rect_to_viewport(above, viewport).is_none());

        // Row completely below viewport -> clipped away (unclickable)
        let below = rect_f(22.0, 260.0, 332.0, WIFI_ROW_H);
        assert!(clip_rect_to_viewport(below, viewport).is_none());

        // Partially visible row crossing bottom edge -> hit rect strictly clamped to viewport.bottom
        let partial = rect_f(22.0, 232.0, 332.0, WIFI_ROW_H);
        let clipped = clip_rect_to_viewport(partial, viewport).expect("partially visible");
        assert_eq!(clipped.top, 232.0);
        assert_eq!(clipped.bottom, viewport.bottom);
        assert!(!point_in_rect(100.0, viewport.bottom + 2.0, clipped));
        assert!(point_in_rect(100.0, viewport.bottom - 2.0, clipped));

        // Wheel scroll clamps cleanly to [0, max_scroll]
        let mut scroll_y = 0.0;
        let max_scroll = 144.0;
        scroll_y = apply_scroll_delta(scroll_y, max_scroll, -120.0, WIFI_ROW_STRIDE);
        assert!((scroll_y - WIFI_ROW_STRIDE).abs() < 1e-4);
        scroll_y = apply_scroll_delta(scroll_y, max_scroll, -1200.0, WIFI_ROW_STRIDE);
        assert_eq!(scroll_y, max_scroll);
        scroll_y = apply_scroll_delta(scroll_y, max_scroll, 1200.0, WIFI_ROW_STRIDE);
        assert_eq!(scroll_y, 0.0);
    }

    #[test]
    fn control_center_layout_fits_within_popup_bounds_without_overlap() {
        let w = AUDIO_W as f32;
        let h = AUDIO_H as f32;
        let footer_y = h - FOOTER_H;
        let max_bottom = footer_y - 8.0;
        let content_w = w - SHELL_PAD_X * 2.0;

        // 2x3 quick toggle grid horizontal + vertical fit
        let tile_w = (content_w - TILE_GAP * 2.0) / 3.0;
        assert!(tile_w >= 100.0, "tile_w should be generous, got {tile_w}");
        assert!(SHELL_PAD_X + tile_w * 3.0 + TILE_GAP * 2.0 <= w - SHELL_PAD_X + 0.01);

        let mut y = CONTENT_TOP_Y;
        assert!(y > HEADER_BOTTOM_Y);
        y += TILE_ROW_STRIDE * 2.0;

        // Focus & Tools 5-pill Liquid Glass bar sits strictly between Row 2 and Sliders Plate
        let tool_pills = focus_tools_pill_bounds(w, y);
        for pill in tool_pills {
            assert!(pill.top >= CONTENT_TOP_Y + TILE_ROW_STRIDE * 2.0 - 0.01);
            assert!(pill.left >= SHELL_PAD_X - 0.01 && pill.right <= w - SHELL_PAD_X + 0.01);
        }
        y += TOOL_PILL_H + TOOL_PILL_BOTTOM_GAP;
        assert!(tool_pills.iter().all(|p| p.bottom < y));

        // Single translucent sliders plate (Display, Output, Input)
        let plate_h = SLIDER_PLATE_PAD_Y * 2.0
            + SLIDER_ROW_STRIDE * 2.0
            + SLIDER_HEADER_H
            + 3.0
            + SLIDER_TRACK_BAND_H;
        y += plate_h + 10.0;
        y += 19.0; // APP VOLUME MIXER header

        // At least 3 app rows fit cleanly inside the mixer plate above the footer
        let mixer_3_h = APP_PLATE_PAD_Y * 2.0 + APP_ROW_H * 3.0 + APP_ROW_GAP * 2.0;
        assert!(
            y + mixer_3_h <= max_bottom,
            "3 app mixer rows ({}) must fit above max_bottom ({max_bottom})",
            y + mixer_3_h
        );

        // Subpage rows fit strictly above footer (including inline Wi-Fi password card)
        assert!(CONTENT_TOP_Y + 32.0 + 12.0 + WIFI_ROW_H <= max_bottom);
        assert!(
            CONTENT_TOP_Y + 32.0 + WIFI_PASSWORD_CARD_H + 8.0 + 12.0 + WIFI_ROW_H <= max_bottom
        );
        assert!(CONTENT_TOP_Y + 12.0 + BT_ROW_H <= max_bottom);
        assert!(footer_y + (FOOTER_H - 32.0) * 0.5 + 32.0 <= h);
    }

    #[test]
    fn range_slider_thumb_morphs_from_rest_pill_to_refracting_lens_with_velocity_stretch() {
        // Standard slider at rest: exact 30x17 white pill
        let (rw, rh, r_white) = range_slider_thumb_geometry(0.0, 0.0, false);
        assert!((rw - 30.0).abs() < 1e-4);
        assert!((rh - 17.0).abs() < 1e-4);
        assert!((r_white - 1.0).abs() < 1e-4);

        // Standard slider held stationary: 52x28 transparent refracting glass lens
        let (dw, dh, d_white) = range_slider_thumb_geometry(1.0, 0.0, false);
        assert!((dw - 52.0).abs() < 1e-4);
        assert!((dh - 28.0).abs() < 1e-4);
        assert_eq!(d_white, 0.0);

        // Standard slider dragged fast: liquid squash & stretch clamped at +8px W, -3px H
        let (vw, vh, _) = range_slider_thumb_geometry(1.0, 2000.0, false);
        assert!((vw - 60.0).abs() < 1e-4, "expected 52+8=60, got {vw}");
        assert!((vh - 25.0).abs() < 1e-4, "expected 28-3=25, got {vh}");

        // Compact App Mixer slider: 24x14 rest -> 44x24 drag
        let (crw, crh, _) = range_slider_thumb_geometry(0.0, 0.0, true);
        assert!((crw - 24.0).abs() < 1e-4);
        assert!((crh - 14.0).abs() < 1e-4);
        let (cdw, cdh, _) = range_slider_thumb_geometry(1.0, 0.0, true);
        assert!((cdw - 44.0).abs() < 1e-4);
        assert!((cdh - 24.0).abs() < 1e-4);
    }

    #[test]
    fn glass_tabs_spring_travels_expands_in_flight_and_settles_cleanly() {
        let seg_bg = rect_f(AUDIO_W as f32 - SHELL_PAD_X - 150.0, 13.0, 150.0, 28.0);
        let mut tab_x = Spring::new(0.0, 360.0, 29.0);

        let (rest_rect, rest_flight) = glass_tabs_lens_geometry(seg_bg, &tab_x);
        let rest_w = rest_rect.right - rest_rect.left;
        assert_eq!(rest_flight, 0.0);
        assert!((rest_w - 72.0).abs() < 1e-3);

        // Trigger switch to Devices (target = 1.0)
        tab_x.target = 1.0;
        let mut saw_expanded_flight = false;
        for _ in 0..120 {
            tab_x.step(1.0 / 60.0);
            let (cur_rect, flight) = glass_tabs_lens_geometry(seg_bg, &tab_x);
            if flight > 0.4 && (cur_rect.right - cur_rect.left) > rest_w + 2.0 {
                saw_expanded_flight = true;
            }
        }
        assert!(
            saw_expanded_flight,
            "GlassTabs lens should expand and engage refraction while traveling"
        );
        assert!(tab_x.is_settled());
        let (end_rect, end_flight) = glass_tabs_lens_geometry(seg_bg, &tab_x);
        assert_eq!(end_flight, 0.0);
        assert!(end_rect.left > rest_rect.left + 70.0);
    }

    #[test]
    fn open_unfold_transform_stays_within_popup_bounds_and_settles() {
        let w = AUDIO_W as f32;
        let h = AUDIO_H as f32;
        let mut open = Spring::new(0.0, 340.0, 36.0);
        open.target = 1.0;

        for _ in 0..150 {
            let (scale, y_off, rect) = open_unfold_layout(open.value, w, h);
            assert!((0.94..=1.0).contains(&scale));
            assert!((0.0..=12.0).contains(&y_off));
            assert!(rect.left >= -0.01 && rect.top >= -0.01);
            assert!(rect.right <= w + 0.01 && rect.bottom <= h + 0.01);
            open.step(1.0 / 60.0);
        }
        assert!(open.is_settled());
        let (scale, y_off, rect) = open_unfold_layout(open.value, w, h);
        assert!((scale - 1.0).abs() < 1e-4);
        assert!(y_off.abs() < 1e-4);
        assert!((rect.left).abs() < 1e-4 && (rect.top).abs() < 1e-4);
        assert!((rect.right - w).abs() < 1e-4 && (rect.bottom - h).abs() < 1e-4);
    }

    #[test]
    fn release_does_not_fire_if_wifi_row_shifted_between_press_and_release() {
        let row0 = rect_f(12.0, CONTENT_TOP_Y, 352.0, WIFI_ROW_H);
        let row1 = rect_f(12.0, CONTENT_TOP_Y + WIFI_ROW_STRIDE, 352.0, WIFI_ROW_H);
        let guid = [1u8; 16];
        let corp = HitAction::ConnectWifi {
            interface_guid: guid,
            raw_ssid: b"CorpWiFi".to_vec(),
            ssid: "CorpWiFi".into(),
            profile_name: Some("CorpWiFi".into()),
            has_profile: true,
            security: WifiSecurity::Wpa2Psk,
        };
        let guest = HitAction::ConnectWifi {
            interface_guid: guid,
            raw_ssid: b"GuestWiFi".to_vec(),
            ssid: "GuestWiFi".into(),
            profile_name: None,
            has_profile: false,
            security: WifiSecurity::Open,
        };

        let click_x = 120.0;
        let click_y = row0.top + 18.0;

        let initial_hits = vec![(row0, corp.clone()), (row1, guest.clone())];
        assert_eq!(
            resolve_release_action(Some(corp.clone()), &initial_hits, click_x, click_y),
            Some(corp.clone())
        );

        let reordered_hits = vec![(row0, guest), (row1, corp.clone())];
        assert_eq!(
            resolve_release_action(Some(corp), &reordered_hits, click_x, click_y),
            None
        );
    }

    #[test]
    fn slider_icon_mute_requires_release_within_3px_and_inside_icon_rect() {
        let out_track = rect_f(22.0, 260.0, 332.0, 28.0);
        let sliders = vec![SliderTrack {
            rect: out_track,
            hit_rect: out_track,
            target: DragTarget::Output,
            thumb_inset: SLIDER_THUMB_INSET,
        }];

        assert!(should_toggle_slider_icon_mute(
            DragTarget::Output,
            false,
            Some((36.0, 274.0)),
            37.5,
            274.5,
            &sliders
        ));
        assert!(!should_toggle_slider_icon_mute(
            DragTarget::Output,
            true,
            Some((36.0, 274.0)),
            36.5,
            274.0,
            &sliders
        ));
        assert!(!should_toggle_slider_icon_mute(
            DragTarget::Output,
            false,
            Some((36.0, 274.0)),
            39.5,
            274.0,
            &sliders
        ));
        assert!(!should_toggle_slider_icon_mute(
            DragTarget::Output,
            false,
            Some((49.0, 274.0)),
            51.0,
            274.0,
            &sliders
        ));
        assert!(!should_toggle_slider_icon_mute(
            DragTarget::Output,
            false,
            Some((21.0, 274.0)),
            23.0,
            274.0,
            &sliders
        ));
        assert!(!should_toggle_slider_icon_mute(
            DragTarget::Brightness,
            false,
            Some((36.0, 274.0)),
            36.0,
            274.0,
            &sliders
        ));
    }

    #[test]
    fn wifi_password_prompt_typing_backspace_toggle_esc_and_enter() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};

        let mut prompt = Some(WifiPasswordPrompt::new(
            [7u8; 16],
            b"HomeNet".to_vec(),
            "HomeNet".into(),
            WifiSecurity::Wpa2Psk,
        ));

        for ch in "pass123".chars() {
            assert!(prompt.as_mut().unwrap().handle_char(ch));
        }
        assert_eq!(prompt.as_ref().unwrap().password, "pass123");
        assert!(!prompt.as_ref().unwrap().can_submit(), "7 chars < 8");

        assert!(!prompt.as_mut().unwrap().handle_char('\n'));
        assert!(!prompt.as_mut().unwrap().handle_char('\t'));
        assert!(!prompt.as_mut().unwrap().handle_char('é'));
        assert!(!prompt.as_mut().unwrap().handle_char('🔒'));
        assert!(!prompt.as_mut().unwrap().handle_char('中'));

        let buf_ptr = prompt.as_ref().unwrap().password.as_ptr();
        let old_len = prompt.as_ref().unwrap().password.len();
        assert!(prompt.as_mut().unwrap().handle_char('\x08'));
        assert_eq!(prompt.as_ref().unwrap().password, "pass12");
        assert_eq!(unsafe { *buf_ptr.add(old_len - 1) }, 0);

        assert_eq!(prompt.as_ref().unwrap().display_text(), "••••••");
        prompt.as_mut().unwrap().show_password = true;
        assert_eq!(prompt.as_ref().unwrap().display_text(), "pass12");
        prompt.as_mut().unwrap().show_password = false;

        assert!(prompt.as_mut().unwrap().handle_char('3'));
        assert!(prompt.as_mut().unwrap().handle_char('4'));
        assert!(prompt.as_ref().unwrap().can_submit());

        let handle_key = |state: &mut Option<WifiPasswordPrompt>, vk: u16| -> Option<String> {
            if vk == VK_ESCAPE.0 {
                if let Some(mut p) = state.take() {
                    p.password.clear();
                }
                None
            } else if vk == VK_RETURN.0 {
                if state.as_ref().is_some_and(WifiPasswordPrompt::can_submit) {
                    state.take().map(|mut p| std::mem::take(&mut p.password))
                } else {
                    None
                }
            } else {
                None
            }
        };

        assert_eq!(
            handle_key(&mut prompt, VK_RETURN.0).as_deref(),
            Some("pass1234")
        );
        assert!(prompt.is_none());

        let mut esc_prompt = Some(WifiPasswordPrompt::new(
            [7u8; 16],
            b"HomeNet".to_vec(),
            "HomeNet".into(),
            WifiSecurity::Wpa3Sae,
        ));
        esc_prompt.as_mut().unwrap().handle_char('a');
        assert_eq!(handle_key(&mut esc_prompt, VK_ESCAPE.0), None);
        assert!(esc_prompt.is_none());
    }

    #[test]
    fn wpa2_allows_64_hex_key_while_wpa3_caps_at_63_and_wipe_zeroes_bytes() {
        let mut wpa2 = WifiPasswordPrompt::new(
            [1u8; 16],
            b"LabNet".to_vec(),
            "LabNet".into(),
            WifiSecurity::Wpa2Psk,
        );
        let hex64 = "0123456789abcdefABCDEF01234567890123456789abcdefABCDEF0123456789";
        assert_eq!(hex64.len(), 64);
        for ch in hex64.chars() {
            assert!(wpa2.handle_char(ch));
        }
        assert_eq!(wpa2.password.len(), 64);
        assert!(
            wpa2.can_submit(),
            "valid 64-hex WPA2 key must be submittable"
        );
        assert!(!wpa2.handle_char('f'), "65th char must be rejected");

        let mut non_hex64 = "z".repeat(64);
        assert!(!can_submit_password(WifiSecurity::Wpa2Psk, &non_hex64));
        wipe_password(&mut non_hex64);
        assert!(non_hex64.is_empty());

        let mut wpa3 = WifiPasswordPrompt::new(
            [2u8; 16],
            b"SaeNet".to_vec(),
            "SaeNet".into(),
            WifiSecurity::Wpa3Sae,
        );
        for (i, ch) in hex64.chars().enumerate() {
            let accepted = wpa3.handle_char(ch);
            assert_eq!(accepted, i < 63);
        }
        assert_eq!(wpa3.password.len(), 63);
        assert!(wpa3.can_submit());
        assert!(!can_submit_password(WifiSecurity::Wpa3Sae, hex64));

        let mut secret = String::from("SuperSecretKey!");
        let ptr = secret.as_ptr();
        let cap = secret.capacity();
        assert!(cap >= 15);
        wipe_password(&mut secret);
        assert!(secret.is_empty());
        let wiped_slice = unsafe { std::slice::from_raw_parts(ptr, 15) };
        assert!(wiped_slice.iter().all(|&b| b == 0));
    }

    #[test]
    fn triple_button_bounds_and_footer_pills_never_overlap_and_middle_hits_windows_update() {
        let group_r = footer_group_rect(AUDIO_W as f32, AUDIO_H as f32);
        let (split1_x, split2_x, snd_r, upd_r, gear_r) = triple_button_bounds(group_r);

        assert_eq!(snd_r.left, group_r.left);
        assert_eq!(snd_r.right, split1_x);
        assert_eq!(upd_r.left, split1_x);
        assert_eq!(upd_r.right, split2_x);
        assert_eq!(gear_r.left, split2_x);
        assert_eq!(gear_r.right, group_r.right);
        assert_eq!(snd_r.right - snd_r.left, 32.0);
        assert_eq!(upd_r.right - upd_r.left, 32.0);
        assert_eq!(gear_r.right - gear_r.left, 32.0);
        assert_eq!(snd_r.top, group_r.top);
        assert_eq!(snd_r.bottom, group_r.bottom);

        let hits = vec![
            (snd_r, HitAction::OpenSoundSettings),
            (upd_r, HitAction::OpenWindowsUpdate),
            (gear_r, HitAction::OpenWindowsSettings),
        ];
        let mid_x = (upd_r.left + upd_r.right) * 0.5;
        let mid_y = (upd_r.top + upd_r.bottom) * 0.5;
        assert_eq!(
            resolve_release_action(Some(HitAction::OpenWindowsUpdate), &hits, mid_x, mid_y),
            Some(HitAction::OpenWindowsUpdate)
        );
        assert!(!point_in_rect(mid_x, mid_y, snd_r));
        assert!(!point_in_rect(mid_x, mid_y, gear_r));

        // Exact divider pixels must match identically between hover segment and click target
        let expected_for_seg = |seg: usize| match seg {
            0 => HitAction::OpenSoundSettings,
            1 => HitAction::OpenWindowsUpdate,
            _ => HitAction::OpenWindowsSettings,
        };
        for (px, expected_seg) in [(split1_x, 1usize), (split2_x, 2usize)] {
            let hov_seg = triple_hover_segment(group_r, Some((px, mid_y))).expect("inside group");
            assert_eq!(hov_seg, expected_seg);
            let pressed = hits
                .iter()
                .rev()
                .find(|(r, _)| point_in_rect(px, mid_y, *r))
                .map(|(_, act)| act.clone());
            assert_eq!(pressed, Some(expected_for_seg(hov_seg)));
            assert_eq!(
                resolve_release_action(pressed, &hits, px, mid_y),
                Some(expected_for_seg(hov_seg))
            );
        }

        // Left contextual pills at AUDIO_W = 376 must stay strictly left of group_r
        // and leave >= 98px for desktop qc.status_note beside Sound Settings pill
        let picker_pill = rect_f(
            SHELL_PAD_X,
            group_r.top,
            group_r.left - SHELL_PAD_X - FOOTER_LEFT_GAP,
            FOOTER_BTN_H,
        );
        let battery_pill = rect_f(SHELL_PAD_X, group_r.top, 84.0, FOOTER_BTN_H);
        let sound_pill = rect_f(SHELL_PAD_X, group_r.top, FOOTER_SOUND_PILL_W, FOOTER_BTN_H);
        assert!(picker_pill.right <= group_r.left - FOOTER_LEFT_GAP);
        assert!(battery_pill.right < group_r.left);
        assert!(sound_pill.right < group_r.left);
        let desktop_note_w = group_r.left - 8.0 - (sound_pill.right + 8.0);
        assert!(desktop_note_w >= 98.0, "expected >= 98px, got {desktop_note_w}");
    }

    #[test]
    fn focus_tools_pills_fit_without_overlap_above_sliders_and_dispatch_actions() {
        let w = AUDIO_W as f32;
        let row2_cap_bottom = CONTENT_TOP_Y + TILE_ROW_STRIDE * 2.0 - TILE_ROW_GAP;
        let tools_y = CONTENT_TOP_Y + TILE_ROW_STRIDE * 2.0;
        let slider_plate_top = tools_y + TOOL_PILL_H + TOOL_PILL_BOTTOM_GAP;
        let pills = focus_tools_pill_bounds(w, tools_y);

        // 5 equal 64x30px pills across 344px content width with 6px gaps, fitting inside AUDIO_W
        let expected_w = (w - SHELL_PAD_X * 2.0 - TOOL_PILL_GAP * 4.0) / 5.0;
        assert!((expected_w - 64.0).abs() < 1e-4);
        for (i, pill) in pills.iter().enumerate() {
            assert!((pill.right - pill.left - expected_w).abs() < 1e-4);
            assert!((pill.bottom - pill.top - TOOL_PILL_H).abs() < 1e-4);
            assert!(pill.left >= SHELL_PAD_X - 1e-4);
            assert!(pill.right <= w - SHELL_PAD_X + 1e-4);
            assert!(pill.top > row2_cap_bottom, "pill {i} must sit below Row 2");
            assert!(
                pill.bottom < slider_plate_top,
                "pill {i} must sit strictly above Sliders Plate"
            );
            if i > 0 {
                assert!((pill.left - pills[i - 1].right - TOOL_PILL_GAP).abs() < 1e-4);
            }
        }
        assert!((pills[4].right - (w - SHELL_PAD_X)).abs() < 1e-4);

        // Click-dispatch resolves exact HitAction and AudioPopupOutcome per pill
        let cases = [
            (pills[0], HitAction::ToggleDnd, AudioPopupOutcome::ToggleDnd),
            (pills[1], HitAction::CycleAwake, AudioPopupOutcome::CycleAwake),
            (
                pills[2],
                HitAction::StartColorPicker,
                AudioPopupOutcome::StartColorPicker,
            ),
            (
                pills[3],
                HitAction::StartRegionSnip,
                AudioPopupOutcome::StartRegionSnip,
            ),
            (
                pills[4],
                HitAction::StartTextExtract,
                AudioPopupOutcome::StartTextExtract,
            ),
        ];
        let hits: Vec<(D2D_RECT_F, HitAction)> = cases
            .iter()
            .map(|(pill, action, _)| (*pill, action.clone()))
            .collect();
        for (idx, (pill, expected_action, expected_outcome)) in cases.iter().enumerate() {
            let cx = (pill.left + pill.right) * 0.5;
            let cy = (pill.top + pill.bottom) * 0.5;
            for (other_idx, other_pill) in pills.iter().enumerate() {
                assert_eq!(point_in_rect(cx, cy, *other_pill), idx == other_idx);
            }
            let resolved = resolve_release_action(Some(expected_action.clone()), &hits, cx, cy);
            assert_eq!(resolved.as_ref(), Some(expected_action));
            assert_eq!(
                outcome_for_hit_action(resolved.as_ref().unwrap()),
                *expected_outcome
            );
        }
    }

    #[test]
    fn mic_privacy_banner_formats_active_and_muted_labels_and_fits_controls_height() {
        let active_app = MicUsageState {
            active: true,
            app_name: Some("Discord".to_string()),
            muted: false,
        };
        assert_eq!(mic_privacy_banner_label(&active_app), "Discord · Using Mic");

        let muted_app = MicUsageState {
            active: true,
            app_name: Some("Discord".to_string()),
            muted: true,
        };
        assert_eq!(mic_privacy_banner_label(&muted_app), "Discord · Mic Muted");

        let generic = MicUsageState {
            active: true,
            app_name: None,
            muted: false,
        };
        assert_eq!(mic_privacy_banner_label(&generic), "Microphone Active");

        // Verify Controls tab still leaves room for App Volume Mixer when mic banner is visible
        let y_after_sliders = CONTENT_TOP_Y
            + (MIC_BANNER_H + MIC_BANNER_GAP)
            + TILE_ROW_STRIDE * 2.0
            + (TOOL_PILL_H + TOOL_PILL_BOTTOM_GAP)
            + (SLIDER_PLATE_PAD_Y * 2.0 + SLIDER_ROW_STRIDE * 2.0 + SLIDER_HEADER_H + SLIDER_TRACK_BAND_H)
            + 10.0
            + 19.0;
        let max_bottom = (AUDIO_H as f32) - FOOTER_H - 8.0;
        assert!(
            max_bottom - y_after_sliders >= APP_PLATE_PAD_Y * 2.0 + APP_ROW_H,
            "Control Center must still fit App Volume Mixer with mic banner visible"
        );
    }
}
