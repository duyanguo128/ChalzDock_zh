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
use crate::sys::monitors::{DisplayTopology, MonitorSnapshot, MonitorsState};
use crate::sys::power::{
    BatteryDeviceKind, BatteryHealth, ConnectedBatteryDevice, ConnectedPeripheral,
    PeripheralTransport,
};
use crate::sys::quick_controls::{
    open_accessibility_settings, open_battery_settings, open_bluetooth_settings,
    open_wifi_settings, open_windows_settings, open_windows_update, trigger_live_captions,
    QuickControlsController, QuickControlsSnapshot, WifiSecurity,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};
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
const LIVE_CAPTIONS_PULSE_SECS: f32 = 0.6;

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
const DEVICE_ROW_H: f32 = 38.0;
const DEVICE_ROW_STRIDE: f32 = 40.0;
const DEVICE_SECTION_HEADER_H: f32 = 22.0;
const DEVICE_SECTION_GAP: f32 = 16.0;
const BATTERY_RING_ROW_H: f32 = 88.0;
const BATTERY_RING_ROW_GAP: f32 = 6.0;
const BATTERY_RING_DIAMETER: f32 = 36.0;
const PERIPHERAL_CARD_H: f32 = 50.0;
const PERIPHERAL_CARD_GAP: f32 = 8.0;
const FOOTER_TOAST_H: f32 = 26.0;
const FOOTER_TOAST_OFFSET_Y: f32 = 30.0;

// Liquid Glass accent colors
const APPLE_BLUE_RGBA: (f32, f32, f32, f32) = (38.0 / 255.0, 132.0 / 255.0, 1.0, 0.96);
const APPLE_BLUE_RGB: (f32, f32, f32) = (0.15, 0.52, 1.0);
const LIGHT_GLASS_INK: (f32, f32, f32, f32) = (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, 0.98);
const BATTERY_EMERALD_RGB: (f32, f32, f32) = (74.0 / 255.0, 222.0 / 255.0, 128.0 / 255.0);
const BATTERY_AMBER_RGB: (f32, f32, f32) = (245.0 / 255.0, 185.0 / 255.0, 89.0 / 255.0);
const BATTERY_ROSE_RGB: (f32, f32, f32) = (251.0 / 255.0, 113.0 / 255.0, 133.0 / 255.0);
const BATTERY_PLATINUM_RGB: (f32, f32, f32) = (228.0 / 255.0, 228.0 / 255.0, 231.0 / 255.0);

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioAction {
    SetBrightness(u8),
    SetMonitorBrightness {
        monitor_id: String,
        is_internal: bool,
        pct: u8,
    },
    SetMonitorContrast {
        monitor_id: String,
        pct: u8,
    },
    SetMonitorSpeakerVolume {
        monitor_id: String,
        pct: u8,
    },
    ToggleSyncDisplayBrightness,
    SetDisplayTopology(DisplayTopology),
    RefreshDisplays,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioTab {
    Controls,
    Displays,
    Devices,
}

impl AudioTab {
    fn index(self) -> f32 {
        match self {
            Self::Controls => 0.0,
            Self::Displays => 1.0,
            Self::Devices => 2.0,
        }
    }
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
    TriggerLiveCaptions,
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
    ToggleSyncDisplayBrightness,
    SetDisplayTopology(DisplayTopology),
    RefreshDisplays,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DragTarget {
    Brightness,
    Output,
    Mic,
    App(usize),
    MonitorBrightness(usize),
    MonitorContrast(usize),
    MonitorSpeaker(usize),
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
    monitor_id: Option<String>,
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
    let tab_w = inner_w / 3.0;
    let tab_h = (seg_bg.bottom - seg_bg.top) - pad * 2.0;
    let t = tab_lens_x.value.clamp(-0.08, 2.08);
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
    battery: BatteryHealth,
    connected_batteries: Vec<ConnectedBatteryDevice>,
    connected_peripherals: Vec<ConnectedPeripheral>,
    monitors_cache: MonitorsState,
    pending_actions: Vec<AudioAction>,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
    hits: Vec<(D2D_RECT_F, HitAction)>,
    sliders: Vec<SliderTrack>,
    dragging: Option<DragTarget>,
    dragging_monitor_id: Option<String>,
    drag_start_pos: Option<(f32, f32)>,
    drag_moved: bool,
    live_captions_pulse_until: Option<Instant>,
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
    monitor_slider_anims: HashMap<(String, u8), SliderAnimState>,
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
    fmt_ring_label: IDWriteTextFormat,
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
            battery: BatteryHealth::default(),
            connected_batteries: Vec::new(),
            connected_peripherals: Vec::new(),
            monitors_cache: MonitorsState::default(),
            pending_actions: Vec::new(),
            gpu_icons: HashMap::new(),
            hits: Vec::new(),
            sliders: Vec::new(),
            dragging: None,
            dragging_monitor_id: None,
            drag_start_pos: None,
            drag_moved: false,
            live_captions_pulse_until: None,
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
            monitor_slider_anims: HashMap::new(),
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
            fmt_ring_label: gfx.create_text_format(
                10.0,
                FontWeight::Normal,
                TextAlign::Center,
                false,
            )?,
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
        self.tab_lens_x.snap(self.tab.index());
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

    pub fn set_battery_devices(
        &mut self,
        health: BatteryHealth,
        connected: Vec<ConnectedBatteryDevice>,
    ) {
        self.battery = health;
        self.connected_batteries = connected;
    }

    pub fn set_connected_peripherals(&mut self, peripherals: Vec<ConnectedPeripheral>) {
        self.connected_peripherals = peripherals;
    }

    pub fn is_devices_tab(&self) -> bool {
        self.tab == AudioTab::Devices
    }

    pub fn reset_page(&mut self) {
        self.page = ControlPage::Main;
        self.pressed_action = None;
        self.list_scroll_y = 0.0;
        self.max_list_scroll_y = 0.0;
        self.live_captions_pulse_until = None;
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
            (AudioTab::Displays, _) => 44.0,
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

    fn live_captions_pulse_active(&self) -> bool {
        is_momentary_pulse_active(self.live_captions_pulse_until, Instant::now())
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
        if let Some(until) = self.live_captions_pulse_until {
            if Instant::now() >= until {
                self.live_captions_pulse_until = None;
                self.tile_active[4].target = 0.0;
                animating = true;
            } else {
                self.tile_active[4].target = 1.0;
                animating = true;
            }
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

        for anim in self.monitor_slider_anims.values_mut() {
            anim.lens_open.target = 0.0;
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
            || self.live_captions_pulse_until.is_some()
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
            || self.monitor_slider_anims.values().any(|a| !a.is_settled())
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
        self.dragging_monitor_id = None;
        self.drag_start_pos = None;
        self.drag_moved = false;
        for anim in self.slider_anims.values_mut() {
            anim.lens_open.target = 0.0;
        }
        for anim in self.monitor_slider_anims.values_mut() {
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
            if let Some(ref mon_id) = self.dragging_monitor_id {
                if !self
                    .monitors_cache
                    .monitors
                    .iter()
                    .any(|m| m.id == *mon_id)
                {
                    self.cancel_drag();
                    return false;
                }
            }
            let target_kind = monitor_drag_kind(target);
            for sl in &self.sliders {
                let matches = if let (Some(ref drag_id), Some(kind)) =
                    (&self.dragging_monitor_id, target_kind)
                {
                    sl.monitor_id.as_deref() == Some(drag_id.as_str())
                        && monitor_drag_kind(sl.target) == Some(kind)
                } else {
                    sl.target == target
                };
                if matches {
                    let frac = slider_x_to_frac(lx, sl.rect, sl.thumb_inset);
                    let (min_x, max_x) = slider_travel_bounds(sl.rect, sl.thumb_inset);
                    let travel_w = (max_x - min_x).max(1.0);
                    if let (Some(ref drag_id), Some(kind)) =
                        (&self.dragging_monitor_id, target_kind)
                    {
                        let anim = self
                            .monitor_slider_anims
                            .entry((drag_id.clone(), kind))
                            .or_insert_with(|| SliderAnimState::new(frac, travel_w));
                        anim.last_track_w = travel_w;
                        anim.thumb_pos.target = frac;
                        anim.lens_open.target = 1.0;
                    } else {
                        let anim = self
                            .slider_anims
                            .entry(target)
                            .or_insert_with(|| SliderAnimState::new(frac, travel_w));
                        anim.last_track_w = travel_w;
                        anim.thumb_pos.target = frac;
                        anim.lens_open.target = 1.0;
                    }
                    self.apply_slider(sl.target, frac, audio, brightness);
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
        self.dragging_monitor_id = None;
        self.drag_start_pos = None;
        self.drag_moved = false;
        for anim in self.slider_anims.values_mut() {
            anim.lens_open.target = 0.0;
        }
        for anim in self.monitor_slider_anims.values_mut() {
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
        if (self.tab == AudioTab::Controls && self.page == ControlPage::Main)
            || self.tab == AudioTab::Displays
        {
            for sl in &self.sliders {
                if matches!(sl.target, DragTarget::Brightness)
                    && !brightness.supported()
                    && external_brightness_target(&self.monitors_cache.monitors).is_none()
                {
                    continue;
                }
                if point_in_rect(lx, ly, sl.hit_rect) {
                    self.dragging = Some(sl.target);
                    self.dragging_monitor_id = if matches!(sl.target, DragTarget::Brightness)
                        && !brightness.supported()
                    {
                        external_brightness_target(&self.monitors_cache.monitors)
                            .map(|m| m.id.clone())
                    } else {
                        sl.monitor_id.clone()
                    };
                    self.drag_start_pos = Some((lx, ly));
                    self.drag_moved = true;
                    let frac = slider_x_to_frac(lx, sl.rect, sl.thumb_inset);
                    let (min_x, max_x) = slider_travel_bounds(sl.rect, sl.thumb_inset);
                    let travel_w = (max_x - min_x).max(1.0);
                    if let (Some(ref drag_id), Some(kind)) =
                        (&self.dragging_monitor_id, monitor_drag_kind(sl.target))
                    {
                        let anim = self
                            .monitor_slider_anims
                            .entry((drag_id.clone(), kind))
                            .or_insert_with(|| SliderAnimState::new(frac, travel_w));
                        anim.last_track_w = travel_w;
                        anim.thumb_pos.target = frac;
                        anim.lens_open.target = 1.0;
                    } else {
                        let anim = self
                            .slider_anims
                            .entry(sl.target)
                            .or_insert_with(|| SliderAnimState::new(frac, travel_w));
                        anim.last_track_w = travel_w;
                        anim.thumb_pos.target = frac;
                        anim.lens_open.target = 1.0;
                    }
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
            self.dragging_monitor_id = None;
            let moved = self.drag_moved;
            let start_pos = self.drag_start_pos.take();
            self.drag_moved = false;
            if let Some(anim) = self.slider_anims.get_mut(&target) {
                anim.lens_open.target = 0.0;
            }
            for anim in self.monitor_slider_anims.values_mut() {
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
                self.tab_lens_x.target = t.index();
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
            HitAction::TriggerLiveCaptions => {
                self.live_captions_pulse_until = Some(
                    Instant::now() + Duration::from_secs_f32(LIVE_CAPTIONS_PULSE_SECS),
                );
                self.tile_active[4].target = 1.0;
                trigger_live_captions();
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
            HitAction::ToggleSyncDisplayBrightness => {
                self.pending_actions
                    .push(AudioAction::ToggleSyncDisplayBrightness);
            }
            HitAction::SetDisplayTopology(topo) => {
                self.pending_actions
                    .push(AudioAction::SetDisplayTopology(topo));
            }
            HitAction::RefreshDisplays => {
                self.pending_actions.push(AudioAction::RefreshDisplays);
            }
        }
        outcome
    }

    pub fn drain_actions(&mut self) -> Vec<AudioAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn apply_slider(
        &mut self,
        target: DragTarget,
        frac: f32,
        audio: &mut AudioController,
        brightness: &BrightnessController,
    ) {
        let pct = (frac * 100.0).round().clamp(0.0, 100.0) as u8;
        match target {
            DragTarget::Output => audio.set_volume(frac),
            DragTarget::Mic => audio.set_mic_volume(frac),
            DragTarget::App(idx) => {
                if let Some(s) = self.sessions.get_mut(idx) {
                    s.set_volume(frac);
                }
            }
            DragTarget::Brightness
            | DragTarget::MonitorBrightness(_)
            | DragTarget::MonitorContrast(_)
            | DragTarget::MonitorSpeaker(_) => {
                let internal_supported = brightness.supported();
                if matches!(target, DragTarget::Brightness) && internal_supported {
                    brightness.set_percent(pct);
                }
                if let Some(action) = resolve_monitor_drag_action(
                    target,
                    self.dragging_monitor_id.as_deref(),
                    &self.monitors_cache.monitors,
                    internal_supported,
                    pct,
                ) {
                    self.pending_actions.push(action);
                } else {
                    self.cancel_drag();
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
        monitors: &MonitorsState,
    ) {
        self.monitors_cache = monitors.clone();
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
            (AudioTab::Displays, _) => self.draw_displays_tab(cfg, monitors),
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
                ControlPage::WifiPicker => ("Wi-Fi", true),
                ControlPage::BluetoothPicker => ("Bluetooth", false),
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

        // Main Header: Crisp "Control Center" (15.5px SemiBold) on left + 3-slot GlassTabs on right
        self.surface.draw_text_themed(
            cfg,
            "Control Center",
            &self.fmt_hdr,
            rect_f(SHELL_PAD_X + 2.0, 14.0, 136.0, 26.0),
            tokens.text_primary,
        );

        let seg_bg = rect_f(self.w - SHELL_PAD_X - 198.0, 13.0, 198.0, 28.0);
        let seg_hov = self.is_hovered(seg_bg);
        self.tab_hover.target = if seg_hov { 1.0 } else { 0.0 };
        self.tab_lens_x.target = self.tab.index();

        // Sleek smoked glass track for GlassTabs
        self.surface
            .fill_rounded_rect(seg_bg, 14.0, (0.06, 0.07, 0.10, 0.34));
        self.surface
            .stroke_rounded_rect(seg_bg, 14.0, 0.9, (1.0, 1.0, 1.0, 0.14));

        let tab_controls = rect_f(seg_bg.left + 3.0, seg_bg.top + 3.0, 64.0, 22.0);
        let tab_displays = rect_f(seg_bg.left + 67.0, seg_bg.top + 3.0, 64.0, 22.0);
        let tab_dev = rect_f(seg_bg.left + 131.0, seg_bg.top + 3.0, 64.0, 22.0);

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
            (tab_controls, "Controls", AudioTab::Controls),
            (tab_displays, "Displays", AudioTab::Displays),
            (tab_dev, "Devices", AudioTab::Devices),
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
            if muted { "Unmute" } else { "Mute" },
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
                .unwrap_or("Not connected")
                .to_string()
        } else {
            "Wi-Fi".to_string()
        };
        let bt_cap = if qc.bt_on {
            qc.bt_connected_name
                .as_deref()
                .unwrap_or("Bluetooth")
                .to_string()
        } else {
            "Bluetooth".to_string()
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
            "Night light",
            HitAction::ToggleNightLight,
        );
        y += TILE_ROW_STRIDE;

        // Row 2: Energy saver, Live captions, Accessibility | >
        self.draw_single_tile(
            cfg,
            3,
            SHELL_PAD_X,
            y,
            tile_w,
            qc.energy_saver,
            GlassButtonStyle::LightGlass,
            3,
            "Energy saver",
            HitAction::ToggleEnergySaver,
        );
        self.draw_single_tile(
            cfg,
            4,
            SHELL_PAD_X + tile_w + TILE_GAP,
            y,
            tile_w,
            self.live_captions_pulse_active(),
            GlassButtonStyle::LightGlass,
            4,
            "Live captions",
            HitAction::TriggerLiveCaptions,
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
            "Accessibility",
            HitAction::OpenAccessibilitySettings,
            HitAction::OpenAccessibilitySettings,
        );
        y += TILE_ROW_STRIDE;

        // 1b. Focus & Tools 5-pill Liquid Glass bar (Focus | Awake | Color | Snip | OCR)
        self.draw_focus_tools_bar(cfg, y);
        y += TOOL_PILL_H + TOOL_PILL_BOTTOM_GAP;

        // 2. Sliders Plate (DISPLAY, OUTPUT, INPUT) — ONE clean translucent glass plate, NO nested boxes
        let effective_bri_pct = main_controls_brightness(brightness_pct, &self.monitors_cache);
        let bri_supported = effective_bri_pct.is_some();
        let bri_pct_txt = effective_bri_pct
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "N/A".to_string());
        let bri_level = effective_bri_pct
            .map(|p| f32::from(p) / 100.0)
            .unwrap_or(0.0);

        let def_out = self
            .outputs
            .iter()
            .find(|d| d.is_default)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "Default Output".to_string());
        let out_pct_txt = if state.muted {
            "Mute".to_string()
        } else {
            format!("{}%", (state.volume * 100.0).round() as i32)
        };

        let def_in = self
            .inputs
            .iter()
            .find(|d| d.is_default)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "No Microphone".to_string());
        let mic_level = if state.has_mic { state.mic_volume } else { 0.0 };
        let mic_muted = state.mic_muted || !state.has_mic;
        let mic_pct_txt = if mic_muted {
            "Mute".to_string()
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
            "DISPLAY",
            "Brightness",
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
            "OUTPUT",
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
            "INPUT",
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
            "APP VOLUME MIXER",
            &self.fmt_sec,
            rect_f(SHELL_PAD_X + 2.0, y, 180.0, 15.0),
            (0.76, 0.82, 0.90, 0.86),
        );
        y += 19.0;

        let max_bottom = footer_status_toast_rect(
            self.tab,
            self.page,
            self.w,
            self.h,
            qc.status_note.is_some(),
        )
        .map_or(footer_y - 8.0, |toast_r| toast_r.top - 8.0);
        if self.sessions.is_empty() {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            let empty_h = (max_bottom - y).clamp(44.0, 56.0);
            if y + empty_h <= max_bottom + 0.5 {
                let empty_plate = rect_f(SHELL_PAD_X, y, content_w, empty_h);
                self.draw_glass_plate(empty_plate, 16.0);
                self.surface.draw_text_themed(
                    cfg,
                    "No active audio apps right now",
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
                "Muted".to_string()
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
                // Live captions: subtitle rounded box + 2 caption lines
                self.surface.stroke_rounded_rect(
                    rect_f(icx - 7.5, icy - 5.5, 15.0, 11.0),
                    2.5,
                    1.35,
                    col,
                );
                self.surface
                    .draw_line(icx - 4.5, icy - 1.5, icx + 1.0, icy - 1.5, 1.35, col);
                self.surface
                    .draw_line(icx + 2.8, icy - 1.5, icx + 4.8, icy - 1.5, 1.35, col);
                self.surface
                    .draw_line(icx - 4.5, icy + 2.0, icx - 1.5, icy + 2.0, 1.35, col);
                self.surface
                    .draw_line(icx + 0.5, icy + 2.0, icx + 4.8, icy + 2.0, 1.35, col);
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
        let awake_label = self.awake_badge.as_deref().unwrap_or("Awake").to_string();
        let awake_active = self.awake_badge.is_some();
        let specs: [(usize, &str, bool, HitAction); 5] = [
            (0, "Focus", cfg.dnd_enabled, HitAction::ToggleDnd),
            (1, awake_label.as_str(), awake_active, HitAction::CycleAwake),
            (2, "Color", false, HitAction::StartColorPicker),
            (3, "Snip", false, HitAction::StartRegionSnip),
            (4, "OCR", false, HitAction::StartTextExtract),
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
        let is_display_row = matches!(target, DragTarget::Brightness);
        let header_hit = rect_f(x, y - 1.0, (w - 50.0).max(40.0), SLIDER_HEADER_H + 2.0);
        let header_hov = is_display_row && self.is_hovered(header_hit);
        self.surface.draw_text_themed(
            cfg,
            sec_label,
            &self.fmt_sec,
            rect_f(x, y, sec_w, SLIDER_HEADER_H),
            if header_hov {
                tokens.text_primary
            } else {
                (0.76, 0.82, 0.90, 0.86)
            },
        );
        self.surface.draw_text_themed(
            cfg,
            &format!("·  {sub_label}"),
            &self.fmt_sub,
            rect_f(x + sec_w, y, (w - sec_w - 64.0).max(20.0), SLIDER_HEADER_H),
            if header_hov {
                tokens.text_primary
            } else {
                (0.92, 0.95, 1.0, 0.92)
            },
        );
        if is_display_row {
            let chev_x = x + sec_w + (sub_label.len() as f32 * 5.6 + 18.0).min(w - sec_w - 62.0);
            let chev_y = y + SLIDER_HEADER_H * 0.5;
            let chev_col = if header_hov {
                tokens.text_primary
            } else {
                (0.76, 0.82, 0.90, 0.72)
            };
            self.surface
                .draw_line(chev_x, chev_y - 3.0, chev_x + 3.0, chev_y, 1.3, chev_col);
            self.surface
                .draw_line(chev_x + 3.0, chev_y, chev_x, chev_y + 3.0, 1.3, chev_col);
            self.hits
                .push((header_hit, HitAction::SwitchTab(AudioTab::Displays)));
        }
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
                monitor_id: None,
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
                &format!("Connecting to {ssid}…"),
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
                "Wi-Fi is turned off",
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
                .draw_text("Turn On Wi-Fi", &self.fmt_tab, btn, (1.0, 1.0, 1.0, 0.98));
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
                &format!("Join {ssid}"),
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
                    "Enter network password",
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
                    .draw_text("Connect", &self.fmt_tab, connect_r, LIGHT_GLASS_INK);
                self.hits.push((connect_r, HitAction::SubmitWifiPassword));
            } else {
                self.surface
                    .fill_rounded_rect(connect_r, 14.0, (1.0, 1.0, 1.0, 0.06));
                self.surface.draw_text(
                    "Connect",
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
                    "Scanning for nearby Wi-Fi networks…"
                } else {
                    "No Wi-Fi networks found"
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
                ("Connected · Click to disconnect", (0.55, 0.84, 1.0, 0.98))
            } else if net.has_profile {
                ("Saved · Click to connect", (0.76, 0.80, 0.88, 0.90))
            } else if net.security == WifiSecurity::Open {
                ("Open · Click to connect", (0.76, 0.80, 0.88, 0.90))
            } else if net.security == WifiSecurity::Enterprise {
                ("Enterprise · Click to connect", (0.68, 0.72, 0.80, 0.84))
            } else {
                ("Secured · Click to enter password", (0.68, 0.72, 0.80, 0.84))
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
    }

    fn draw_bluetooth_picker(&mut self, cfg: &AppConfig, qc: &QuickControlsSnapshot) {
        let tokens = ThemeTokens::from_config(cfg);
        let footer_y = self.h - FOOTER_H;
        let max_bottom = footer_status_toast_rect(
            self.tab,
            self.page,
            self.w,
            self.h,
            qc.status_note.is_some(),
        )
        .map_or(footer_y - 8.0, |toast_r| toast_r.top - 8.0);
        let content_w = self.w - SHELL_PAD_X * 2.0;
        let y = CONTENT_TOP_Y;

        if !qc.bt_on {
            self.max_list_scroll_y = 0.0;
            self.list_scroll_y = 0.0;
            let empty_plate = rect_f(SHELL_PAD_X, y + 16.0, content_w, 108.0);
            self.draw_glass_plate(empty_plate, 16.0);
            self.surface.draw_text_themed(
                cfg,
                "Bluetooth is turned off",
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
                "Turn On Bluetooth",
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
                "No paired Bluetooth devices",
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
                        "Disconnecting…"
                    } else {
                        "Connecting…"
                    },
                    (0.55, 0.84, 1.0, 0.98),
                )
            } else if dev.connected {
                ("Connected · Click to disconnect", (0.55, 0.84, 1.0, 0.98))
            } else {
                ("Paired · Click to connect", (0.74, 0.78, 0.86, 0.88))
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
    }

    fn draw_displays_tab(&mut self, cfg: &AppConfig, monitors: &MonitorsState) {
        let tokens = ThemeTokens::from_config(cfg);
        let content_w = self.w - SHELL_PAD_X * 2.0;

        // 1. Top row: "DISPLAYS" + optional scanning hint + icon-only Sync & Refresh buttons
        let top_y = CONTENT_TOP_Y;
        self.surface.draw_text_themed(
            cfg,
            "DISPLAYS",
            &self.fmt_sec,
            rect_f(SHELL_PAD_X + 2.0, top_y + 4.0, 74.0, 16.0),
            (0.76, 0.82, 0.90, 0.86),
        );
        if monitors.scanning && monitors.monitors.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                "Scanning...",
                &self.fmt_sub,
                rect_f(SHELL_PAD_X + 74.0, top_y + 4.0, 120.0, 16.0),
                (0.72, 0.76, 0.84, 0.68),
            );
        }

        let btn_sz = 26.0;
        let refresh_r = rect_f(self.w - SHELL_PAD_X - btn_sz, top_y, btn_sz, btn_sz);
        let sync_r = rect_f(refresh_r.left - 8.0 - btn_sz, top_y, btn_sz, btn_sz);

        // Sync All Brightness icon-only button
        let sync_on = cfg.sync_display_brightness;
        let sync_hov = self.is_hovered(sync_r);
        let sync_press = self.is_action_pressed(&HitAction::ToggleSyncDisplayBrightness);
        let sync_fill = if sync_on {
            (0.20, 0.21, 0.25, if sync_press { 0.96 } else { 0.88 })
        } else if sync_press {
            (1.0, 1.0, 1.0, 0.16)
        } else if sync_hov {
            (1.0, 1.0, 1.0, 0.12)
        } else {
            (1.0, 1.0, 1.0, 0.05)
        };
        let sync_rim = if sync_on {
            (0.89, 0.89, 0.91, 0.45)
        } else {
            (1.0, 1.0, 1.0, 0.12)
        };
        self.surface.fill_rounded_rect(sync_r, 13.0, sync_fill);
        self.surface
            .stroke_rounded_rect(sync_r, 13.0, 0.9, sync_rim);
        let sync_col = if sync_on || sync_hov {
            tokens.text_primary
        } else {
            (0.68, 0.72, 0.78, 0.88)
        };
        self.draw_link_icon(
            (sync_r.left + sync_r.right) * 0.5,
            (sync_r.top + sync_r.bottom) * 0.5,
            sync_col,
        );
        self.hits
            .push((sync_r, HitAction::ToggleSyncDisplayBrightness));

        // Refresh Displays icon-only button
        let ref_hov = self.is_hovered(refresh_r);
        let ref_press = self.is_action_pressed(&HitAction::RefreshDisplays);
        let ref_fill = if ref_press {
            (1.0, 1.0, 1.0, 0.16)
        } else if ref_hov {
            (1.0, 1.0, 1.0, 0.12)
        } else {
            (1.0, 1.0, 1.0, 0.05)
        };
        self.surface.fill_rounded_rect(refresh_r, 13.0, ref_fill);
        self.surface
            .stroke_rounded_rect(refresh_r, 13.0, 0.9, (1.0, 1.0, 1.0, 0.12));
        let ref_col = if ref_hov {
            tokens.text_primary
        } else {
            (0.68, 0.72, 0.78, 0.88)
        };
        self.draw_refresh_arrow_icon(
            (refresh_r.left + refresh_r.right) * 0.5,
            (refresh_r.top + refresh_r.bottom) * 0.5,
            ref_col,
        );
        self.hits.push((refresh_r, HitAction::RefreshDisplays));

        // 2. Display Mode 4-way segmented bar
        let mode_lbl_y = top_y + 32.0;
        let interactive = display_mode_interactive(monitors);
        let mode_alpha = if interactive { 1.0 } else { 0.38 };
        self.surface.draw_text_themed(
            cfg,
            "DISPLAY MODE",
            &self.fmt_sec,
            rect_f(SHELL_PAD_X + 2.0, mode_lbl_y, 160.0, 15.0),
            (0.76, 0.82, 0.90, 0.86 * mode_alpha),
        );

        let bar_y = mode_lbl_y + 18.0;
        let bar_r = rect_f(SHELL_PAD_X, bar_y, content_w, 46.0);
        self.draw_glass_plate(bar_r, 14.0);

        let pad = 3.0;
        let gap = 3.0;
        let seg_w = (content_w - pad * 2.0 - gap * 3.0) / 4.0;
        let seg_h = 46.0 - pad * 2.0;
        for (i, &topo) in DisplayTopology::ALL.iter().enumerate() {
            let sx = bar_r.left + pad + (i as f32) * (seg_w + gap);
            let seg_r = rect_f(sx, bar_r.top + pad, seg_w, seg_h);
            let active = monitors.topology == Some(topo);
            let hov = interactive && self.is_hovered(seg_r);
            let pressed = interactive && self.is_action_pressed(&HitAction::SetDisplayTopology(topo));

            if active {
                self.surface.fill_rounded_rect(
                    seg_r,
                    11.0,
                    (0.16, 0.17, 0.21, 0.90 * mode_alpha),
                );
                self.surface.stroke_rounded_rect(
                    seg_r,
                    11.0,
                    0.9,
                    (1.0, 1.0, 1.0, 0.24 * mode_alpha),
                );
            } else if pressed {
                self.surface
                    .fill_rounded_rect(seg_r, 11.0, (1.0, 1.0, 1.0, 0.12));
            } else if hov {
                self.surface
                    .fill_rounded_rect(seg_r, 11.0, (1.0, 1.0, 1.0, 0.08));
            }

            let fg = if active {
                (
                    tokens.text_primary.0,
                    tokens.text_primary.1,
                    tokens.text_primary.2,
                    tokens.text_primary.3 * mode_alpha,
                )
            } else if hov {
                (0.92, 0.95, 1.0, 0.92)
            } else {
                (0.74, 0.78, 0.85, 0.80 * mode_alpha)
            };

            let icx = (seg_r.left + seg_r.right) * 0.5;
            let icy = seg_r.top + 13.0;
            self.draw_topology_icon(icx, icy, topo, fg);
            self.surface.draw_text_themed(
                cfg,
                display_mode_short_label(topo),
                &self.fmt_cap,
                rect_f(seg_r.left + 2.0, seg_r.bottom - 17.0, seg_w - 4.0, 15.0),
                fg,
            );

            if interactive {
                self.hits
                    .push((seg_r, HitAction::SetDisplayTopology(topo)));
            }
        }

        // 3. Optional monochrome error strip (below Display Mode) + Scrollable Per-Monitor Cards
        if let Some(ref err_msg) = monitors.last_error {
            let err_r = rect_f(SHELL_PAD_X, bar_y + 52.0, content_w, 20.0);
            self.surface
                .fill_rounded_rect(err_r, 8.0, (1.0, 1.0, 1.0, 0.05));
            self.surface
                .stroke_rounded_rect(err_r, 8.0, 0.8, (1.0, 1.0, 1.0, 0.10));
            self.surface.draw_text_themed(
                cfg,
                err_msg,
                &self.fmt_sub,
                rect_f(err_r.left + 10.0, err_r.top + 2.0, content_w - 20.0, 16.0),
                (0.82, 0.84, 0.88, 0.84),
            );
        }

        let viewport = displays_viewport_bounds(self.w, self.h, monitors.last_error.is_some());
        let avail_h = (viewport.bottom - viewport.top).max(0.0);
        let total_h = displays_content_height(monitors);
        let max_scroll = (total_h - avail_h).max(0.0);
        self.max_list_scroll_y = max_scroll;
        self.list_scroll_y = self.list_scroll_y.clamp(0.0, max_scroll);

        let clip_r = rect_f(SHELL_PAD_X - 2.0, viewport.top, content_w + 4.0, avail_h);
        let clipped = self.surface.push_rounded_clip(clip_r, 14.0);

        if monitors.monitors.is_empty() {
            let empty_r = rect_f(SHELL_PAD_X, viewport.top, content_w, 56.0);
            if clip_rect_to_viewport(empty_r, viewport).is_some() {
                self.draw_glass_plate(empty_r, 14.0);
                let msg = if monitors.scanning {
                    "Detecting displays..."
                } else {
                    "No displays detected"
                };
                self.surface.draw_text_themed(
                    cfg,
                    msg,
                    &self.fmt_sub,
                    rect_f(empty_r.left + 14.0, empty_r.top + 18.0, content_w - 28.0, 20.0),
                    tokens.text_muted,
                );
            }
        } else {
            let mut y = viewport.top - self.list_scroll_y;
            for (idx, m) in monitors.monitors.iter().enumerate() {
                let card_h = monitor_card_height(m);
                let card_r = rect_f(SHELL_PAD_X, y, content_w, card_h);
                y += card_h + 10.0;

                if clip_rect_to_viewport(card_r, viewport).is_none() {
                    continue;
                }

                self.draw_glass_plate(card_r, 14.0);
                let inner_x = card_r.left + 14.0;
                let inner_w = content_w - 28.0;

                // Card header: monitor icon + name + status badge
                let hdr_y = card_r.top + 12.0;
                let hdr_cy = hdr_y + 11.0;
                self.draw_display_monitor_icon(
                    inner_x + 8.0,
                    hdr_cy,
                    m.is_internal,
                    (0.89, 0.89, 0.91, 0.90),
                );

                let badge = display_badge_label(m);

                let badge_w = match badge {
                    Some(lbl) => {
                        let bw = if lbl.len() > 12 {
                            126.0
                        } else if lbl.len() > 8 {
                            74.0
                        } else {
                            58.0
                        };
                        let br = rect_f(card_r.right - 14.0 - bw, hdr_y + 2.0, bw, 18.0);
                        let btext = if lbl.contains("DDC/CI Off") {
                            tokens.text_secondary
                        } else {
                            (0.86, 0.88, 0.92, 0.90)
                        };
                        self.surface
                            .fill_rounded_rect(br, 9.0, (1.0, 1.0, 1.0, 0.08));
                        self.surface.stroke_rounded_rect(
                            br,
                            9.0,
                            0.8,
                            (1.0, 1.0, 1.0, 0.12),
                        );
                        self.surface.draw_text(lbl, &self.fmt_cap, br, btext);
                        bw + 8.0
                    }
                    None => 0.0,
                };

                let name_w = (inner_w - 24.0 - badge_w).max(40.0);
                self.surface.draw_text_themed(
                    cfg,
                    &m.name,
                    &self.fmt_name,
                    rect_f(inner_x + 24.0, hdr_y + 1.0, name_w, 20.0),
                    tokens.text_primary,
                );

                let mut sy = hdr_y + 22.0 + 8.0;
                let mut drew_slider = false;
                if let Some(pct) = m.brightness {
                    self.draw_display_slider_row(
                        cfg,
                        inner_x,
                        sy,
                        inner_w,
                        0,
                        "Brightness",
                        pct,
                        &m.id,
                        DragTarget::MonitorBrightness(idx),
                        viewport,
                    );
                    sy += 40.0;
                    drew_slider = true;
                }
                if let Some(pct) = m.contrast {
                    self.draw_display_slider_row(
                        cfg,
                        inner_x,
                        sy,
                        inner_w,
                        1,
                        "Contrast",
                        pct,
                        &m.id,
                        DragTarget::MonitorContrast(idx),
                        viewport,
                    );
                    sy += 40.0;
                    drew_slider = true;
                }
                if let Some(pct) = m.speaker_volume {
                    self.draw_display_slider_row(
                        cfg,
                        inner_x,
                        sy,
                        inner_w,
                        2,
                        "Speaker",
                        pct,
                        &m.id,
                        DragTarget::MonitorSpeaker(idx),
                        viewport,
                    );
                    drew_slider = true;
                }

                if !drew_slider && !m.is_internal && !m.ddc_supported {
                    self.surface.draw_text_themed(
                        cfg,
                        "Enable DDC/CI in monitor menu",
                        &self.fmt_sub,
                        rect_f(inner_x + 2.0, sy, inner_w - 4.0, 18.0),
                        (0.68, 0.72, 0.78, 0.72),
                    );
                }
            }
        }

        if clipped {
            self.surface.pop_rounded_clip();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_display_slider_row(
        &mut self,
        cfg: &AppConfig,
        x: f32,
        y: f32,
        w: f32,
        glyph_kind: u8,
        label: &str,
        pct: u8,
        monitor_id: &str,
        target: DragTarget,
        viewport: D2D_RECT_F,
    ) {
        let tokens = ThemeTokens::from_config(cfg);
        let pct_clamped = pct.min(100);
        let val = f32::from(pct_clamped) / 100.0;

        // Row header: glyph + label on left, % readout on right
        let icx = x + 7.0;
        let icy = y + 8.0;
        let glyph_col = (0.76, 0.80, 0.86, 0.88);
        match glyph_kind {
            0 => {
                // Sun (Brightness)
                self.surface.stroke_ellipse(icx, icy, 2.8, 2.8, 1.2, glyph_col);
                for (dx, dy) in [
                    (0.0, -5.2),
                    (0.0, 5.2),
                    (-5.2, 0.0),
                    (5.2, 0.0),
                    (-3.7, -3.7),
                    (3.7, -3.7),
                    (-3.7, 3.7),
                    (3.7, 3.7),
                ] {
                    self.surface.draw_line(
                        icx + dx * 0.75,
                        icy + dy * 0.75,
                        icx + dx,
                        icy + dy,
                        1.1,
                        glyph_col,
                    );
                }
            }
            1 => {
                // Contrast half-circle
                self.surface.stroke_ellipse(icx, icy, 4.6, 4.6, 1.2, glyph_col);
                self.surface
                    .fill_rounded_rect(rect_f(icx, icy - 4.0, 4.2, 8.0), 2.0, glyph_col);
            }
            _ => {
                // Speaker
                self.surface
                    .fill_rounded_rect(rect_f(icx - 4.5, icy - 2.2, 3.2, 4.4), 1.0, glyph_col);
                self.surface
                    .draw_line(icx - 1.3, icy - 2.2, icx + 1.8, icy - 4.5, 1.2, glyph_col);
                self.surface
                    .draw_line(icx - 1.3, icy + 2.2, icx + 1.8, icy + 4.5, 1.2, glyph_col);
                self.surface
                    .draw_line(icx + 1.8, icy - 4.5, icx + 1.8, icy + 4.5, 1.2, glyph_col);
                self.surface
                    .draw_line(icx + 4.2, icy - 2.5, icx + 4.2, icy + 2.5, 1.2, glyph_col);
            }
        }

        self.surface.draw_text_themed(
            cfg,
            label,
            &self.fmt_sub,
            rect_f(x + 20.0, y, (w - 72.0).max(40.0), 16.0),
            (0.86, 0.89, 0.94, 0.90),
        );
        self.surface.draw_text_themed(
            cfg,
            &format!("{pct_clamped}%"),
            &self.fmt_pct,
            rect_f(x + w - 48.0, y, 48.0, 16.0),
            tokens.text_primary,
        );

        // Match Control Center's Liquid Glass RangeSlider (Apple blue fill + morphing white stadium pill + live HLSL lens on drag)
        let track_h = 6.0;
        let track_r = track_h * 0.5;
        let track = rect_f(x + 2.0, y + 24.0, (w - 4.0).max(20.0), track_h);
        let track_w = (track.right - track.left).max(1.0);
        let track_cy = track.top + track_h * 0.5;
        let thumb_inset = COMPACT_SLIDER_THUMB_INSET;
        let (min_x, max_x) = slider_travel_bounds(track, thumb_inset);
        let travel_w = (max_x - min_x).max(1.0);
        let is_active_drag = is_monitor_slider_actively_dragged(
            self.dragging,
            self.dragging_monitor_id.as_deref(),
            self.drag_moved,
            monitor_id,
            glyph_kind,
        );

        let anim = self
            .monitor_slider_anims
            .entry((monitor_id.to_owned(), glyph_kind))
            .or_insert_with(|| SliderAnimState::new(val, travel_w));
        anim.last_track_w = travel_w;
        anim.thumb_pos.target = val;
        anim.lens_open.target = if is_active_drag { 1.0 } else { 0.0 };
        let vis_v = anim.thumb_pos.value.clamp(0.0, 1.0);
        let lens_open = anim.lens_open.value.clamp(0.0, 1.0);
        let drag_vel = anim.drag_vel_smooth;

        // 1. Slim unfilled translucent track
        self.surface
            .fill_rounded_rect(track, track_r, (1.0, 1.0, 1.0, 0.16));

        // 2. Active fill (vibrant Apple blue in Liquid Glass; brushed platinum in Smoked Obsidian)
        let thumb_cx = slider_frac_to_x(vis_v, track, thumb_inset);
        let fill_w = if vis_v >= 0.995 {
            track_w
        } else if vis_v > 0.004 {
            (thumb_cx - track.left).clamp(track_h, track_w)
        } else {
            0.0
        };
        if fill_w > 0.0 {
            let fill_col = if tokens.is_liquid {
                APPLE_BLUE_RGBA
            } else {
                (0.89, 0.89, 0.91, 0.92)
            };
            self.surface.fill_rounded_rect(
                rect_f(track.left, track.top, fill_w, track_h),
                track_r,
                fill_col,
            );
        }

        // 3. Morphing RangeSlider Thumb (Rest White Stadium Pill <-> Live HLSL Refracting Liquid Glass Lens)
        let (thumb_w, thumb_h, white_alpha) =
            range_slider_thumb_geometry(lens_open, drag_vel, true);
        let thumb_r = thumb_h * 0.5;
        let thumb_rect = rect_f(
            thumb_cx - thumb_w * 0.5,
            track_cy - thumb_h * 0.5,
            thumb_w,
            thumb_h,
        );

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

        if white_alpha > 0.01 {
            self.surface
                .fill_rounded_rect(thumb_rect, thumb_r, (0.98, 0.99, 1.0, 0.98 * white_alpha));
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

        if lens_open > 0.05 {
            self.surface.draw_liquid_lens_over_surface(
                cfg,
                LiquidDropletParams {
                    rect: thumb_rect,
                    radius: thumb_r,
                    opacity: lens_open,
                    accent_rgb: if tokens.is_liquid {
                        APPLE_BLUE_RGB
                    } else {
                        (0.89, 0.89, 0.91)
                    },
                    accent_strength: if tokens.is_liquid { 0.42 } else { 0.24 },
                    sheer_center: 1.0,
                },
            );
        }

        let hit_r = rect_f(
            track.left - 5.0,
            track.top - 9.0,
            track_w + 10.0,
            track_h + 18.0,
        );
        if let Some(clipped_hit) = clip_rect_to_viewport(hit_r, viewport) {
            self.sliders.push(SliderTrack {
                rect: track,
                hit_rect: clipped_hit,
                target,
                thumb_inset,
                monitor_id: Some(monitor_id.to_owned()),
            });
        }
    }

    fn draw_link_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .stroke_rounded_rect(rect_f(cx - 6.5, cy - 2.6, 6.2, 5.2), 2.5, 1.3, col);
        self.surface
            .stroke_rounded_rect(rect_f(cx + 0.3, cy - 2.6, 6.2, 5.2), 2.5, 1.3, col);
        self.surface
            .draw_line(cx - 2.2, cy, cx + 2.2, cy, 1.3, col);
    }

    fn draw_refresh_arrow_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface.stroke_ellipse(cx, cy, 5.0, 5.0, 1.3, col);
        self.surface
            .draw_line(cx + 2.0, cy - 5.2, cx + 5.2, cy - 4.6, 1.3, col);
        self.surface
            .draw_line(cx + 5.2, cy - 4.6, cx + 4.4, cy - 1.5, 1.3, col);
    }

    fn draw_display_monitor_icon(
        &self,
        cx: f32,
        cy: f32,
        is_internal: bool,
        col: (f32, f32, f32, f32),
    ) {
        self.surface
            .stroke_rounded_rect(rect_f(cx - 6.5, cy - 5.0, 13.0, 8.5), 1.8, 1.3, col);
        if is_internal {
            self.surface
                .draw_line(cx - 8.0, cy + 5.0, cx + 8.0, cy + 5.0, 1.4, col);
        } else {
            self.surface
                .draw_line(cx, cy + 3.5, cx, cy + 5.6, 1.3, col);
            self.surface
                .draw_line(cx - 3.5, cy + 5.8, cx + 3.5, cy + 5.8, 1.3, col);
        }
    }

    fn draw_topology_icon(
        &self,
        cx: f32,
        cy: f32,
        topo: DisplayTopology,
        col: (f32, f32, f32, f32),
    ) {
        match topo {
            DisplayTopology::Extend => {
                self.surface
                    .stroke_rounded_rect(rect_f(cx - 8.0, cy - 4.5, 7.0, 8.0), 1.4, 1.2, col);
                self.surface
                    .stroke_rounded_rect(rect_f(cx + 1.0, cy - 4.5, 7.0, 8.0), 1.4, 1.2, col);
            }
            DisplayTopology::Clone => {
                self.surface
                    .stroke_rounded_rect(rect_f(cx - 6.8, cy - 5.0, 8.5, 7.2), 1.4, 1.2, col);
                self.surface
                    .stroke_rounded_rect(rect_f(cx - 1.7, cy - 2.2, 8.5, 7.2), 1.4, 1.2, col);
            }
            DisplayTopology::InternalOnly => {
                self.surface
                    .stroke_rounded_rect(rect_f(cx - 5.5, cy - 4.5, 11.0, 7.5), 1.5, 1.2, col);
                self.surface
                    .draw_line(cx - 7.0, cy + 4.5, cx + 7.0, cy + 4.5, 1.3, col);
            }
            DisplayTopology::ExternalOnly => {
                self.surface
                    .stroke_rounded_rect(rect_f(cx - 6.0, cy - 5.0, 12.0, 8.0), 1.5, 1.2, col);
                self.surface
                    .draw_line(cx, cy + 3.0, cx, cy + 5.0, 1.2, col);
                self.surface
                    .draw_line(cx - 3.0, cy + 5.2, cx + 3.0, cy + 5.2, 1.2, col);
            }
        }
    }

    fn draw_devices_section_header(
        &self,
        cfg: &AppConfig,
        title: &str,
        count: usize,
        y: f32,
        viewport: D2D_RECT_F,
        content_w: f32,
    ) {
        let hdr_r = rect_f(SHELL_PAD_X, y, content_w, DEVICE_SECTION_HEADER_H);
        if clip_rect_to_viewport(hdr_r, viewport).is_none() {
            return;
        }
        self.surface.draw_text_themed(
            cfg,
            title,
            &self.fmt_sec,
            rect_f(SHELL_PAD_X + 2.0, y + 3.0, content_w - 34.0, 15.0),
            (0.76, 0.80, 0.88, 0.86),
        );
        if count > 0 {
            let pill_w = if count >= 10 { 26.0 } else { 22.0 };
            let pill_h = 16.0;
            let pill_r = rect_f(SHELL_PAD_X + content_w - pill_w, y + 2.0, pill_w, pill_h);
            self.surface
                .fill_rounded_rect(pill_r, pill_h * 0.5, (1.0, 1.0, 1.0, 0.075));
            self.surface
                .stroke_rounded_rect(pill_r, pill_h * 0.5, 0.75, (1.0, 1.0, 1.0, 0.13));
            self.surface.draw_text_themed(
                cfg,
                &count.to_string(),
                &self.fmt_ring_label,
                rect_f(pill_r.left, pill_r.top + 1.0, pill_w, pill_h - 1.0),
                (0.84, 0.88, 0.94, 0.90),
            );
        }
    }

    fn draw_devices_tab(&mut self, cfg: &AppConfig) {
        let footer_y = self.h - FOOTER_H;
        let max_bottom = footer_y - 8.0;
        let content_w = self.w - SHELL_PAD_X * 2.0;
        let avail_h = (max_bottom - CONTENT_TOP_Y).max(0.0);
        let viewport = rect_f(SHELL_PAD_X, CONTENT_TOP_Y, content_w, avail_h);

        let outs = self.outputs.clone();
        let ins = self.inputs.clone();
        let peripherals = self.connected_peripherals.clone();
        let ring_count = usize::from(self.battery.has_battery)
            + self.connected_batteries.len().min(4);
        let show_battery = ring_count > 0;
        let show_peripherals = !peripherals.is_empty();
        let total_h = devices_tab_content_height(
            self.battery.has_battery,
            self.connected_batteries.len(),
            peripherals.len(),
            outs.len(),
            ins.len(),
        );
        let max_scroll = (total_h - avail_h).max(0.0);
        self.max_list_scroll_y = max_scroll;
        self.list_scroll_y = self.list_scroll_y.clamp(0.0, max_scroll);

        let clip_r = rect_f(SHELL_PAD_X - 2.0, CONTENT_TOP_Y, content_w + 4.0, avail_h);
        let clipped = self.surface.push_rounded_clip(clip_r, 14.0);
        let mut y = CONTENT_TOP_Y + 2.0 - self.list_scroll_y;

        if show_battery {
            self.draw_devices_section_header(cfg, "BATTERY", ring_count, y, viewport, content_w);
            y += DEVICE_SECTION_HEADER_H;
            y = self.draw_battery_rings_plate(cfg, y, viewport, content_w);
            y += DEVICE_SECTION_GAP;
        }

        if show_peripherals {
            self.draw_devices_section_header(
                cfg,
                "PERIPHERALS",
                peripherals.len(),
                y,
                viewport,
                content_w,
            );
            y += DEVICE_SECTION_HEADER_H;
            y = self.draw_peripherals_grid(cfg, y, viewport, content_w, &peripherals);
            y += DEVICE_SECTION_GAP;
        }

        self.draw_devices_section_header(cfg, "AUDIO OUTPUT", outs.len(), y, viewport, content_w);
        y += DEVICE_SECTION_HEADER_H;
        y = self.draw_device_group_plate(cfg, y, viewport, content_w, &outs, false);
        y += DEVICE_SECTION_GAP;

        self.draw_devices_section_header(cfg, "AUDIO INPUT", ins.len(), y, viewport, content_w);
        y += DEVICE_SECTION_HEADER_H;
        let _ = self.draw_device_group_plate(cfg, y, viewport, content_w, &ins, true);

        if clipped {
            self.surface.pop_rounded_clip();
        }
    }

    fn draw_peripherals_grid(
        &self,
        cfg: &AppConfig,
        y: f32,
        viewport: D2D_RECT_F,
        content_w: f32,
        peripherals: &[ConnectedPeripheral],
    ) -> f32 {
        if peripherals.is_empty() {
            return y;
        }
        let grid_h = peripheral_grid_height(peripherals.len());
        let grid_r = rect_f(SHELL_PAD_X, y, content_w, grid_h);
        if clip_rect_to_viewport(grid_r, viewport).is_none() {
            return grid_r.bottom;
        }
        let cards = peripheral_card_rects(SHELL_PAD_X, y, content_w, peripherals.len());
        for (card_r, dev) in cards.iter().zip(peripherals.iter()) {
            if clip_rect_to_viewport(*card_r, viewport).is_none() {
                continue;
            }
            self.draw_glass_plate(*card_r, 14.0);

            // Frosted 26x26 circular vector icon badge
            let bcx = card_r.left + 22.0;
            let bcy = card_r.top + PERIPHERAL_CARD_H * 0.5;
            self.surface
                .fill_ellipse(bcx, bcy, 13.0, 13.0, (1.0, 1.0, 1.0, 0.08));
            self.surface
                .stroke_ellipse(bcx, bcy, 13.0, 13.0, 0.85, (1.0, 1.0, 1.0, 0.14));
            self.draw_peripheral_icon(dev.kind, dev.transport, bcx, bcy, (0.93, 0.95, 0.99, 0.95));

            let text_x = card_r.left + 42.0;
            let text_w = (card_r.right - 10.0 - text_x).max(20.0);
            let trimmed_name =
                truncate_text_to_width(&self.dwrite, &self.fmt_name, &dev.name, text_w);
            self.surface.draw_text_themed(
                cfg,
                &trimmed_name,
                &self.fmt_name,
                rect_f(text_x, card_r.top + 9.0, text_w, 16.0),
                (0.96, 0.97, 0.99, 0.98),
            );

            // Subtle emerald live indicator dot + compact USB / 2.4G sub-label
            let dot_cx = text_x + 3.0;
            let dot_cy = card_r.top + 34.0;
            self.surface.fill_ellipse(
                dot_cx,
                dot_cy,
                4.0,
                4.0,
                (
                    BATTERY_EMERALD_RGB.0,
                    BATTERY_EMERALD_RGB.1,
                    BATTERY_EMERALD_RGB.2,
                    0.22,
                ),
            );
            self.surface.fill_ellipse(
                dot_cx,
                dot_cy,
                2.2,
                2.2,
                (
                    BATTERY_EMERALD_RGB.0,
                    BATTERY_EMERALD_RGB.1,
                    BATTERY_EMERALD_RGB.2,
                    0.94,
                ),
            );
            let transport_label = peripheral_transport_label(dev.transport);
            self.surface.draw_text_themed(
                cfg,
                transport_label,
                &self.fmt_sub,
                rect_f(text_x + 10.0, card_r.top + 26.5, (text_w - 10.0).max(16.0), 15.0),
                (0.68, 0.72, 0.80, 0.88),
            );
        }

        grid_r.bottom
    }

    fn draw_peripheral_icon(
        &self,
        kind: BatteryDeviceKind,
        transport: PeripheralTransport,
        cx: f32,
        cy: f32,
        col: (f32, f32, f32, f32),
    ) {
        match kind {
            BatteryDeviceKind::Keyboard => {
                self.draw_battery_ring_device_icon(BatteryRingIcon::Keyboard, cx, cy, col);
            }
            BatteryDeviceKind::Mouse => {
                self.draw_battery_ring_device_icon(BatteryRingIcon::Mouse, cx, cy, col);
            }
            BatteryDeviceKind::Gamepad => {
                self.draw_battery_ring_device_icon(BatteryRingIcon::Gamepad, cx, cy, col);
            }
            BatteryDeviceKind::Headphones => {
                self.draw_battery_ring_device_icon(BatteryRingIcon::Headphones, cx, cy, col);
            }
            BatteryDeviceKind::Other => match transport {
                PeripheralTransport::Wireless => {
                    // Crisp Wireless Dongle + twin radiating signal arcs
                    self.surface.stroke_rounded_rect(
                        rect_f(cx - 3.0, cy - 0.4, 6.0, 5.2),
                        1.3,
                        1.25,
                        col,
                    );
                    self.surface
                        .fill_rounded_rect(rect_f(cx - 1.7, cy + 4.8, 3.4, 1.6), 0.5, col);
                    self.surface
                        .draw_arc(cx, cy - 1.0, 3.1, -135.0, 90.0, 1.2, col);
                    self.surface
                        .draw_arc(cx, cy - 1.0, 5.4, -135.0, 90.0, 1.15, col);
                }
                PeripheralTransport::Usb => {
                    // Crisp geometric USB plug connector
                    self.surface.stroke_rounded_rect(
                        rect_f(cx - 2.5, cy - 5.6, 5.0, 3.8),
                        0.8,
                        1.15,
                        col,
                    );
                    self.surface
                        .fill_ellipse(cx - 1.0, cy - 3.7, 0.55, 0.55, col);
                    self.surface
                        .fill_ellipse(cx + 1.0, cy - 3.7, 0.55, 0.55, col);
                    self.surface.stroke_rounded_rect(
                        rect_f(cx - 3.5, cy - 1.8, 7.0, 4.6),
                        1.3,
                        1.25,
                        col,
                    );
                    self.surface
                        .draw_line(cx, cy + 2.8, cx, cy + 5.7, 1.35, col);
                }
            },
        }
    }

    fn draw_battery_rings_plate(
        &self,
        cfg: &AppConfig,
        y: f32,
        viewport: D2D_RECT_F,
        content_w: f32,
    ) -> f32 {
        let entries = build_battery_ring_entries(self.battery, &self.connected_batteries);
        if entries.is_empty() {
            return y;
        }
        let plate_h = battery_rings_plate_height(entries.len());
        let plate_r = rect_f(SHELL_PAD_X, y, content_w, plate_h);
        if clip_rect_to_viewport(plate_r, viewport).is_none() {
            return plate_r.bottom;
        }
        self.draw_glass_plate(plate_r, 16.0);

        let slots = battery_rings_slot_rects(plate_r, entries.len());
        if entries.len() > 4 {
            let split_y = plate_r.top + BATTERY_RING_ROW_H + BATTERY_RING_ROW_GAP * 0.5;
            self.surface.draw_line(
                plate_r.left + 14.0,
                split_y,
                plate_r.right - 14.0,
                split_y,
                0.75,
                (1.0, 1.0, 1.0, 0.07),
            );
        }

        let radius = BATTERY_RING_DIAMETER * 0.5;
        for (idx, (slot, entry)) in slots.iter().zip(entries.iter()).enumerate() {
            let col_in_row = idx % 4;
            if col_in_row > 0 {
                self.surface.draw_line(
                    slot.left,
                    slot.top + 14.0,
                    slot.left,
                    slot.bottom - 12.0,
                    0.75,
                    (1.0, 1.0, 1.0, 0.06),
                );
            }
            let sw = (slot.right - slot.left).max(0.0);
            if sw < 38.0 {
                continue;
            }
            let rcx = (slot.left + slot.right) * 0.5;
            let rcy = slot.top + 10.0 + radius;
            self.draw_battery_ring_glyph(
                rcx,
                rcy,
                radius,
                2.9,
                entry.percent,
                entry.charging,
                entry.ac_online,
                entry.is_laptop,
                entry.icon,
            );

            let tw = (sw - 8.0).max(16.0);
            let tx = slot.left + 4.0;
            self.surface.draw_text_themed(
                cfg,
                &format!("{}%", entry.percent),
                &self.fmt_tab,
                rect_f(tx, slot.top + 50.0, tw, 15.0),
                (0.97, 0.98, 1.0, 0.98),
            );
            let row_slots = if idx < 4 {
                entries.len().min(4)
            } else {
                entries.len() - 4
            };
            let max_chars = match row_slots {
                1..=2 => 18,
                3 => 14,
                _ => 11,
            };
            let short_label = truncate_ring_device_name(&entry.label, max_chars);
            self.surface.draw_text_themed(
                cfg,
                &short_label,
                &self.fmt_ring_label,
                rect_f(tx, slot.top + 66.0, tw, 15.0),
                (0.68, 0.72, 0.80, 0.90),
            );
        }

        plate_r.bottom
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_battery_ring_glyph(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        stroke: f32,
        percent: u8,
        charging: bool,
        ac_online: bool,
        is_laptop: bool,
        icon: BatteryRingIcon,
    ) {
        let pct = percent.min(100);
        let inner_r = (radius - stroke * 0.45).max(1.0);
        // Recessed smoked dark-glass inner well + 360deg track
        self.surface
            .fill_ellipse(cx, cy, inner_r, inner_r, (0.04, 0.05, 0.08, 0.48));
        self.surface
            .stroke_ellipse(cx, cy, radius, radius, stroke, (1.0, 1.0, 1.0, 0.11));

        let rgb = battery_ring_accent_rgb(pct, charging);
        let sweep = battery_ring_sweep_deg(pct);
        if sweep > 0.01 {
            // Subtle luminous halo arc + crisp primary arc
            self.surface.draw_arc(
                cx,
                cy,
                radius,
                -90.0,
                sweep,
                stroke * 1.6,
                (rgb.0, rgb.1, rgb.2, 0.18),
            );
            self.surface.draw_arc(
                cx,
                cy,
                radius,
                -90.0,
                sweep,
                stroke,
                (rgb.0, rgb.1, rgb.2, 0.96),
            );
        }

        self.draw_battery_ring_device_icon(icon, cx, cy, (0.94, 0.96, 0.99, 0.95));

        // Bottom-right charging bolt badge (or subtle AC plug dot when ac_online && !charging)
        if is_laptop && (charging || ac_online) {
            let bx = cx + radius * 0.72;
            let by = cy + radius * 0.72;
            if charging {
                let br = 5.4;
                self.surface
                    .fill_ellipse(bx, by, br + 1.1, br + 1.1, (0.06, 0.07, 0.09, 0.96));
                self.surface.fill_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    (
                        BATTERY_EMERALD_RGB.0,
                        BATTERY_EMERALD_RGB.1,
                        BATTERY_EMERALD_RGB.2,
                        0.26,
                    ),
                );
                self.surface.stroke_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    0.85,
                    (
                        BATTERY_EMERALD_RGB.0,
                        BATTERY_EMERALD_RGB.1,
                        BATTERY_EMERALD_RGB.2,
                        0.90,
                    ),
                );
                let bolt = (0.94, 1.0, 0.96, 0.98);
                self.surface
                    .draw_line(bx + 0.5, by - 2.6, bx - 1.2, by + 0.2, 1.15, bolt);
                self.surface
                    .draw_line(bx - 1.2, by + 0.2, bx + 0.9, by + 0.2, 1.15, bolt);
                self.surface
                    .draw_line(bx + 0.9, by + 0.2, bx - 0.6, by + 2.7, 1.15, bolt);
            } else {
                // Subtle AC plug indicator badge
                let br = 4.6;
                self.surface
                    .fill_ellipse(bx, by, br + 1.0, br + 1.0, (0.06, 0.07, 0.09, 0.94));
                self.surface.fill_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    (
                        BATTERY_PLATINUM_RGB.0,
                        BATTERY_PLATINUM_RGB.1,
                        BATTERY_PLATINUM_RGB.2,
                        0.18,
                    ),
                );
                self.surface.stroke_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    0.85,
                    (
                        BATTERY_PLATINUM_RGB.0,
                        BATTERY_PLATINUM_RGB.1,
                        BATTERY_PLATINUM_RGB.2,
                        0.72,
                    ),
                );
                self.surface.fill_ellipse(
                    bx,
                    by,
                    1.6,
                    1.6,
                    (
                        BATTERY_PLATINUM_RGB.0,
                        BATTERY_PLATINUM_RGB.1,
                        BATTERY_PLATINUM_RGB.2,
                        0.96,
                    ),
                );
            }
        }
    }

    fn draw_battery_ring_device_icon(
        &self,
        icon: BatteryRingIcon,
        cx: f32,
        cy: f32,
        col: (f32, f32, f32, f32),
    ) {
        let sw = 1.3;
        match icon {
            BatteryRingIcon::Laptop => {
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 4.8, cy - 3.8, 9.6, 6.2),
                    1.1,
                    sw,
                    col,
                );
                self.surface
                    .draw_line(cx - 6.4, cy + 3.8, cx + 6.4, cy + 3.8, 1.5, col);
            }
            BatteryRingIcon::Headphones => {
                self.surface
                    .draw_arc(cx, cy + 0.6, 5.0, 180.0, 180.0, sw, col);
                self.surface
                    .fill_rounded_rect(rect_f(cx - 6.1, cy + 0.2, 2.3, 4.5), 1.0, col);
                self.surface
                    .fill_rounded_rect(rect_f(cx + 3.8, cy + 0.2, 2.3, 4.5), 1.0, col);
            }
            BatteryRingIcon::Mouse => {
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 3.7, cy - 5.2, 7.4, 10.4),
                    3.5,
                    sw,
                    col,
                );
                self.surface
                    .draw_line(cx, cy - 3.1, cx, cy - 0.8, 1.35, col);
            }
            BatteryRingIcon::Keyboard => {
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 6.0, cy - 3.4, 12.0, 6.8),
                    1.2,
                    sw,
                    col,
                );
                for i in 0..4 {
                    let kx = cx - 4.0 + i as f32 * 2.65;
                    self.surface
                        .fill_rounded_rect(rect_f(kx - 0.7, cy - 1.9, 1.4, 1.2), 0.3, col);
                }
                self.surface
                    .draw_line(cx - 2.9, cy + 1.5, cx + 2.9, cy + 1.5, 1.25, col);
            }
            BatteryRingIcon::Gamepad => {
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 5.9, cy - 3.2, 11.8, 6.4),
                    2.8,
                    sw,
                    col,
                );
                self.surface
                    .draw_line(cx - 3.7, cy, cx - 1.5, cy, 1.15, col);
                self.surface
                    .draw_line(cx - 2.6, cy - 1.1, cx - 2.6, cy + 1.1, 1.15, col);
                self.surface
                    .fill_ellipse(cx + 2.1, cy - 0.9, 0.9, 0.9, col);
                self.surface
                    .fill_ellipse(cx + 3.6, cy + 0.8, 0.9, 0.9, col);
            }
            BatteryRingIcon::Other => {
                self.surface
                    .draw_line(cx, cy - 5.2, cx, cy + 5.2, sw, col);
                self.surface
                    .draw_line(cx, cy - 5.2, cx + 3.2, cy - 2.2, sw, col);
                self.surface
                    .draw_line(cx + 3.2, cy - 2.2, cx - 2.6, cy + 2.3, sw, col);
                self.surface
                    .draw_line(cx, cy + 5.2, cx + 3.2, cy + 2.2, sw, col);
                self.surface
                    .draw_line(cx + 3.2, cy + 2.2, cx - 2.6, cy - 2.3, sw, col);
            }
        }
    }

    fn draw_audio_device_icon(
        &self,
        kind: AudioDeviceIconKind,
        cx: f32,
        cy: f32,
        col: (f32, f32, f32, f32),
    ) {
        let sw = 1.3;
        match kind {
            AudioDeviceIconKind::Headphones => {
                self.surface
                    .draw_arc(cx, cy + 0.7, 4.9, 180.0, 180.0, sw, col);
                self.surface
                    .fill_rounded_rect(rect_f(cx - 6.0, cy + 0.2, 2.3, 4.5), 1.0, col);
                self.surface
                    .fill_rounded_rect(rect_f(cx + 3.7, cy + 0.2, 2.3, 4.5), 1.0, col);
            }
            AudioDeviceIconKind::Display => {
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 5.6, cy - 4.3, 11.2, 7.2),
                    1.4,
                    sw,
                    col,
                );
                self.surface
                    .draw_line(cx, cy + 2.9, cx, cy + 4.9, sw, col);
                self.surface
                    .draw_line(cx - 3.0, cy + 5.0, cx + 3.0, cy + 5.0, sw, col);
            }
            AudioDeviceIconKind::Speaker => {
                // Crisp geometric speaker body + cone + twin acoustic waves
                self.surface
                    .fill_rounded_rect(rect_f(cx - 5.4, cy - 2.2, 2.6, 4.4), 0.7, col);
                self.surface
                    .draw_line(cx - 2.8, cy - 2.0, cx + 0.4, cy - 4.6, sw, col);
                self.surface
                    .draw_line(cx - 2.8, cy + 2.0, cx + 0.4, cy + 4.6, sw, col);
                self.surface
                    .draw_line(cx + 0.4, cy - 4.6, cx + 0.4, cy + 4.6, sw, col);
                self.surface
                    .draw_arc(cx + 0.4, cy, 3.0, -48.0, 96.0, 1.2, col);
                self.surface
                    .draw_arc(cx + 0.4, cy, 5.2, -48.0, 96.0, 1.2, col);
            }
            AudioDeviceIconKind::Headset => {
                // Headphones arch + earcups + boom microphone
                self.surface
                    .draw_arc(cx, cy - 0.1, 4.7, 180.0, 180.0, sw, col);
                self.surface
                    .fill_rounded_rect(rect_f(cx - 5.8, cy - 0.4, 2.2, 4.0), 0.9, col);
                self.surface
                    .fill_rounded_rect(rect_f(cx + 3.6, cy - 0.4, 2.2, 4.0), 0.9, col);
                self.surface
                    .draw_line(cx - 4.6, cy + 3.4, cx - 1.2, cy + 5.4, 1.2, col);
                self.surface
                    .fill_ellipse(cx + 0.2, cy + 5.4, 1.3, 1.0, col);
            }
            AudioDeviceIconKind::Webcam => {
                // Circular lens housing + aperture ring + monitor clip foot
                self.surface.stroke_ellipse(cx, cy - 1.0, 4.5, 4.5, sw, col);
                self.surface
                    .stroke_ellipse(cx, cy - 1.0, 1.8, 1.8, 1.15, col);
                self.surface
                    .draw_line(cx - 2.4, cy + 3.3, cx - 3.8, cy + 5.1, 1.2, col);
                self.surface
                    .draw_line(cx + 2.4, cy + 3.3, cx + 3.8, cy + 5.1, 1.2, col);
                self.surface
                    .draw_line(cx - 4.2, cy + 5.2, cx + 4.2, cy + 5.2, 1.3, col);
            }
            AudioDeviceIconKind::Microphone => {
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 2.1, cy - 5.2, 4.2, 6.2),
                    2.1,
                    sw,
                    col,
                );
                self.surface
                    .draw_arc(cx, cy - 0.7, 4.0, 12.0, 156.0, 1.25, col);
                self.surface
                    .draw_line(cx, cy + 3.3, cx, cy + 5.4, 1.25, col);
                self.surface
                    .draw_line(cx - 2.4, cy + 5.4, cx + 2.4, cy + 5.4, 1.25, col);
            }
        }
    }

    fn draw_device_group_plate(
        &mut self,
        cfg: &AppConfig,
        y: f32,
        viewport: D2D_RECT_F,
        content_w: f32,
        devices: &[AudioDeviceInfo],
        is_input: bool,
    ) -> f32 {
        let tokens = ThemeTokens::from_config(cfg);
        if devices.is_empty() {
            let empty_plate = rect_f(SHELL_PAD_X, y, content_w, 42.0);
            if clip_rect_to_viewport(empty_plate, viewport).is_some() {
                self.draw_glass_plate(empty_plate, 16.0);
                self.surface.draw_text_themed(
                    cfg,
                    "No devices available",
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
                    plate_r.left + 50.0,
                    ry - 1.0,
                    plate_r.right - 12.0,
                    ry - 1.0,
                    0.75,
                    (1.0, 1.0, 1.0, 0.065),
                );
            }
            let hov = self.is_hovered(hit_r);
            if dev.is_default {
                self.surface.fill_rounded_rect(
                    r,
                    11.0,
                    if hov {
                        (0.86, 0.92, 1.0, 0.16)
                    } else {
                        (0.86, 0.92, 1.0, 0.12)
                    },
                );
                self.surface
                    .stroke_rounded_rect(r, 11.0, 0.85, (0.86, 0.93, 1.0, 0.34));
                self.surface.draw_line(
                    r.left + 12.0,
                    r.top + 0.9,
                    r.right - 12.0,
                    r.top + 0.9,
                    0.75,
                    (1.0, 1.0, 1.0, 0.18),
                );
            } else if hov {
                self.surface
                    .fill_rounded_rect(r, 11.0, (1.0, 1.0, 1.0, 0.08));
            }

            // Frosted 26x26 circular icon badge with classified Direct2D geometric icon
            let bcx = r.left + 21.0;
            let bcy = r.top + DEVICE_ROW_H * 0.5;
            let (badge_fill, badge_rim, icon_col) = if dev.is_default {
                (
                    (0.86, 0.92, 1.0, 0.22),
                    (0.92, 0.96, 1.0, 0.52),
                    (0.99, 0.99, 1.0, 0.98),
                )
            } else {
                (
                    (1.0, 1.0, 1.0, if hov { 0.12 } else { 0.07 }),
                    (1.0, 1.0, 1.0, if hov { 0.20 } else { 0.12 }),
                    (0.86, 0.89, 0.94, if hov { 0.96 } else { 0.82 }),
                )
            };
            self.surface.fill_ellipse(bcx, bcy, 13.0, 13.0, badge_fill);
            self.surface
                .stroke_ellipse(bcx, bcy, 13.0, 13.0, 0.85, badge_rim);
            let icon_kind = classify_audio_device_icon(&dev.name, is_input);
            self.draw_audio_device_icon(icon_kind, bcx, bcy, icon_col);

            // Right-side crisp vector checkmark on active default device
            if dev.is_default {
                let chk_cx = r.right - 16.0;
                let chk_cy = bcy;
                let chk_col = (0.92, 0.96, 1.0, 0.98);
                self.surface.draw_line(
                    chk_cx - 4.2,
                    chk_cy + 0.2,
                    chk_cx - 1.1,
                    chk_cy + 3.4,
                    1.65,
                    chk_col,
                );
                self.surface.draw_line(
                    chk_cx - 1.1,
                    chk_cy + 3.4,
                    chk_cx + 4.4,
                    chk_cy - 3.3,
                    1.65,
                    chk_col,
                );
            }

            let text_x = r.left + 42.0;
            let right_reserve = if dev.is_default { 34.0 } else { 12.0 };
            let text_w = (r.right - right_reserve - text_x).max(20.0);
            let display_name = format_audio_device_display_name(&dev.name);
            let trimmed_name =
                truncate_text_to_width(&self.dwrite, &self.fmt_name, &display_name, text_w);
            self.surface.draw_text_themed(
                cfg,
                &trimmed_name,
                &self.fmt_name,
                rect_f(text_x, r.top + 10.0, text_w, 18.0),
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

        // Optional full-width floating toast pill right ABOVE the footer line (Controls only; never on Devices)
        if let (Some(toast_r), Some(note)) = (
            footer_status_toast_rect(self.tab, self.page, self.w, self.h, qc.status_note.is_some()),
            qc.status_note.as_deref(),
        ) {
            let toast_rad = FOOTER_TOAST_H * 0.5;
            self.surface
                .fill_rounded_rect(toast_r, toast_rad, (0.08, 0.09, 0.12, 0.92));
            self.surface
                .stroke_rounded_rect(toast_r, toast_rad, 0.9, (1.0, 1.0, 1.0, 0.18));
            self.surface.draw_line(
                toast_r.left + toast_rad,
                toast_r.top + 0.9,
                toast_r.right - toast_rad,
                toast_r.top + 0.9,
                0.75,
                (1.0, 1.0, 1.0, 0.16),
            );
            let dot_cy = (toast_r.top + toast_r.bottom) * 0.5;
            self.surface
                .fill_ellipse(toast_r.left + 12.0, dot_cy, 2.5, 2.5, (0.86, 0.90, 0.98, 0.86));
            let text_w = (toast_r.right - toast_r.left - 34.0).max(24.0);
            let trimmed = truncate_text_to_width(&self.dwrite, &self.fmt_sub, note, text_w);
            self.surface.draw_text_themed(
                cfg,
                &trimmed,
                &self.fmt_sub,
                rect_f(toast_r.left + 22.0, toast_r.top + 4.5, text_w, 17.0),
                (0.92, 0.94, 0.98, 0.95),
            );
        }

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
                "More Wi-Fi Settings  ↗",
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
                "Manage Bluetooth Devices  ↗",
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

        let footer_battery = if self.battery.has_battery {
            Some((self.battery.percent.min(100), self.battery.charging))
        } else {
            qc.battery_pct.map(|p| (p.min(100), qc.battery_charging))
        };

        if let Some((pct, charging)) = footer_battery {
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
            let fill_col = if charging {
                (0.40, 0.88, 0.62, 0.96)
            } else if pct <= 20 {
                (0.95, 0.40, 0.40, 0.96)
            } else {
                (0.96, 0.98, 1.0, 0.95)
            };
            self.surface
                .fill_rounded_rect(rect_f(bx + 2.0, by + 2.0, fill_w, 7.0), 1.2, fill_col);

            if charging {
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
                "Sound Settings  ↗",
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
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatteryRingIcon {
    Laptop,
    Headphones,
    Mouse,
    Keyboard,
    Gamepad,
    Other,
}

impl From<BatteryDeviceKind> for BatteryRingIcon {
    fn from(kind: BatteryDeviceKind) -> Self {
        match kind {
            BatteryDeviceKind::Headphones => Self::Headphones,
            BatteryDeviceKind::Mouse => Self::Mouse,
            BatteryDeviceKind::Keyboard => Self::Keyboard,
            BatteryDeviceKind::Gamepad => Self::Gamepad,
            BatteryDeviceKind::Other => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BatteryRingEntry {
    icon: BatteryRingIcon,
    percent: u8,
    charging: bool,
    ac_online: bool,
    is_laptop: bool,
    label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioDeviceIconKind {
    Headphones,
    Display,
    Speaker,
    Headset,
    Webcam,
    Microphone,
}

fn classify_audio_device_icon(name: &str, is_input: bool) -> AudioDeviceIconKind {
    let lower = name.to_lowercase();
    let contains = |terms: &[&str]| terms.iter().any(|term| lower.contains(term));
    if is_input {
        if contains(&["headset", "hands-free", "hitune", "airpod", "buds"]) {
            AudioDeviceIconKind::Headset
        } else if contains(&["cam", "webcam", "emeet", "brio", "c920", "virtual audio"]) {
            AudioDeviceIconKind::Webcam
        } else {
            AudioDeviceIconKind::Microphone
        }
    } else if contains(&[
        "headphone",
        "headset",
        "hitune",
        "airpod",
        "buds",
        "earbud",
        "wh-",
        "wf-",
    ]) {
        AudioDeviceIconKind::Headphones
    } else if contains(&[
        "hdmi",
        "displayport",
        "monitor",
        "nvidia",
        "amd high def",
        "intel display",
    ]) {
        AudioDeviceIconKind::Display
    } else {
        AudioDeviceIconKind::Speaker
    }
}

fn battery_ring_accent_rgb(percent: u8, charging: bool) -> (f32, f32, f32) {
    if charging || percent >= 50 {
        BATTERY_EMERALD_RGB
    } else if percent >= 21 {
        BATTERY_AMBER_RGB
    } else {
        BATTERY_ROSE_RGB
    }
}

fn battery_ring_sweep_deg(percent: u8) -> f32 {
    if percent == 0 {
        0.0
    } else if percent >= 100 {
        359.9
    } else {
        (f32::from(percent) / 100.0) * 360.0
    }
}

fn truncate_ring_device_name(name: &str, max_chars: usize) -> String {
    let trimmed = name.trim();
    if max_chars == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars - 1).collect();
    let trimmed_end = out.trim_end();
    if !trimmed_end.is_empty() {
        out.truncate(trimmed_end.len());
    }
    out.push('…');
    out
}

fn build_battery_ring_entries(
    health: BatteryHealth,
    connected: &[ConnectedBatteryDevice],
) -> Vec<BatteryRingEntry> {
    let mut entries = Vec::with_capacity(5);
    if health.has_battery {
        entries.push(BatteryRingEntry {
            icon: BatteryRingIcon::Laptop,
            percent: health.percent.min(100),
            charging: health.charging,
            ac_online: health.ac_online,
            is_laptop: true,
            label: "Laptop".to_owned(),
        });
    }
    for dev in connected.iter().take(4) {
        entries.push(BatteryRingEntry {
            icon: BatteryRingIcon::from(dev.kind),
            percent: dev.percent.min(100),
            charging: false,
            ac_online: false,
            is_laptop: false,
            label: dev.name.clone(),
        });
    }
    entries
}

fn battery_rings_plate_height(item_count: usize) -> f32 {
    match item_count {
        0 => 0.0,
        1..=4 => BATTERY_RING_ROW_H,
        _ => BATTERY_RING_ROW_H * 2.0 + BATTERY_RING_ROW_GAP,
    }
}

fn battery_rings_slot_rects(plate_r: D2D_RECT_F, item_count: usize) -> Vec<D2D_RECT_F> {
    let count = item_count.min(5);
    if count == 0 {
        return Vec::new();
    }
    let pad_x = 8.0;
    let inner_left = (plate_r.left + pad_x).min(plate_r.right);
    let inner_right = (plate_r.right - pad_x).max(inner_left);
    let inner_w = (inner_right - inner_left).max(0.0);

    let mut slots = Vec::with_capacity(count);
    let first_row_count = count.min(4);
    let first_slot_w = inner_w / first_row_count as f32;
    for col in 0..first_row_count {
        let left = (inner_left + col as f32 * first_slot_w).clamp(plate_r.left, plate_r.right);
        let right = (left + first_slot_w).clamp(left, plate_r.right);
        slots.push(rect_f(left, plate_r.top, right - left, BATTERY_RING_ROW_H));
    }

    if count > 4 {
        let second_row_count = count - 4;
        let second_slot_w = inner_w / second_row_count as f32;
        let row2_top = plate_r.top + BATTERY_RING_ROW_H + BATTERY_RING_ROW_GAP;
        for col in 0..second_row_count {
            let left = (inner_left + col as f32 * second_slot_w).clamp(plate_r.left, plate_r.right);
            let right = (left + second_slot_w).clamp(left, plate_r.right);
            slots.push(rect_f(left, row2_top, right - left, BATTERY_RING_ROW_H));
        }
    }
    slots
}

fn peripheral_transport_label(transport: PeripheralTransport) -> &'static str {
    match transport {
        PeripheralTransport::Usb => "USB",
        PeripheralTransport::Wireless => "2.4G",
    }
}

fn peripheral_grid_height(count: usize) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let rows = count.div_ceil(2);
    rows as f32 * PERIPHERAL_CARD_H + rows.saturating_sub(1) as f32 * PERIPHERAL_CARD_GAP
}

fn peripheral_card_rects(
    left: f32,
    top: f32,
    content_w: f32,
    count: usize,
) -> Vec<D2D_RECT_F> {
    if count == 0 {
        return Vec::new();
    }
    let col_w = ((content_w - PERIPHERAL_CARD_GAP) * 0.5).max(0.0);
    let mut rects = Vec::with_capacity(count);
    for idx in 0..count {
        let row = idx / 2;
        let col = idx % 2;
        let y = top + row as f32 * (PERIPHERAL_CARD_H + PERIPHERAL_CARD_GAP);
        let is_odd_last = idx + 1 == count && count % 2 == 1;
        let (x, w) = if is_odd_last {
            (left, content_w)
        } else if col == 0 {
            (left, col_w)
        } else {
            let right_x = left + col_w + PERIPHERAL_CARD_GAP;
            (right_x, (left + content_w - right_x).max(0.0))
        };
        rects.push(rect_f(x, y, w, PERIPHERAL_CARD_H));
    }
    rects
}

fn format_audio_device_display_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.ends_with(')') {
        let mut depth = 0usize;
        let mut open_idx = None;
        for (idx, ch) in trimmed.char_indices().rev() {
            match ch {
                ')' => depth += 1,
                '(' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        open_idx = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(open) = open_idx {
            let prefix = trimmed[..open].trim();
            let inner = trimmed[open + 1..trimmed.len() - 1].trim();
            const GENERIC_PREFIXES: &[&str] = &[
                "headphones",
                "speakers",
                "headset",
                "headset earphone",
                "headset microphone",
                "microphone",
                "microphone array",
                "line in",
                "digital audio (s/pdif)",
            ];
            if !inner.is_empty()
                && GENERIC_PREFIXES
                    .iter()
                    .any(|g| prefix.eq_ignore_ascii_case(g))
            {
                if inner.to_lowercase().contains(&prefix.to_lowercase()) {
                    return inner.to_owned();
                }
                return format!("{inner} · {prefix}");
            }
        }
    }
    trimmed.to_owned()
}

fn footer_status_toast_rect(
    tab: AudioTab,
    page: ControlPage,
    w: f32,
    h: f32,
    has_note: bool,
) -> Option<D2D_RECT_F> {
    if !has_note || tab != AudioTab::Controls || page == ControlPage::WifiPicker {
        return None;
    }
    let footer_y = h - FOOTER_H;
    let content_w = (w - SHELL_PAD_X * 2.0).max(0.0);
    Some(rect_f(
        SHELL_PAD_X,
        footer_y - FOOTER_TOAST_OFFSET_Y,
        content_w,
        FOOTER_TOAST_H,
    ))
}

fn devices_group_plate_height(count: usize) -> f32 {
    if count == 0 {
        42.0
    } else {
        12.0 + (count as f32) * DEVICE_ROW_STRIDE - (DEVICE_ROW_STRIDE - DEVICE_ROW_H)
    }
}

fn devices_tab_content_height(
    has_battery: bool,
    connected_batteries_count: usize,
    peripherals_count: usize,
    outputs_count: usize,
    inputs_count: usize,
) -> f32 {
    let ring_count = usize::from(has_battery) + connected_batteries_count.min(4);
    let battery_section_h = if ring_count > 0 {
        DEVICE_SECTION_HEADER_H + battery_rings_plate_height(ring_count) + DEVICE_SECTION_GAP
    } else {
        0.0
    };
    let peripherals_section_h = if peripherals_count > 0 {
        DEVICE_SECTION_HEADER_H + peripheral_grid_height(peripherals_count) + DEVICE_SECTION_GAP
    } else {
        0.0
    };
    2.0 + battery_section_h
        + peripherals_section_h
        + DEVICE_SECTION_HEADER_H
        + devices_group_plate_height(outputs_count)
        + DEVICE_SECTION_GAP
        + DEVICE_SECTION_HEADER_H
        + devices_group_plate_height(inputs_count)
        + 6.0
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
        (false, false) => format!("{app} · Using Mic"),
        (false, true) => "Microphone Active".to_string(),
        (true, false) => format!("{app} · Mic Muted"),
        (true, true) => "Microphone Muted".to_string(),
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

fn monitor_drag_kind(target: DragTarget) -> Option<u8> {
    match target {
        DragTarget::MonitorBrightness(_) => Some(0),
        DragTarget::MonitorContrast(_) => Some(1),
        DragTarget::MonitorSpeaker(_) => Some(2),
        _ => None,
    }
}

fn is_monitor_slider_actively_dragged(
    dragging: Option<DragTarget>,
    dragging_monitor_id: Option<&str>,
    drag_moved: bool,
    monitor_id: &str,
    glyph_kind: u8,
) -> bool {
    drag_moved
        && dragging.and_then(monitor_drag_kind) == Some(glyph_kind)
        && dragging_monitor_id == Some(monitor_id)
}

fn resolve_monitor_drag_action(
    target: DragTarget,
    dragging_monitor_id: Option<&str>,
    monitors: &[MonitorSnapshot],
    internal_supported: bool,
    pct: u8,
) -> Option<AudioAction> {
    match target {
        DragTarget::Brightness => {
            if internal_supported {
                Some(AudioAction::SetBrightness(pct))
            } else {
                let mon = if let Some(id) = dragging_monitor_id {
                    monitors
                        .iter()
                        .find(|m| m.id == id && !m.is_internal && m.ddc_supported && m.brightness.is_some())
                } else {
                    external_brightness_target(monitors)
                }?;
                Some(AudioAction::SetMonitorBrightness {
                    monitor_id: mon.id.clone(),
                    is_internal: false,
                    pct,
                })
            }
        }
        DragTarget::MonitorBrightness(idx) => {
            let mon = match dragging_monitor_id {
                Some(id) => monitors.iter().find(|m| m.id == id),
                None => monitors.get(idx),
            }?;
            Some(AudioAction::SetMonitorBrightness {
                monitor_id: mon.id.clone(),
                is_internal: mon.is_internal,
                pct,
            })
        }
        DragTarget::MonitorContrast(idx) => {
            let mon = match dragging_monitor_id {
                Some(id) => monitors.iter().find(|m| m.id == id),
                None => monitors.get(idx),
            }?;
            Some(AudioAction::SetMonitorContrast {
                monitor_id: mon.id.clone(),
                pct,
            })
        }
        DragTarget::MonitorSpeaker(idx) => {
            let mon = match dragging_monitor_id {
                Some(id) => monitors.iter().find(|m| m.id == id),
                None => monitors.get(idx),
            }?;
            Some(AudioAction::SetMonitorSpeakerVolume {
                monitor_id: mon.id.clone(),
                pct,
            })
        }
        _ => None,
    }
}

fn external_brightness_target(monitors: &[MonitorSnapshot]) -> Option<&MonitorSnapshot> {
    monitors
        .iter()
        .find(|m| !m.is_internal && m.ddc_supported && m.brightness.is_some() && m.is_primary)
        .or_else(|| {
            monitors
                .iter()
                .find(|m| !m.is_internal && m.ddc_supported && m.brightness.is_some())
        })
}

fn main_controls_brightness(internal_pct: Option<u8>, monitors: &MonitorsState) -> Option<u8> {
    if internal_pct.is_some() {
        return internal_pct;
    }
    external_brightness_target(&monitors.monitors).and_then(|m| m.brightness)
}

fn display_badge_label(m: &MonitorSnapshot) -> Option<&'static str> {
    if m.is_internal && m.is_primary {
        Some("Built-in")
    } else if !m.is_internal && !m.ddc_supported {
        if m.is_primary {
            Some("Primary · DDC/CI Off")
        } else {
            Some("DDC/CI Off")
        }
    } else if m.is_primary {
        Some("Primary")
    } else {
        None
    }
}

fn display_mode_interactive(monitors: &MonitorsState) -> bool {
    monitors.monitors.len() >= 2
}

fn display_mode_short_label(topo: DisplayTopology) -> &'static str {
    match topo {
        DisplayTopology::Extend => "Extend",
        DisplayTopology::Clone => "Copy",
        DisplayTopology::InternalOnly => "PC",
        DisplayTopology::ExternalOnly => "2nd",
    }
}

fn monitor_card_height(m: &MonitorSnapshot) -> f32 {
    let slider_count = [
        m.brightness.is_some(),
        m.contrast.is_some(),
        m.speaker_volume.is_some(),
    ]
    .into_iter()
    .filter(|&b| b)
    .count();
    let body_h = if slider_count > 0 {
        8.0 + (slider_count as f32) * 40.0
    } else if !m.is_internal && !m.ddc_supported && m.brightness.is_none() {
        8.0 + 22.0
    } else {
        4.0
    };
    12.0 + 22.0 + body_h + 10.0
}

fn displays_viewport_bounds(popup_w: f32, popup_h: f32, has_error: bool) -> D2D_RECT_F {
    let content_w = popup_w - SHELL_PAD_X * 2.0;
    let footer_y = popup_h - FOOTER_H;
    let max_bottom = footer_y - 8.0;
    let top_y = CONTENT_TOP_Y + 32.0 + 18.0 + 46.0 + 12.0 + if has_error { 26.0 } else { 0.0 };
    rect_f(SHELL_PAD_X, top_y, content_w, (max_bottom - top_y).max(0.0))
}

fn displays_content_height(monitors: &MonitorsState) -> f32 {
    if monitors.monitors.is_empty() {
        return 56.0;
    }
    let cards_h: f32 = monitors.monitors.iter().map(monitor_card_height).sum();
    let gaps_h = (monitors.monitors.len().saturating_sub(1) as f32) * 10.0;
    cards_h + gaps_h + 4.0
}

/// Applies a mouse-wheel `delta` (Win32 `WHEEL_DELTA = 120` units) to `scroll_y` clamped
/// within `0.0..=max_scroll`.
fn apply_scroll_delta(scroll_y: f32, max_scroll: f32, delta: f32, step_px: f32) -> f32 {
    if !delta.is_finite() || max_scroll <= 0.0 {
        return 0.0;
    }
    (scroll_y - (delta / 120.0) * step_px).clamp(0.0, max_scroll)
}

fn is_momentary_pulse_active(pulse_until: Option<Instant>, now: Instant) -> bool {
    pulse_until.is_some_and(|until| now < until)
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

fn truncate_text_to_width(
    dwrite: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    text: &str,
    max_width: f32,
) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() || max_width <= 0.0 {
        return String::new();
    }
    if measure_text_width(dwrite, fmt, trimmed).is_none_or(|w| w <= max_width) {
        return trimmed.to_owned();
    }
    let char_ends: Vec<usize> = trimmed
        .char_indices()
        .map(|(i, c)| i + c.len_utf8())
        .collect();
    let mut lo = 0usize;
    let mut hi = char_ends.len();
    let mut best = String::from("…");
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let prefix = trimmed[..char_ends[mid - 1]].trim_end();
        let candidate = if prefix.is_empty() {
            String::from("…")
        } else {
            format!("{prefix}…")
        };
        if measure_text_width(dwrite, fmt, &candidate).is_some_and(|w| w <= max_width) {
            best = candidate;
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    best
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
    fn live_captions_pulse_is_momentary_and_expires() {
        let t0 = Instant::now();
        let until = Some(t0 + Duration::from_secs_f32(LIVE_CAPTIONS_PULSE_SECS));
        assert!(is_momentary_pulse_active(until, t0));
        assert!(is_momentary_pulse_active(
            until,
            t0 + Duration::from_millis(300)
        ));
        assert!(!is_momentary_pulse_active(
            until,
            t0 + Duration::from_millis(650)
        ));
        assert!(!is_momentary_pulse_active(None, t0));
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
        let seg_bg = rect_f(AUDIO_W as f32 - SHELL_PAD_X - 198.0, 13.0, 198.0, 28.0);
        let mut tab_x = Spring::new(0.0, 360.0, 29.0);

        let (rest_rect, rest_flight) = glass_tabs_lens_geometry(seg_bg, &tab_x);
        let rest_w = rest_rect.right - rest_rect.left;
        assert_eq!(rest_flight, 0.0);
        assert!((rest_w - 64.0).abs() < 1e-3);

        // Trigger switch to Displays (target = 1.0)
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
        let (mid_rect, mid_flight) = glass_tabs_lens_geometry(seg_bg, &tab_x);
        assert_eq!(mid_flight, 0.0);
        assert!((mid_rect.left - (rest_rect.left + 64.0)).abs() < 0.5);

        // Trigger switch to Devices (target = 2.0)
        tab_x.target = 2.0;
        for _ in 0..120 {
            tab_x.step(1.0 / 60.0);
        }
        assert!(tab_x.is_settled());
        let (end_rect, end_flight) = glass_tabs_lens_geometry(seg_bg, &tab_x);
        assert_eq!(end_flight, 0.0);
        assert!((end_rect.left - (rest_rect.left + 128.0)).abs() < 0.5);
    }

    #[test]
    fn displays_tab_layout_bounds_and_scroll_clamp_cleanly() {
        let mk_mon = |id: &str, bri: Option<u8>, con: Option<u8>, spk: Option<u8>| MonitorSnapshot {
            id: id.into(),
            name: format!("Display {id}"),
            is_primary: id == "0",
            is_internal: id == "0",
            ddc_supported: id != "0",
            brightness: bri,
            contrast: con,
            speaker_volume: spk,
        };

        let vp = displays_viewport_bounds(AUDIO_W as f32, AUDIO_H as f32, false);
        assert!(vp.top > HEADER_BOTTOM_Y);
        assert!(vp.bottom <= AUDIO_H as f32 - FOOTER_H - 8.0 + 0.01);

        let vp_err = displays_viewport_bounds(AUDIO_W as f32, AUDIO_H as f32, true);
        assert!(vp_err.top > vp.top + 20.0);

        let one = MonitorsState {
            monitors: vec![mk_mon("0", Some(75), None, None)],
            topology: Some(DisplayTopology::InternalOnly),
            scanning: false,
            last_error: None,
        };
        let one_h = displays_content_height(&one);
        assert!(one_h < (vp.bottom - vp.top), "1 monitor should fit without scrolling");

        let three = MonitorsState {
            monitors: vec![
                mk_mon("0", Some(75), Some(50), Some(40)),
                mk_mon("1", Some(80), Some(60), Some(50)),
                mk_mon("2", Some(90), Some(70), Some(60)),
            ],
            topology: Some(DisplayTopology::Extend),
            scanning: false,
            last_error: Some("Display mode failed".into()),
        };
        let three_h = displays_content_height(&three);
        let max_scroll = (three_h - (vp.bottom - vp.top)).max(0.0);
        assert!(max_scroll > 0.0, "3 full monitors should require scrolling");
        assert_eq!(apply_scroll_delta(0.0, max_scroll, -2000.0, 44.0), max_scroll);
        assert_eq!(apply_scroll_delta(max_scroll, max_scroll, 2000.0, 44.0), 0.0);
    }

    #[test]
    fn display_mode_requires_two_or_more_monitors() {
        let mk_mon = |id: &str| MonitorSnapshot {
            id: id.into(),
            name: format!("Monitor {id}"),
            is_primary: id == "0",
            is_internal: id == "0",
            ddc_supported: false,
            brightness: Some(50),
            contrast: None,
            speaker_volume: None,
        };
        let empty = MonitorsState::default();
        assert!(!display_mode_interactive(&empty));

        let single = MonitorsState {
            monitors: vec![mk_mon("0")],
            topology: None,
            scanning: false,
            last_error: None,
        };
        assert!(!display_mode_interactive(&single));

        let dual = MonitorsState {
            monitors: vec![mk_mon("0"), mk_mon("1")],
            topology: Some(DisplayTopology::Extend),
            scanning: false,
            last_error: None,
        };
        assert!(display_mode_interactive(&dual));
    }

    #[test]
    fn primary_external_without_ddc_still_shows_ddc_off_badge_and_external_brightness_fallback() {
        let primary_no_ddc = MonitorSnapshot {
            id: "ext-0".into(),
            name: "Primary HDMI".into(),
            is_primary: true,
            is_internal: false,
            ddc_supported: false,
            brightness: None,
            contrast: None,
            speaker_volume: None,
        };
        assert_eq!(
            display_badge_label(&primary_no_ddc),
            Some("Primary · DDC/CI Off")
        );

        let secondary_ddc = MonitorSnapshot {
            id: "ext-1".into(),
            name: "Secondary DDC".into(),
            is_primary: false,
            is_internal: false,
            ddc_supported: true,
            brightness: Some(64),
            contrast: None,
            speaker_volume: None,
        };
        let state = MonitorsState {
            monitors: vec![primary_no_ddc, secondary_ddc],
            topology: Some(DisplayTopology::Extend),
            scanning: false,
            last_error: None,
        };
        assert_eq!(main_controls_brightness(None, &state), Some(64));
        assert_eq!(main_controls_brightness(Some(42), &state), Some(42));
    }

    #[test]
    fn monitor_drag_resolves_by_stable_id_on_reorder_and_cancels_when_removed() {
        let mk_mon = |id: &str, primary: bool| MonitorSnapshot {
            id: id.into(),
            name: format!("Monitor {id}"),
            is_primary: primary,
            is_internal: false,
            ddc_supported: true,
            brightness: Some(50),
            contrast: Some(50),
            speaker_volume: Some(50),
        };
        let reordered = vec![mk_mon("ext-b", true), mk_mon("ext-a", false)];
        let removed = vec![mk_mon("ext-b", true)];

        // 1. Displays tab brightness drag started at index 0 ("ext-a") still targets "ext-a" after reorder to index 1
        assert_eq!(
            resolve_monitor_drag_action(
                DragTarget::MonitorBrightness(0),
                Some("ext-a"),
                &reordered,
                false,
                72,
            ),
            Some(AudioAction::SetMonitorBrightness {
                monitor_id: "ext-a".into(),
                is_internal: false,
                pct: 72,
            })
        );
        // Active thumb styling tracks "ext-a" + brightness kind (0) even though DragTarget holds stale index 0
        assert!(is_monitor_slider_actively_dragged(
            Some(DragTarget::MonitorBrightness(0)),
            Some("ext-a"),
            true,
            "ext-a",
            0,
        ));
        assert!(!is_monitor_slider_actively_dragged(
            Some(DragTarget::MonitorBrightness(0)),
            Some("ext-a"),
            true,
            "ext-b",
            0,
        ));
        // Removal cancels cleanly (returns None -> apply_slider calls cancel_drag)
        assert_eq!(
            resolve_monitor_drag_action(
                DragTarget::MonitorBrightness(0),
                Some("ext-a"),
                &removed,
                false,
                72,
            ),
            None
        );

        // 2. External-only Controls Brightness drag locked to captured "ext-a" does NOT redirect to new primary "ext-b"
        assert_eq!(
            resolve_monitor_drag_action(
                DragTarget::Brightness,
                Some("ext-a"),
                &reordered,
                false,
                64,
            ),
            Some(AudioAction::SetMonitorBrightness {
                monitor_id: "ext-a".into(),
                is_internal: false,
                pct: 64,
            })
        );
        // If captured external monitor disappears mid-drag, external-only Controls drag cancels instead of jumping
        assert_eq!(
            resolve_monitor_drag_action(
                DragTarget::Brightness,
                Some("ext-a"),
                &removed,
                false,
                64,
            ),
            None
        );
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
            monitor_id: None,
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
        // with clean airy open space in the middle (zero squeezed middle status note)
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
        assert!(
            group_r.left - battery_pill.right >= 160.0,
            "battery pill and right capsule must have clean open center gap"
        );
        assert!(
            group_r.left - sound_pill.right >= 120.0,
            "sound pill and right capsule must have clean open center gap"
        );

        // Status note renders as a full-width floating toast strictly above footer_y on Controls,
        // never squeezed into the footer row and never shown on Devices or Displays.
        let footer_y = AUDIO_H as f32 - FOOTER_H;
        let expected_w = AUDIO_W as f32 - SHELL_PAD_X * 2.0;
        for page in [ControlPage::Main, ControlPage::BluetoothPicker] {
            let toast = footer_status_toast_rect(
                AudioTab::Controls,
                page,
                AUDIO_W as f32,
                AUDIO_H as f32,
                true,
            )
            .expect("Controls status toast should show above footer");
            assert!((toast.left - SHELL_PAD_X).abs() < 1e-4);
            assert!((toast.right - toast.left - expected_w).abs() < 1e-4);
            assert!((toast.top - (footer_y - FOOTER_TOAST_OFFSET_Y)).abs() < 1e-4);
            assert!(
                toast.bottom < footer_y,
                "floating toast must stay strictly above footer line"
            );
            assert!(
                footer_status_toast_rect(
                    AudioTab::Controls,
                    page,
                    AUDIO_W as f32,
                    AUDIO_H as f32,
                    false,
                )
                .is_none()
            );
        }
        assert!(
            footer_status_toast_rect(
                AudioTab::Controls,
                ControlPage::WifiPicker,
                AUDIO_W as f32,
                AUDIO_H as f32,
                true,
            )
            .is_none(),
            "WifiPicker already renders status note in its own top banner"
        );
        assert!(
            footer_status_toast_rect(
                AudioTab::Devices,
                ControlPage::Main,
                AUDIO_W as f32,
                AUDIO_H as f32,
                true,
            )
            .is_none(),
            "Devices tab must never render unrelated Controls status notes"
        );
        assert!(
            footer_status_toast_rect(
                AudioTab::Displays,
                ControlPage::Main,
                AUDIO_W as f32,
                AUDIO_H as f32,
                true,
            )
            .is_none(),
            "Displays tab must never render Controls status notes"
        );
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

    #[test]
    fn classifies_output_and_input_audio_device_icons() {
        use AudioDeviceIconKind::*;
        // Output devices
        for name in [
            "UGREEN HiTune Max5c Stereo",
            "Sony WH-1000XM5 Headphones",
            "Sony WF-1000XM4 Earbuds",
            "AirPods Pro",
            "Galaxy Buds2",
            "HyperX Cloud Headset",
        ] {
            assert_eq!(classify_audio_device_icon(name, false), Headphones, "{name}");
        }
        for name in [
            "NVIDIA High Definition Audio",
            "LG HDR 4K (HDMI)",
            "DELL U2723QE DisplayPort",
            "Studio Monitor Audio",
            "AMD High Definition Audio Device",
            "Intel Display Audio",
        ] {
            assert_eq!(classify_audio_device_icon(name, false), Display, "{name}");
        }
        for name in ["Speakers (Realtek(R) Audio)", "Default Output"] {
            assert_eq!(classify_audio_device_icon(name, false), Speaker, "{name}");
        }

        // Input devices
        for name in [
            "UGREEN HiTune Max5c Hands-Free AG",
            "AirPods Pro Hands-Free",
            "Galaxy Buds Mic",
            "Logitech G Pro Headset",
        ] {
            assert_eq!(classify_audio_device_icon(name, true), Headset, "{name}");
        }
        for name in [
            "eMeet Nova Webcam Mic",
            "Logitech Brio 4K",
            "HD Pro Webcam C920",
            "OBS Virtual Audio Mic",
            "USB Cam Audio",
        ] {
            assert_eq!(classify_audio_device_icon(name, true), Webcam, "{name}");
        }
        for name in ["Microphone Array (Intel Smart Sound)", "Blue Yeti"] {
            assert_eq!(classify_audio_device_icon(name, true), Microphone, "{name}");
        }
    }

    #[test]
    fn devices_tab_battery_ring_layout_scroll_bounds_and_zero_emojis() {
        let content_w = AUDIO_W as f32 - SHELL_PAD_X * 2.0;
        let avail_h = (AUDIO_H as f32 - FOOTER_H - 8.0) - CONTENT_TOP_Y;

        let mk_dev = |name: &str, pct: u8, kind: BatteryDeviceKind| ConnectedBatteryDevice {
            name: name.to_owned(),
            percent: pct,
            kind,
        };
        let laptop = BatteryHealth {
            has_battery: true,
            percent: 78,
            ac_online: true,
            charging: true,
            ..Default::default()
        };

        // 0 BT devices (desktop without battery) -> no battery section
        assert_eq!(battery_rings_plate_height(0), 0.0);
        let desktop_no_bt_h = devices_tab_content_height(false, 0, 0, 2, 2);
        let laptop_0_bt_h = devices_tab_content_height(true, 0, 0, 2, 2);
        assert!(
            (laptop_0_bt_h
                - desktop_no_bt_h
                - (DEVICE_SECTION_HEADER_H + BATTERY_RING_ROW_H + DEVICE_SECTION_GAP))
                .abs()
                < 1e-4
        );

        // 1 BT device + Laptop = 2 slots cleanly clamped in single 88 DIP row
        let one_bt = vec![mk_dev("UGREEN HiTune Max5c", 30, BatteryDeviceKind::Headphones)];
        let entries_2 = build_battery_ring_entries(laptop, &one_bt);
        assert_eq!(entries_2.len(), 2);
        assert_eq!(entries_2[0].icon, BatteryRingIcon::Laptop);
        assert_eq!(entries_2[1].icon, BatteryRingIcon::Headphones);
        assert_eq!(
            truncate_ring_device_name(&entries_2[1].label, 11),
            "UGREEN HiT…"
        );
        let plate_2 = rect_f(SHELL_PAD_X, CONTENT_TOP_Y + 22.0, content_w, battery_rings_plate_height(2));
        let slots_2 = battery_rings_slot_rects(plate_2, 2);
        assert_eq!(slots_2.len(), 2);
        for slot in &slots_2 {
            assert!(slot.left >= plate_2.left && slot.right <= plate_2.right);
            assert!((slot.right - slot.left) >= BATTERY_RING_DIAMETER);
        }

        // 4 BT devices + Laptop = 5 slots (4 on row 1 + 1 on row 2) and scrolls cleanly when lists grow
        let four_bt = vec![
            mk_dev("UGREEN HiTune Max5c", 30, BatteryDeviceKind::Headphones),
            mk_dev("MX Master 3S", 85, BatteryDeviceKind::Mouse),
            mk_dev("Keychron K2", 18, BatteryDeviceKind::Keyboard),
            mk_dev("Xbox Wireless Controller", 60, BatteryDeviceKind::Gamepad),
        ];
        let entries_5 = build_battery_ring_entries(laptop, &four_bt);
        assert_eq!(entries_5.len(), 5);
        let plate_5_h = battery_rings_plate_height(entries_5.len());
        assert!((plate_5_h - (BATTERY_RING_ROW_H * 2.0 + BATTERY_RING_ROW_GAP)).abs() < 1e-4);
        let plate_5 = rect_f(SHELL_PAD_X, CONTENT_TOP_Y + 22.0, content_w, plate_5_h);
        let slots_5 = battery_rings_slot_rects(plate_5, entries_5.len());
        assert_eq!(slots_5.len(), 5);
        for (idx, slot) in slots_5.iter().enumerate() {
            assert!(slot.left >= plate_5.left - 1e-4 && slot.right <= plate_5.right + 1e-4);
            assert!(slot.top >= plate_5.top - 1e-4 && slot.bottom <= plate_5.bottom + 1e-4);
            assert!((slot.right - slot.left) >= BATTERY_RING_DIAMETER);
            if idx < 4 {
                assert!((slot.top - plate_5.top).abs() < 1e-4);
            } else {
                assert!(slot.top > slots_5[0].bottom);
            }
        }

        // Scroll math across 0 / 1 / 3 / 6 peripherals x 0 / 1 / 4 battery devices
        for bat_count in [0usize, 1, 4] {
            let mut prev_h = 0.0f32;
            for periph_count in [0usize, 1, 3, 6] {
                let h = devices_tab_content_height(true, bat_count, periph_count, 3, 2);
                assert!(h > prev_h, "height should grow monotonically with peripherals");
                prev_h = h;
                let expected_periph_h = if periph_count == 0 {
                    0.0
                } else {
                    DEVICE_SECTION_HEADER_H
                        + peripheral_grid_height(periph_count)
                        + DEVICE_SECTION_GAP
                };
                let base_h = devices_tab_content_height(true, bat_count, 0, 3, 2);
                assert!(
                    (h - base_h - expected_periph_h).abs() < 1e-4,
                    "peripherals delta mismatch for bat={bat_count} periph={periph_count}"
                );
                let max_scroll = (h - avail_h).max(0.0);
                assert_eq!(
                    apply_scroll_delta(0.0, max_scroll, -9000.0, DEVICE_ROW_STRIDE),
                    max_scroll
                );
                assert_eq!(
                    apply_scroll_delta(max_scroll, max_scroll, 9000.0, DEVICE_ROW_STRIDE),
                    0.0
                );
            }
        }

        let tall_h = devices_tab_content_height(true, 4, 6, 4, 3);
        let max_scroll = (tall_h - avail_h).max(0.0);
        assert!(
            max_scroll > 0.0,
            "expected scrolling with 5 rings + 6 peripherals + 7 audio devices"
        );

        // Ring accent color thresholds
        assert_eq!(battery_ring_accent_rgb(50, false), BATTERY_EMERALD_RGB);
        assert_eq!(battery_ring_accent_rgb(15, true), BATTERY_EMERALD_RGB);
        assert_eq!(battery_ring_accent_rgb(49, false), BATTERY_AMBER_RGB);
        assert_eq!(battery_ring_accent_rgb(21, false), BATTERY_AMBER_RGB);
        assert_eq!(battery_ring_accent_rgb(20, false), BATTERY_ROSE_RGB);

        // Clean audio display name formatting puts device name first for generic prefixes
        assert_eq!(
            format_audio_device_display_name("Headphones (UGREEN HiTune Max5c)"),
            "UGREEN HiTune Max5c · Headphones"
        );
        assert_eq!(
            format_audio_device_display_name("Speakers (Realtek(R) Audio)"),
            "Realtek(R) Audio · Speakers"
        );
        assert_eq!(
            format_audio_device_display_name("DELL U2723QE (NVIDIA High Definition Audio)"),
            "DELL U2723QE (NVIDIA High Definition Audio)"
        );
        assert_eq!(
            format_audio_device_display_name("Microphone (Blue Yeti Microphone)"),
            "Blue Yeti Microphone"
        );

        // Transport sub-labels
        assert_eq!(peripheral_transport_label(PeripheralTransport::Usb), "USB");
        assert_eq!(
            peripheral_transport_label(PeripheralTransport::Wireless),
            "2.4G"
        );
    }

    #[test]
    fn peripheral_card_rects_fit_strictly_without_overlap_for_odd_and_even_counts() {
        let w = AUDIO_W as f32;
        let left = SHELL_PAD_X;
        let right_bound = w - SHELL_PAD_X;
        let content_w = right_bound - left;
        let top = CONTENT_TOP_Y + 40.0;

        assert!(peripheral_card_rects(left, top, content_w, 0).is_empty());
        assert_eq!(peripheral_grid_height(0), 0.0);

        for count in [1usize, 2, 3, 4, 5, 6] {
            let rects = peripheral_card_rects(left, top, content_w, count);
            assert_eq!(rects.len(), count);
            let grid_h = peripheral_grid_height(count);
            let expected_bottom = top + grid_h;

            for (i, r) in rects.iter().enumerate() {
                assert!(
                    r.left >= left - 1e-4 && r.right <= right_bound + 1e-4,
                    "count={count} card {i} out of horizontal bounds: {r:?}"
                );
                assert!(
                    r.top >= top - 1e-4 && r.bottom <= expected_bottom + 1e-4,
                    "count={count} card {i} out of vertical bounds: {r:?}"
                );
                assert!(
                    (r.bottom - r.top - PERIPHERAL_CARD_H).abs() < 1e-4,
                    "count={count} card {i} height mismatch"
                );
                for (j, other) in rects.iter().enumerate().skip(i + 1) {
                    let overlaps_x = r.left < other.right - 1e-4 && other.left < r.right - 1e-4;
                    let overlaps_y = r.top < other.bottom - 1e-4 && other.top < r.bottom - 1e-4;
                    assert!(
                        !(overlaps_x && overlaps_y),
                        "count={count} cards {i} and {j} overlap: {r:?} vs {other:?}"
                    );
                }
            }

            // Odd final card spans full content_w cleanly; even rows split with exact 8 DIP gap
            let last = rects[count - 1];
            assert!((last.bottom - expected_bottom).abs() < 1e-4);
            if count % 2 == 1 {
                assert!((last.left - left).abs() < 1e-4);
                assert!((last.right - right_bound).abs() < 1e-4);
            } else {
                let prev = rects[count - 2];
                assert!((last.left - prev.right - PERIPHERAL_CARD_GAP).abs() < 1e-4);
                assert!((last.right - right_bound).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn audio_popup_production_source_contains_zero_emojis() {
        let src = include_str!("audio_popup.rs").replace("\r\n", "\n");
        let prod = src
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .expect("audio_popup.rs must have production section");
        assert!(
            prod.lines().count() > 5000,
            "production slice unexpectedly short ({} lines)",
            prod.lines().count()
        );
        for (line_idx, line) in prod.lines().enumerate() {
            for ch in line.chars() {
                let is_emoji = ('\u{1F300}'..='\u{1FAFF}').contains(&ch)
                    || ('\u{2600}'..='\u{27BF}').contains(&ch)
                    || ch == '\u{FE0F}';
                assert!(
                    !is_emoji,
                    "forbidden emoji U+{:04X} found in audio_popup.rs line {}: {}",
                    ch as u32,
                    line_idx + 1,
                    line.trim()
                );
            }
        }
    }
}
