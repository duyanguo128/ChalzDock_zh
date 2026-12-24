use super::{DynamicIslandView, DETAIL_HEADER_H, DETAIL_HEADER_TOP};
use crate::config::AppConfig;
use crate::gfx::dcomp::{point_in_rect, rect_f};
use crate::sys::power::{
    BatteryDetails, BatteryDeviceKind, BatteryHealth, BatteryHistory7d, BatteryHistoryPoint,
    ConnectedBatteryDevice,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
    D2D1_COLOR_SPACE_SRGB, D2D1_EXTEND_MODE_CLAMP, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
};

pub(super) const BATTERY_EXPANDED_H: f32 = 440.0;

const EMERALD_RGB: (f32, f32, f32) = (74.0 / 255.0, 222.0 / 255.0, 128.0 / 255.0);
const AMBER_RGB: (f32, f32, f32) = (245.0 / 255.0, 185.0 / 255.0, 89.0 / 255.0);
const ROSE_RGB: (f32, f32, f32) = (251.0 / 255.0, 113.0 / 255.0, 133.0 / 255.0);
const SKY_FILL_RGB: (f32, f32, f32) = (96.0 / 255.0, 185.0 / 255.0, 1.0);
const SKY_STROKE_RGB: (f32, f32, f32) = (125.0 / 255.0, 211.0 / 255.0, 252.0 / 255.0);
const PLATINUM_RGB: (f32, f32, f32) = (228.0 / 255.0, 228.0 / 255.0, 231.0 / 255.0);

#[derive(Debug, Clone, Copy)]
pub(super) struct BatteryLayout {
    pub empty_card: D2D_RECT_F,
    pub desktop_devices_card: D2D_RECT_F,
    pub level_card: D2D_RECT_F,
    pub health_card: D2D_RECT_F,
    pub bt_strip_card: Option<D2D_RECT_F>,
    pub ring_slots: [D2D_RECT_F; 5],
    pub ring_slot_count: usize,
    pub spec_cards: [D2D_RECT_F; 8],
    pub chart_card: D2D_RECT_F,
    pub plot_rect: D2D_RECT_F,
    pub day_label_y: f32,
}

struct SpecCell<'a> {
    icon: SpecIconKind,
    label: &'a str,
    value: String,
    accent: (f32, f32, f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpecIconKind {
    Status,
    CurrentCap,
    FullCharge,
    DesignCap,
    Voltage,
    PowerRate,
    Cycles,
    Chemistry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RingDeviceIcon {
    Laptop,
    Headphones,
    Mouse,
    Keyboard,
    Gamepad,
    Other,
}

impl From<BatteryDeviceKind> for RingDeviceIcon {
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

pub(super) fn battery_layout(
    x0: f32,
    content_y: f32,
    w: f32,
    has_battery: bool,
    connected_count: usize,
) -> BatteryLayout {
    let safe_w = if w.is_finite() { w.max(0.0) } else { 0.0 };
    let pad = 14.0f32.min(safe_w * 0.5);
    let inner_x = x0 + pad;
    let inner_w = (safe_w - pad * 2.0).max(0.0);
    let gap = if inner_w >= 80.0 { 8.0 } else { 2.0 };
    let top_y = content_y + 4.0;

    let bt_count = connected_count.min(4);
    let has_bt = bt_count > 0;

    // Centered desktop / no-battery empty state card
    let empty_w = inner_w.min(340.0);
    let empty_h = 176.0;
    let empty_card = rect_f(
        inner_x + (inner_w - empty_w) * 0.5,
        top_y + 92.0,
        empty_w,
        empty_h,
    );

    // Centered desktop showcase card when AC-only PC has wireless battery peripherals
    let desktop_devices_card = rect_f(inner_x, top_y + 68.0, inner_w, 218.0);

    // Adaptive vertical heights: compact when Bluetooth ring strip is visible on laptop
    let compact = has_battery && has_bt;
    let v_gap = if compact { 6.0 } else { 8.0 };
    let hero_h = if compact { 72.0 } else { 80.0 };
    let half_w = ((inner_w - gap) * 0.5).max(0.0);
    let level_card = rect_f(inner_x, top_y, half_w, hero_h);
    let health_card = rect_f(inner_x + half_w + gap, top_y, half_w, hero_h);

    let (bt_strip_card, mid_y) = if compact {
        let bt_y = top_y + hero_h + v_gap;
        let bt_h = 68.0;
        (
            Some(rect_f(inner_x, bt_y, inner_w, bt_h)),
            bt_y + bt_h + v_gap,
        )
    } else {
        (None, top_y + hero_h + v_gap)
    };

    // Middle Row — 2x4 Vector Spec Grid
    let spec_row_h = if compact { 44.0 } else { 51.0 };
    let spec_row_gap = 6.0;
    let spec_col_w = ((inner_w - gap * 3.0) / 4.0).max(0.0);
    let spec_cards = std::array::from_fn(|idx| {
        let col = (idx % 4) as f32;
        let row = (idx / 4) as f32;
        rect_f(
            inner_x + col * (spec_col_w + gap),
            mid_y + row * (spec_row_h + spec_row_gap),
            spec_col_w,
            spec_row_h,
        )
    });

    // Bottom Row — 7-Day Battery Levels Area Chart
    let bot_y = mid_y + spec_row_h * 2.0 + spec_row_gap + v_gap;
    let chart_h = if compact { 122.0 } else { 166.0 };
    let chart_card = rect_f(inner_x, bot_y, inner_w, chart_h);

    let y_axis_pad = 36.0f32.min(inner_w * 0.4);
    let right_pad = 12.0f32.min((inner_w - y_axis_pad).max(0.0) * 0.5);
    let plot_left = chart_card.left + y_axis_pad;
    let plot_w = (chart_card.right - right_pad - plot_left).max(0.0);
    let chart_header_h = if compact { 28.0 } else { 32.0 };
    let chart_bottom_pad = if compact { 22.0 } else { 24.0 };
    let plot_top = chart_card.top + chart_header_h;
    let plot_h = (chart_card.bottom - chart_bottom_pad - plot_top).max(0.0);
    let plot_rect = rect_f(plot_left, plot_top, plot_w, plot_h);
    let day_label_y = plot_rect.bottom + 4.0;

    // Evenly spaced ring slots for either the Laptop + BT strip or Desktop BT showcase
    let mut ring_slots = [rect_f(0.0, 0.0, 0.0, 0.0); 5];
    let ring_slot_count = if has_battery && has_bt {
        let count = (1 + bt_count).min(5);
        if let Some(strip) = bt_strip_card {
            let strip_w = (strip.right - strip.left).max(0.0);
            let h_pad = 8.0f32.min(strip_w * 0.25);
            let avail_w = (strip_w - h_pad * 2.0).max(0.0);
            let slot_w = avail_w / count as f32;
            let slot_h = (strip.bottom - strip.top).max(0.0);
            for (i, slot) in ring_slots.iter_mut().take(count).enumerate() {
                *slot = rect_f(strip.left + h_pad + i as f32 * slot_w, strip.top, slot_w, slot_h);
            }
        }
        count
    } else if !has_battery && has_bt {
        let count = bt_count.min(4);
        let card = desktop_devices_card;
        let card_w = (card.right - card.left).max(0.0);
        let h_pad = 16.0f32.min(card_w * 0.25);
        let avail_w = (card_w - h_pad * 2.0).max(0.0);
        let slot_w = avail_w / count as f32;
        let slot_top = card.top + 48.0;
        let slot_h = (card.bottom - 16.0 - slot_top).max(0.0);
        for (i, slot) in ring_slots.iter_mut().take(count).enumerate() {
            *slot = rect_f(card.left + h_pad + i as f32 * slot_w, slot_top, slot_w, slot_h);
        }
        count
    } else {
        0
    };

    BatteryLayout {
        empty_card,
        desktop_devices_card,
        level_card,
        health_card,
        bt_strip_card,
        ring_slots,
        ring_slot_count,
        spec_cards,
        chart_card,
        plot_rect,
        day_label_y,
    }
}

pub(super) fn battery_ring_sweep_deg(percent: u8) -> f32 {
    let clamped = f32::from(percent.min(100));
    (clamped / 100.0 * 360.0).clamp(0.0, 360.0)
}

pub(super) fn truncate_ring_device_name(name: &str, max_chars: usize) -> String {
    let trimmed = name.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    let char_count = trimmed.chars().count();
    if char_count <= max_chars {
        return trimmed.to_string();
    }
    if max_chars == 1 {
        return "\u{2026}".to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars - 1).collect();
    format!("{}\u{2026}", prefix.trim_end())
}

pub(super) fn battery_level_hero_rects(
    card_r: D2D_RECT_F,
    show_laptop_ring: bool,
    status_lbl: &str,
) -> (bool, D2D_RECT_F, Option<D2D_RECT_F>) {
    const GAP: f32 = 8.0;
    const MIN_KPI_WITH_PILL: f32 = 64.0;
    const MIN_PILL_W: f32 = 58.0;
    const MAX_PILL_W: f32 = 128.0;

    let cw = (card_r.right - card_r.left).max(0.0);
    let ch = (card_r.bottom - card_r.top).max(0.0);
    let compact = ch < 76.0;
    let draw_ring = show_laptop_ring && !compact && cw >= 180.0;
    let text_left = (card_r.left + if draw_ring { 55.0 } else { 13.0 }).min(card_r.right);
    let inner_right = (card_r.right - 13.0).max(text_left);
    let avail_w = (inner_right - text_left).max(0.0);

    let kpi_y = card_r.top + if compact { 21.0 } else { 25.0 };
    let pill_y = card_r.top + if compact { 23.0 } else { 28.0 };
    let pill_h = if compact { 20.0 } else { 22.0 };

    let max_pill_w = (avail_w - MIN_KPI_WITH_PILL - GAP).min(MAX_PILL_W);
    let (kpi_w, pill_r) = if max_pill_w >= MIN_PILL_W {
        let pill_w =
            (status_lbl.chars().count() as f32 * 6.3 + 18.0).clamp(MIN_PILL_W, max_pill_w);
        let pill_left = inner_right - pill_w;
        let kpi_w = (pill_left - GAP - text_left).clamp(0.0, 96.0);
        (kpi_w, Some(rect_f(pill_left, pill_y, pill_w, pill_h)))
    } else {
        (avail_w.clamp(0.0, 96.0), None)
    };

    (draw_ring, rect_f(text_left, kpi_y, kpi_w, 28.0), pill_r)
}

pub(super) fn battery_health_hero_rects(
    card_r: D2D_RECT_F,
    cap_lbl: &str,
) -> (D2D_RECT_F, Option<D2D_RECT_F>) {
    const GAP: f32 = 8.0;
    const MIN_KPI_WITH_CAP: f32 = 64.0;
    const MIN_CAP_W: f32 = 52.0;
    const MAX_CAP_W: f32 = 136.0;

    let ch = (card_r.bottom - card_r.top).max(0.0);
    let compact = ch < 76.0;
    let text_left = (card_r.left + 13.0).min(card_r.right);
    let inner_right = (card_r.right - 13.0).max(text_left);
    let avail_w = (inner_right - text_left).max(0.0);
    let kpi_y = card_r.top + if compact { 21.0 } else { 25.0 };

    let max_cap_w = (avail_w - MIN_KPI_WITH_CAP - GAP).min(MAX_CAP_W);
    let (kpi_w, cap_r) = if max_cap_w >= MIN_CAP_W {
        let cap_w = (cap_lbl.chars().count() as f32 * 6.8 + 8.0).clamp(MIN_CAP_W, max_cap_w);
        let cap_left = inner_right - cap_w;
        let kpi_w = (cap_left - GAP - text_left).clamp(0.0, 96.0);
        (kpi_w, Some(rect_f(cap_left, kpi_y + 5.0, cap_w, 18.0)))
    } else {
        (avail_w.clamp(0.0, 96.0), None)
    };

    (rect_f(text_left, kpi_y, kpi_w, 28.0), cap_r)
}

pub(super) fn battery_header_device_pill_rect(
    x0: f32,
    y0: f32,
    w: f32,
    label: &str,
) -> Option<D2D_RECT_F> {
    let max_pill_w = (w - 220.0).min(210.0);
    if !max_pill_w.is_finite() || max_pill_w < 72.0 {
        return None;
    }
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    let settings_left = x0 + w - 14.0 - btn_sz;
    let pill_w = (label.chars().count() as f32 * 6.2 + 22.0).clamp(72.0, max_pill_w);
    Some(rect_f(settings_left - 8.0 - pill_w, cy + 2.0, pill_w, 24.0))
}

pub(super) fn format_wh_from_mwh(mwh: u32) -> String {
    format!("{:.1} Wh", f64::from(mwh) / 1000.0)
}

pub(super) fn format_wh_opt(mwh: Option<u32>) -> String {
    match mwh {
        Some(v) => format_wh_from_mwh(v),
        None => "—".to_string(),
    }
}

pub(super) fn format_wh_if_absolute(mwh: u32, capacity_is_relative: bool) -> String {
    if mwh > 0 && !capacity_is_relative {
        format_wh_from_mwh(mwh)
    } else {
        "—".to_string()
    }
}

pub(super) fn format_volts(mv: Option<u32>) -> String {
    match mv {
        Some(v) if v > 0 => format!("{:.2} V", f64::from(v) / 1000.0),
        _ => "—".to_string(),
    }
}

pub(super) fn format_power_rate(rate_mw: Option<i32>) -> (&'static str, String) {
    match rate_mw {
        Some(r) if r > 0 => ("Charge rate", format!("{:.1} W", f64::from(r) / 1000.0)),
        Some(r) if r < 0 => (
            "Discharge rate",
            format!("{:.1} W", f64::from(r.unsigned_abs()) / 1000.0),
        ),
        Some(_) => ("Power rate", "0.0 W".to_string()),
        None => ("Power rate", "—".to_string()),
    }
}

pub(super) fn format_life_remaining(life_secs: u32) -> String {
    let h = life_secs / 3600;
    let m = (life_secs % 3600) / 60;
    if h > 0 {
        format!("{h}h {m}m left")
    } else {
        format!("{}m left", m.max(1))
    }
}

pub(super) fn battery_charging_status_value(health: &BatteryHealth) -> &'static str {
    if !health.has_battery {
        "AC Power"
    } else if health.charging {
        "Charging"
    } else if health.ac_online && health.percent >= 99 {
        "Fully charged"
    } else if health.ac_online {
        "Plugged in (idle)"
    } else {
        "Discharging"
    }
}

pub(super) fn battery_hero_status_pill(health: &BatteryHealth) -> String {
    if !health.has_battery {
        return "AC Power".to_string();
    }
    if health.charging {
        "Charging".to_string()
    } else if health.ac_online && health.percent >= 99 {
        "Full".to_string()
    } else if health.ac_online {
        "Plugged in".to_string()
    } else if let Some(secs) = health.life_secs.filter(|&s| s > 0) {
        format_life_remaining(secs)
    } else {
        "Discharging".to_string()
    }
}

pub(super) fn battery_capacity_summary(health: &BatteryHealth) -> String {
    if !health.capacity_is_relative
        && health.full_charge_mwh > 0
        && health.design_capacity_mwh > 0
    {
        format!(
            "{:.1} / {:.1} Wh",
            f64::from(health.full_charge_mwh) / 1000.0,
            f64::from(health.design_capacity_mwh) / 1000.0
        )
    } else if health.capacity_is_relative {
        "Relative".to_string()
    } else {
        "—".to_string()
    }
}

pub(super) fn format_hub_battery_subtitle(health: &BatteryHealth) -> String {
    if !health.has_battery {
        return "AC Power".to_string();
    }
    let pct = health.percent.min(100);
    if let Some(rate_mw) = health.rate_mw.filter(|&r| r != 0) {
        let watts = f64::from(rate_mw.unsigned_abs()) / 1000.0;
        format!("{pct}% \u{00B7} {watts:.1}W")
    } else if health.charging {
        format!("{pct}% \u{00B7} Charging")
    } else if health.ac_online {
        format!("{pct}% \u{00B7} Plugged")
    } else {
        format!("{pct}% \u{00B7} Battery")
    }
}

pub(super) fn level_accent_rgb(percent: u8, charging: bool) -> (f32, f32, f32) {
    if charging || percent >= 50 {
        EMERALD_RGB
    } else if percent >= 21 {
        AMBER_RGB
    } else {
        ROSE_RGB
    }
}

pub(super) fn health_accent_rgb(health_pct: Option<u8>) -> (f32, f32, f32) {
    match health_pct {
        Some(h) if h >= 80 => EMERALD_RGB,
        Some(h) if h >= 60 => AMBER_RGB,
        Some(_) => ROSE_RGB,
        None => PLATINUM_RGB,
    }
}

pub(super) fn battery_chart_points(
    plot_rect: D2D_RECT_F,
    points: &[BatteryHistoryPoint],
) -> Vec<D2D_POINT_2F> {
    let pw = (plot_rect.right - plot_rect.left).max(0.0);
    let ph = (plot_rect.bottom - plot_rect.top).max(0.0);
    points
        .iter()
        .map(|pt| {
            let xn = if pt.x_norm.is_finite() {
                pt.x_norm.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let yn = (f32::from(pt.percent.min(100)) / 100.0).clamp(0.0, 1.0);
            D2D_POINT_2F {
                x: plot_rect.left + pw * xn,
                y: plot_rect.bottom - ph * yn,
            }
        })
        .collect()
}

pub(super) fn nearest_history_point_index(
    plot_rect: D2D_RECT_F,
    mouse_pos: Option<(f32, f32)>,
    points: &[BatteryHistoryPoint],
) -> Option<usize> {
    if points.is_empty() {
        return None;
    }
    let pw = plot_rect.right - plot_rect.left;
    let ph = plot_rect.bottom - plot_rect.top;
    if pw <= 0.5 || ph <= 0.5 {
        return None;
    }
    let (mx, my) = mouse_pos?;
    if !point_in_rect(mx, my, plot_rect) {
        return None;
    }
    let cursor_x_norm = ((mx - plot_rect.left) / pw).clamp(0.0, 1.0);
    let mut best_idx = 0usize;
    let mut best_dist = f32::INFINITY;
    for (idx, pt) in points.iter().enumerate() {
        let xn = if pt.x_norm.is_finite() {
            pt.x_norm.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dist = (xn - cursor_x_norm).abs();
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    Some(best_idx)
}

pub(super) fn format_history_hover_readout(pt: &BatteryHistoryPoint) -> String {
    let pct = pt.percent.min(100);
    let state = if pt.charging {
        "Charging"
    } else if pt.ac_online {
        "Plugged in"
    } else {
        "On battery"
    };
    let lbl = pt.label.trim();
    if lbl.is_empty() {
        format!("{pct}% \u{00B7} {state}")
    } else {
        format!("{pct}% \u{00B7} {lbl} \u{00B7} {state}")
    }
}

pub(super) fn battery_header_device_label(
    health: &BatteryHealth,
    details: Option<&BatteryDetails>,
    connected_count: usize,
) -> Option<String> {
    if !health.has_battery {
        return (connected_count > 0).then(|| "AC Power".to_string());
    }
    details
        .and_then(|d| d.device_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

impl DynamicIslandView {
    /// Crisp Direct2D geometric Battery icon used on the Home Hub tile, Detail Header, and Compact Pill.
    pub(super) fn draw_battery_module_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
        health: &BatteryHealth,
    ) {
        let s = scale;
        let body_w = 11.4 * s;
        let body_h = 6.8 * s;
        let body_r = rect_f(cx - body_w * 0.5 - 0.8 * s, cy - body_h * 0.5, body_w, body_h);
        self.surface
            .stroke_rounded_rect(body_r, 1.8 * s, (1.3 * s).max(1.0), col);
        // Terminal nub
        self.surface.fill_rounded_rect(
            rect_f(body_r.right + 0.8 * s, cy - 1.8 * s, 1.6 * s, 3.6 * s),
            0.7 * s,
            col,
        );

        let fill_col = if !health.has_battery {
            (PLATINUM_RGB.0, PLATINUM_RGB.1, PLATINUM_RGB.2, 0.72 * col.3)
        } else {
            let rgb = level_accent_rgb(health.percent, health.charging);
            (rgb.0, rgb.1, rgb.2, 0.96 * col.3)
        };
        let frac = if health.has_battery {
            (f32::from(health.percent.min(100)) / 100.0).clamp(0.14, 1.0)
        } else {
            1.0
        };
        let inner_pad = 1.6 * s;
        let max_fw = (body_w - inner_pad * 2.0).max(1.0);
        let fill_r = rect_f(
            body_r.left + inner_pad,
            body_r.top + inner_pad,
            (max_fw * frac).max(1.8 * s),
            (body_h - inner_pad * 2.0).max(1.4 * s),
        );
        self.surface.fill_rounded_rect(fill_r, 0.85 * s, fill_col);
    }

    pub(super) fn draw_battery_header_right(
        &self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
        health: &BatteryHealth,
    ) {
        let Some(label) = battery_header_device_label(
            health,
            self.battery_details.as_ref(),
            self.connected_batteries.len(),
        ) else {
            return;
        };
        let Some(pill_r) = battery_header_device_pill_rect(x0, y0, w, &label) else {
            return;
        };
        let a = alpha.clamp(0.0, 1.0);
        self.surface
            .fill_rounded_rect(pill_r, 12.0, (1.0, 1.0, 1.0, 0.07 * a));
        self.surface
            .stroke_rounded_rect(pill_r, 12.0, 0.85, (1.0, 1.0, 1.0, 0.14 * a));
        self.surface.draw_text_themed(
            cfg,
            &label,
            &self.fmt_tiny_center,
            rect_f(
                pill_r.left + 8.0,
                pill_r.top,
                (pill_r.right - pill_r.left - 16.0).max(20.0),
                pill_r.bottom - pill_r.top,
            ),
            (0.84, 0.87, 0.93, 0.92 * a),
        );
    }

    pub(super) fn draw_expanded_battery(
        &self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        health: &BatteryHealth,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let connected = &self.connected_batteries;
        let layout = battery_layout(x0, content_y, w, health.has_battery, connected.len());

        if !health.has_battery {
            if connected.is_empty() {
                self.draw_battery_empty_state(cfg, layout.empty_card, a);
            } else {
                self.draw_desktop_connected_devices_card(cfg, &layout, connected, a);
            }
            return;
        }

        // 1. Top Row — Dual Hero Cards (with Apple-style Laptop ring when BT strip is absent)
        let show_hero_ring = layout.bt_strip_card.is_none();
        self.draw_battery_level_hero_card(cfg, layout.level_card, health, show_hero_ring, a);
        self.draw_battery_health_hero_card(cfg, layout.health_card, health, a);

        // 2. Optional Connected Devices Ring Strip (Laptop + up to 4 BT peripherals)
        if let Some(strip_r) = layout.bt_strip_card {
            self.draw_battery_ring_strip(cfg, strip_r, &layout, health, connected, a);
        }

        // 3. Middle Row — 2x4 Modern Vector Spec Grid
        let (rate_label, rate_value) = format_power_rate(health.rate_mw);
        let details = self.battery_details.as_ref();
        let chem_val = details
            .and_then(|d| d.chemistry.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("—")
            .to_string();
        let chem_label = details
            .and_then(|d| d.manufacturer.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Chemistry");

        let specs: [SpecCell<'_>; 8] = [
            SpecCell {
                icon: SpecIconKind::Status,
                label: "Charging status",
                value: battery_charging_status_value(health).to_string(),
                accent: if health.charging || (health.ac_online && health.percent >= 99) {
                    EMERALD_RGB
                } else {
                    PLATINUM_RGB
                },
            },
            SpecCell {
                icon: SpecIconKind::CurrentCap,
                label: "Current capacity",
                value: format_wh_opt(health.current_capacity_mwh),
                accent: SKY_STROKE_RGB,
            },
            SpecCell {
                icon: SpecIconKind::FullCharge,
                label: "Full charge",
                value: format_wh_if_absolute(health.full_charge_mwh, health.capacity_is_relative),
                accent: EMERALD_RGB,
            },
            SpecCell {
                icon: SpecIconKind::DesignCap,
                label: "Design capacity",
                value: format_wh_if_absolute(
                    health.design_capacity_mwh,
                    health.capacity_is_relative,
                ),
                accent: PLATINUM_RGB,
            },
            SpecCell {
                icon: SpecIconKind::Voltage,
                label: "Voltage",
                value: format_volts(health.voltage_mv),
                accent: AMBER_RGB,
            },
            SpecCell {
                icon: SpecIconKind::PowerRate,
                label: rate_label,
                value: rate_value,
                accent: if health.rate_mw.is_some_and(|r| r > 0) {
                    EMERALD_RGB
                } else if health.rate_mw.is_some_and(|r| r < 0) {
                    AMBER_RGB
                } else {
                    PLATINUM_RGB
                },
            },
            SpecCell {
                icon: SpecIconKind::Cycles,
                label: "Cycle count",
                value: health
                    .cycle_count
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "—".to_string()),
                accent: PLATINUM_RGB,
            },
            SpecCell {
                icon: SpecIconKind::Chemistry,
                label: chem_label,
                value: chem_val,
                accent: SKY_STROKE_RGB,
            },
        ];

        for (card_r, spec) in layout.spec_cards.iter().zip(specs.iter()) {
            self.draw_battery_spec_card(
                cfg,
                *card_r,
                spec.icon,
                spec.label,
                &spec.value,
                spec.accent,
                a,
            );
        }

        // 4. Bottom Row — 7-Day Battery Levels Area Chart
        self.draw_battery_history_chart(
            cfg,
            &layout,
            health,
            self.battery_history.as_ref(),
            a,
        );
    }

    fn draw_battery_empty_state(&self, cfg: &AppConfig, card_r: D2D_RECT_F, a: f32) {
        self.draw_glass_plate(card_r, 16.0, a, 0.36);
        let cx = (card_r.left + card_r.right) * 0.5;
        let icon_cy = card_r.top + 54.0;
        self.surface
            .fill_ellipse(cx, icon_cy, 24.0, 24.0, (1.0, 1.0, 1.0, 0.06 * a));
        self.surface
            .stroke_ellipse(cx, icon_cy, 23.5, 23.5, 0.9, (1.0, 1.0, 1.0, 0.14 * a));
        self.draw_ac_plug_icon(
            cx,
            icon_cy,
            1.45,
            (PLATINUM_RGB.0, PLATINUM_RGB.1, PLATINUM_RGB.2, 0.94 * a),
        );

        let cw = (card_r.right - card_r.left - 28.0).max(40.0);
        self.surface.draw_text_themed(
            cfg,
            "AC Power",
            &self.fmt_center,
            rect_f(card_r.left + 14.0, card_r.top + 92.0, cw, 22.0),
            (0.96, 0.97, 0.99, 0.98 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            "No battery detected on this Windows device.",
            &self.fmt_sub_center,
            rect_f(card_r.left + 14.0, card_r.top + 116.0, cw, 34.0),
            (0.64, 0.68, 0.76, 0.88 * a),
        );
    }

    fn draw_desktop_connected_devices_card(
        &self,
        cfg: &AppConfig,
        layout: &BatteryLayout,
        connected: &[ConnectedBatteryDevice],
        a: f32,
    ) {
        let card_r = layout.desktop_devices_card;
        let cw = (card_r.right - card_r.left).max(0.0);
        if cw < 40.0 {
            return;
        }
        self.draw_glass_plate(card_r, 16.0, a, 0.36);

        let count = layout.ring_slot_count.min(connected.len());
        self.surface.draw_text_themed(
            cfg,
            "CONNECTED DEVICES",
            &self.fmt_tiny,
            rect_f(card_r.left + 16.0, card_r.top + 13.0, (cw - 32.0).max(20.0), 15.0),
            (0.64, 0.68, 0.76, 0.90 * a),
        );

        let sub_w = (cw - 170.0).clamp(0.0, 200.0);
        if sub_w >= 64.0 {
            let sub_lbl = if count == 1 {
                "1 wireless device".to_string()
            } else {
                format!("{count} wireless devices")
            };
            self.surface.draw_text_themed(
                cfg,
                &sub_lbl,
                &self.fmt_tiny_right,
                rect_f(card_r.right - 16.0 - sub_w, card_r.top + 13.0, sub_w, 15.0),
                (0.72, 0.76, 0.84, 0.86 * a),
            );
        }

        // Subtle horizontal hairline below header
        self.surface.draw_line(
            card_r.left + 16.0,
            card_r.top + 36.0,
            card_r.right - 16.0,
            card_r.top + 36.0,
            0.75,
            (1.0, 1.0, 1.0, 0.07 * a),
        );

        for (idx, (slot, dev)) in layout.ring_slots[..count]
            .iter()
            .zip(connected.iter())
            .enumerate()
        {
            if idx > 0 {
                self.surface.draw_line(
                    slot.left,
                    slot.top + 16.0,
                    slot.left,
                    slot.bottom - 16.0,
                    0.75,
                    (1.0, 1.0, 1.0, 0.06 * a),
                );
            }
            let sw = (slot.right - slot.left).max(0.0);
            let sh = (slot.bottom - slot.top).max(0.0);
            if sw < 32.0 || sh < 60.0 {
                continue;
            }
            let rcx = (slot.left + slot.right) * 0.5;
            let radius = (sw * 0.30).clamp(8.0, 26.0);
            let rcy = slot.top + 46.0;
            let pct = dev.percent.min(100);
            self.draw_battery_ring_glyph(
                rcx,
                rcy,
                radius,
                4.0,
                pct,
                false,
                false,
                false,
                RingDeviceIcon::from(dev.kind),
                a,
            );

            let text_w = (sw - 12.0).max(16.0);
            let text_x = slot.left + 6.0;
            self.surface.draw_text_themed(
                cfg,
                &format!("{pct}%"),
                &self.fmt_center,
                rect_f(text_x, rcy + radius + 14.0, text_w, 18.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
            let short_name = truncate_ring_device_name(&dev.name, 16);
            self.surface.draw_text_themed(
                cfg,
                &short_name,
                &self.fmt_sub_center,
                rect_f(text_x, rcy + radius + 34.0, text_w, 18.0),
                (0.68, 0.72, 0.80, 0.90 * a),
            );
        }
    }

    fn draw_battery_ring_strip(
        &self,
        cfg: &AppConfig,
        strip_r: D2D_RECT_F,
        layout: &BatteryLayout,
        health: &BatteryHealth,
        connected: &[ConnectedBatteryDevice],
        a: f32,
    ) {
        let cw = (strip_r.right - strip_r.left).max(0.0);
        if cw < 40.0 || layout.ring_slot_count == 0 {
            return;
        }
        self.draw_glass_plate(strip_r, 13.0, a, 0.34);

        let total_slots = layout.ring_slot_count.min(5);
        for idx in 0..total_slots {
            let slot = layout.ring_slots[idx];
            if idx > 0 {
                self.surface.draw_line(
                    slot.left,
                    strip_r.top + 10.0,
                    slot.left,
                    strip_r.bottom - 10.0,
                    0.75,
                    (1.0, 1.0, 1.0, 0.06 * a),
                );
            }
            let sw = (slot.right - slot.left).max(0.0);
            let sh = (slot.bottom - slot.top).max(0.0);
            if sw < 28.0 || sh < 44.0 {
                continue;
            }
            let rcx = (slot.left + slot.right) * 0.5;
            let radius = (sw * 0.28).clamp(7.0, 15.0);
            let rcy = strip_r.top + 21.0;

            let (pct, charging, ac_online, is_laptop, icon, label) = if idx == 0 {
                (
                    health.percent.min(100),
                    health.charging,
                    health.ac_online,
                    true,
                    RingDeviceIcon::Laptop,
                    "Laptop".to_string(),
                )
            } else if let Some(dev) = connected.get(idx - 1) {
                (
                    dev.percent.min(100),
                    false,
                    false,
                    false,
                    RingDeviceIcon::from(dev.kind),
                    truncate_ring_device_name(&dev.name, 12),
                )
            } else {
                continue;
            };

            self.draw_battery_ring_glyph(
                rcx,
                rcy,
                radius,
                2.8,
                pct,
                charging,
                ac_online,
                is_laptop,
                icon,
                a,
            );

            let tw = (sw - 8.0).max(16.0);
            let tx = slot.left + 4.0;
            self.surface.draw_text_themed(
                cfg,
                &format!("{pct}%"),
                &self.fmt_tiny_center,
                rect_f(tx, strip_r.top + 39.0, tw, 13.0),
                (0.96, 0.97, 0.99, 0.98 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &label,
                &self.fmt_micro,
                rect_f(tx, strip_r.top + 52.0, tw, 13.0),
                (0.64, 0.68, 0.76, 0.88 * a),
            );
        }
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
        show_power_badge: bool,
        icon: RingDeviceIcon,
        a: f32,
    ) {
        if radius <= 2.0 {
            return;
        }
        let inner_r = (radius - stroke * 0.45).max(1.0);
        // Dark-glass center well
        self.surface
            .fill_ellipse(cx, cy, inner_r, inner_r, (0.04, 0.05, 0.07, 0.44 * a));
        // Full 360° recessed track ring
        self.surface
            .stroke_ellipse(cx, cy, radius, radius, stroke, (1.0, 1.0, 1.0, 0.11 * a));

        let rgb = level_accent_rgb(percent, charging);
        let sweep = battery_ring_sweep_deg(percent);
        if sweep > 0.01 {
            // Subtle luminous halo arc
            self.surface.draw_arc(
                cx,
                cy,
                radius,
                -90.0,
                sweep,
                stroke * 1.65,
                (rgb.0, rgb.1, rgb.2, 0.18 * a),
            );
            // Primary progress arc
            self.surface.draw_arc(
                cx,
                cy,
                radius,
                -90.0,
                sweep,
                stroke,
                (rgb.0, rgb.1, rgb.2, 0.96 * a),
            );
        }

        let icon_scale = (radius / 15.0).clamp(0.6, 1.65);
        self.draw_ring_device_icon(
            icon,
            cx,
            cy,
            icon_scale,
            (0.94, 0.96, 0.99, 0.94 * a),
        );

        // Optional charging bolt / AC plug status badge on bottom-right of Laptop ring
        if show_power_badge && (charging || ac_online) {
            let bx = cx + radius * 0.74;
            let by = cy + radius * 0.74;
            let br = (radius * 0.34).clamp(4.6, 6.6);
            self.surface.fill_ellipse(
                bx,
                by,
                br + 1.1,
                br + 1.1,
                (0.06, 0.07, 0.09, 0.96 * a),
            );
            if charging {
                self.surface.fill_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    (EMERALD_RGB.0, EMERALD_RGB.1, EMERALD_RGB.2, 0.24 * a),
                );
                self.surface.stroke_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    0.85,
                    (EMERALD_RGB.0, EMERALD_RGB.1, EMERALD_RGB.2, 0.88 * a),
                );
                let bolt_col = (0.94, 1.0, 0.96, 0.98 * a);
                let bs = (br / 5.2).clamp(0.75, 1.25);
                self.surface.draw_line(
                    bx + 0.5 * bs,
                    by - 2.6 * bs,
                    bx - 1.2 * bs,
                    by + 0.2 * bs,
                    1.1 * bs,
                    bolt_col,
                );
                self.surface.draw_line(
                    bx - 1.2 * bs,
                    by + 0.2 * bs,
                    bx + 0.9 * bs,
                    by + 0.2 * bs,
                    1.1 * bs,
                    bolt_col,
                );
                self.surface.draw_line(
                    bx + 0.9 * bs,
                    by + 0.2 * bs,
                    bx - 0.6 * bs,
                    by + 2.7 * bs,
                    1.1 * bs,
                    bolt_col,
                );
            } else {
                self.surface.fill_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    (PLATINUM_RGB.0, PLATINUM_RGB.1, PLATINUM_RGB.2, 0.16 * a),
                );
                self.surface.stroke_ellipse(
                    bx,
                    by,
                    br,
                    br,
                    0.85,
                    (PLATINUM_RGB.0, PLATINUM_RGB.1, PLATINUM_RGB.2, 0.72 * a),
                );
                let ps = (br / 11.5).clamp(0.36, 0.58);
                self.draw_ac_plug_icon(
                    bx,
                    by,
                    ps,
                    (PLATINUM_RGB.0, PLATINUM_RGB.1, PLATINUM_RGB.2, 0.96 * a),
                );
            }
        }
    }

    fn draw_ring_device_icon(
        &self,
        icon: RingDeviceIcon,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        let sw = (1.25 * s).max(1.0);
        match icon {
            RingDeviceIcon::Laptop => {
                // Sleek screen bezel + lower deck line
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 4.6 * s, cy - 3.6 * s, 9.2 * s, 6.0 * s),
                    1.0 * s,
                    sw,
                    col,
                );
                self.surface.draw_line(
                    cx - 6.2 * s,
                    cy + 3.6 * s,
                    cx + 6.2 * s,
                    cy + 3.6 * s,
                    (1.45 * s).max(1.15),
                    col,
                );
            }
            RingDeviceIcon::Headphones => {
                // Top headband arch + two rounded earcups
                self.surface
                    .draw_arc(cx, cy + 0.5 * s, 4.7 * s, 180.0, 180.0, sw, col);
                self.surface.fill_rounded_rect(
                    rect_f(cx - 5.8 * s, cy + 0.1 * s, 2.2 * s, 4.3 * s),
                    0.95 * s,
                    col,
                );
                self.surface.fill_rounded_rect(
                    rect_f(cx + 3.6 * s, cy + 0.1 * s, 2.2 * s, 4.3 * s),
                    0.95 * s,
                    col,
                );
            }
            RingDeviceIcon::Mouse => {
                // Rounded mouse silhouette + scroll wheel tick
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 3.5 * s, cy - 5.0 * s, 7.0 * s, 10.0 * s),
                    3.3 * s,
                    sw,
                    col,
                );
                self.surface.draw_line(
                    cx,
                    cy - 3.0 * s,
                    cx,
                    cy - 0.8 * s,
                    (1.3 * s).max(1.05),
                    col,
                );
            }
            RingDeviceIcon::Keyboard => {
                // Keyboard frame + 4 top key dots + spacebar
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 5.8 * s, cy - 3.3 * s, 11.6 * s, 6.6 * s),
                    1.2 * s,
                    sw,
                    col,
                );
                for i in 0..4 {
                    let kx = cx - 3.9 * s + i as f32 * 2.6 * s;
                    self.surface.fill_rounded_rect(
                        rect_f(kx - 0.7 * s, cy - 1.8 * s, 1.4 * s, 1.2 * s),
                        0.3 * s,
                        col,
                    );
                }
                self.surface.draw_line(
                    cx - 2.8 * s,
                    cy + 1.4 * s,
                    cx + 2.8 * s,
                    cy + 1.4 * s,
                    (1.2 * s).max(1.0),
                    col,
                );
            }
            RingDeviceIcon::Gamepad => {
                // Rounded controller outline + D-pad + action buttons
                self.surface.stroke_rounded_rect(
                    rect_f(cx - 5.7 * s, cy - 3.1 * s, 11.4 * s, 6.2 * s),
                    2.7 * s,
                    sw,
                    col,
                );
                let dsw = (1.15 * s).max(0.95);
                self.surface
                    .draw_line(cx - 3.6 * s, cy, cx - 1.4 * s, cy, dsw, col);
                self.surface
                    .draw_line(cx - 2.5 * s, cy - 1.1 * s, cx - 2.5 * s, cy + 1.1 * s, dsw, col);
                self.surface
                    .fill_ellipse(cx + 2.0 * s, cy - 0.9 * s, 0.85 * s, 0.85 * s, col);
                self.surface
                    .fill_ellipse(cx + 3.4 * s, cy + 0.8 * s, 0.85 * s, 0.85 * s, col);
            }
            RingDeviceIcon::Other => {
                // Crisp geometric Bluetooth rune
                self.surface
                    .draw_line(cx, cy - 5.0 * s, cx, cy + 5.0 * s, sw, col);
                self.surface
                    .draw_line(cx, cy - 5.0 * s, cx + 3.1 * s, cy - 2.2 * s, sw, col);
                self.surface.draw_line(
                    cx + 3.1 * s,
                    cy - 2.2 * s,
                    cx - 2.5 * s,
                    cy + 2.2 * s,
                    sw,
                    col,
                );
                self.surface
                    .draw_line(cx, cy + 5.0 * s, cx + 3.1 * s, cy + 2.2 * s, sw, col);
                self.surface.draw_line(
                    cx + 3.1 * s,
                    cy + 2.2 * s,
                    cx - 2.5 * s,
                    cy - 2.2 * s,
                    sw,
                    col,
                );
            }
        }
    }

    fn draw_battery_level_hero_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        health: &BatteryHealth,
        show_laptop_ring: bool,
        a: f32,
    ) {
        self.draw_glass_plate(card_r, 14.0, a, 0.36);
        let cw = (card_r.right - card_r.left).max(0.0);
        let ch = (card_r.bottom - card_r.top).max(0.0);
        if cw < 32.0 {
            return;
        }
        let compact = ch < 76.0;
        let pct = health.percent.min(100);
        let accent = level_accent_rgb(pct, health.charging);
        let status_lbl = battery_hero_status_pill(health);
        let (draw_ring, kpi_r, pill_opt) =
            battery_level_hero_rects(card_r, show_laptop_ring, &status_lbl);

        if draw_ring {
            self.draw_battery_ring_glyph(
                card_r.left + 30.0,
                card_r.top + 32.0,
                15.0,
                2.8,
                pct,
                health.charging,
                health.ac_online,
                true,
                RingDeviceIcon::Laptop,
                a,
            );
        }

        let label_y = card_r.top + if compact { 7.0 } else { 9.0 };
        let bar_y = card_r.bottom - if compact { 13.0 } else { 15.0 };

        let label_w = (card_r.right - 13.0 - kpi_r.left).max(0.0);
        if label_w >= 20.0 {
            self.surface.draw_text_themed(
                cfg,
                "BATTERY LEVEL",
                &self.fmt_tiny,
                rect_f(kpi_r.left, label_y, label_w, 14.0),
                (0.64, 0.68, 0.76, 0.90 * a),
            );
        }

        if kpi_r.right - kpi_r.left >= 24.0 {
            self.surface.draw_text_themed(
                cfg,
                &format!("{pct}%"),
                &self.fmt_kpi,
                kpi_r,
                (0.97, 0.98, 1.0, 0.98 * a),
            );
        }

        if let Some(pill_r) = pill_opt {
            let pill_h = (pill_r.bottom - pill_r.top).max(1.0);
            self.surface.fill_rounded_rect(
                pill_r,
                pill_h * 0.5,
                (accent.0, accent.1, accent.2, 0.15 * a),
            );
            self.surface.stroke_rounded_rect(
                pill_r,
                pill_h * 0.5,
                0.85,
                (accent.0, accent.1, accent.2, 0.36 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &status_lbl,
                &self.fmt_tiny_center,
                pill_r,
                (
                    (accent.0 + 0.16).min(1.0),
                    (accent.1 + 0.12).min(1.0),
                    (accent.2 + 0.12).min(1.0),
                    0.98 * a,
                ),
            );
        }

        let bar_w = (cw - 26.0).max(0.0);
        let bar_r = rect_f(card_r.left + 13.0, bar_y, bar_w, 5.5);
        self.surface
            .fill_rounded_rect(bar_r, 2.75, (1.0, 1.0, 1.0, 0.10 * a));
        let fill_w = (bar_w * (f32::from(pct) / 100.0)).clamp(0.0, bar_w);
        if fill_w > 0.5 {
            self.surface.fill_rounded_rect(
                rect_f(bar_r.left, bar_r.top, fill_w.max(5.5).min(bar_w), 5.5),
                2.75,
                (accent.0, accent.1, accent.2, 0.95 * a),
            );
        }
    }

    fn draw_battery_health_hero_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        health: &BatteryHealth,
        a: f32,
    ) {
        self.draw_glass_plate(card_r, 14.0, a, 0.36);
        let cw = (card_r.right - card_r.left).max(0.0);
        let ch = (card_r.bottom - card_r.top).max(0.0);
        if cw < 32.0 {
            return;
        }
        let compact = ch < 76.0;
        let accent = health_accent_rgb(health.health_pct);
        let cap_lbl = battery_capacity_summary(health);
        let (kpi_r, cap_opt) = battery_health_hero_rects(card_r, &cap_lbl);

        let label_y = card_r.top + if compact { 7.0 } else { 9.0 };
        let bar_y = card_r.bottom - if compact { 13.0 } else { 15.0 };

        let label_w = (card_r.right - 13.0 - kpi_r.left).max(0.0);
        if label_w >= 20.0 {
            self.surface.draw_text_themed(
                cfg,
                "BATTERY HEALTH",
                &self.fmt_tiny,
                rect_f(kpi_r.left, label_y, label_w, 14.0),
                (0.64, 0.68, 0.76, 0.90 * a),
            );
        }

        let health_val = health
            .health_pct
            .map(|h| format!("{h}%"))
            .unwrap_or_else(|| "—".to_string());
        if kpi_r.right - kpi_r.left >= 24.0 {
            self.surface.draw_text_themed(
                cfg,
                &health_val,
                &self.fmt_kpi,
                kpi_r,
                (0.97, 0.98, 1.0, 0.98 * a),
            );
        }

        if let Some(cap_r) = cap_opt {
            self.surface.draw_text_themed(
                cfg,
                &cap_lbl,
                &self.fmt_right,
                cap_r,
                (0.76, 0.80, 0.88, 0.90 * a),
            );
        }

        let bar_w = (cw - 26.0).max(0.0);
        let bar_r = rect_f(card_r.left + 13.0, bar_y, bar_w, 5.5);
        self.surface
            .fill_rounded_rect(bar_r, 2.75, (1.0, 1.0, 1.0, 0.10 * a));
        if let Some(hp) = health.health_pct {
            let fill_w = (bar_w * (f32::from(hp.min(100)) / 100.0)).clamp(0.0, bar_w);
            if fill_w > 0.5 {
                self.surface.fill_rounded_rect(
                    rect_f(bar_r.left, bar_r.top, fill_w.max(5.5).min(bar_w), 5.5),
                    2.75,
                    (accent.0, accent.1, accent.2, 0.95 * a),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_battery_spec_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        icon: SpecIconKind,
        label: &str,
        value: &str,
        accent: (f32, f32, f32),
        a: f32,
    ) {
        let cw = card_r.right - card_r.left;
        let ch = card_r.bottom - card_r.top;
        if cw < 24.0 || ch < 24.0 {
            return;
        }
        let compact = ch < 48.0;
        self.draw_glass_plate(card_r, 11.0, a, 0.30);

        let badge_sz = if compact { 22.0 } else { 24.0 };
        if cw < badge_sz + 8.0 {
            return;
        }
        let badge_y = card_r.top + (ch - badge_sz) * 0.5;
        let show_text = (card_r.right - 8.0) - (card_r.left + 9.0 + badge_sz + 8.0) >= 16.0;
        let badge_x = if show_text {
            card_r.left + 9.0
        } else {
            card_r.left + (cw - badge_sz) * 0.5
        };
        let badge = rect_f(badge_x, badge_y, badge_sz, badge_sz);
        self.surface.fill_rounded_rect(
            badge,
            7.0,
            (accent.0, accent.1, accent.2, 0.12 * a),
        );
        self.surface.stroke_rounded_rect(
            badge,
            7.0,
            0.75,
            (accent.0, accent.1, accent.2, 0.24 * a),
        );
        let icx = (badge.left + badge.right) * 0.5;
        let icy = (badge.top + badge.bottom) * 0.5;
        let icol = (
            (accent.0 * 0.85 + 0.15).min(1.0),
            (accent.1 * 0.85 + 0.15).min(1.0),
            (accent.2 * 0.85 + 0.15).min(1.0),
            0.96 * a,
        );
        self.draw_spec_icon(icon, icx, icy, icol);

        if !show_text {
            return;
        }
        let tx = badge.right + 8.0;
        let tw = card_r.right - 8.0 - tx;
        let lbl_y = card_r.top + if compact { 6.0 } else { 9.0 };
        let val_y = card_r.top + if compact { 20.0 } else { 24.0 };
        self.surface.draw_text_themed(
            cfg,
            label,
            &self.fmt_tiny,
            rect_f(tx, lbl_y, tw, 13.5),
            (0.62, 0.66, 0.74, 0.88 * a),
        );
        let val_fmt = if value.chars().count() > 14 {
            &self.fmt_idle_clock
        } else {
            &self.fmt_title
        };
        self.surface.draw_text_themed(
            cfg,
            value,
            val_fmt,
            rect_f(tx, val_y, tw, 18.0),
            (0.96, 0.97, 0.99, 0.98 * a),
        );
    }

    fn draw_battery_history_chart(
        &self,
        cfg: &AppConfig,
        layout: &BatteryLayout,
        health: &BatteryHealth,
        history: Option<&BatteryHistory7d>,
        a: f32,
    ) {
        let card_r = layout.chart_card;
        let cw = (card_r.right - card_r.left).max(0.0);
        let pr = layout.plot_rect;
        let pw = (pr.right - pr.left).max(0.0);
        let ph = (pr.bottom - pr.top).max(0.0);
        self.draw_glass_plate(card_r, 14.0, a, 0.36);

        let points: &[BatteryHistoryPoint] = history.map_or(&[], |h| h.points.as_slice());
        let hovered_idx = nearest_history_point_index(pr, self.mouse_pos, points);
        let title_y = card_r.top + if layout.bt_strip_card.is_some() { 8.0 } else { 10.0 };

        // Top-left chart title
        self.surface.draw_text_themed(
            cfg,
            "Battery levels (last 7 days)",
            &self.fmt_tiny,
            rect_f(card_r.left + 13.0, title_y, (cw - 26.0).clamp(0.0, 210.0), 15.0),
            (0.68, 0.72, 0.80, 0.92 * a),
        );

        // Top-right interactive hover readout or subtle current status
        let right_readout = if let Some(idx) = hovered_idx {
            format_history_hover_readout(&points[idx])
        } else if let Some(last) = points.last() {
            format_history_hover_readout(last)
        } else {
            let state = if health.charging {
                "Charging"
            } else if health.ac_online {
                "Plugged in"
            } else {
                "On battery"
            };
            format!("{}% \u{00B7} Today \u{00B7} {state}", health.percent.min(100))
        };
        let readout_col = if hovered_idx.is_some() {
            (SKY_STROKE_RGB.0, SKY_STROKE_RGB.1, SKY_STROKE_RGB.2, 0.98 * a)
        } else {
            (0.76, 0.80, 0.88, 0.88 * a)
        };
        let readout_w = (cw - 190.0).clamp(0.0, 247.0);
        if readout_w >= 40.0 {
            self.surface.draw_text_themed(
                cfg,
                &right_readout,
                &self.fmt_tiny_right,
                rect_f(card_r.right - 13.0 - readout_w, title_y, readout_w, 15.0),
                readout_col,
            );
        }

        if pw <= 4.0 || ph <= 4.0 {
            return;
        }

        // 7 alternating vertical day bands + bottom day labels
        let col_w = pw / 7.0;
        let fallback_days = ["", "", "", "", "", "", "Today"];
        for (day_idx, &fallback) in fallback_days.iter().enumerate() {
            let bx = pr.left + day_idx as f32 * col_w;
            if day_idx % 2 == 0 {
                self.surface.fill_rounded_rect(
                    rect_f(bx, pr.top, col_w, ph),
                    0.0,
                    (1.0, 1.0, 1.0, 0.025 * a),
                );
            }
            let lbl = history
                .and_then(|h| h.day_labels.get(day_idx))
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback);
            if !lbl.is_empty() {
                self.surface.draw_text_themed(
                    cfg,
                    lbl,
                    &self.fmt_micro,
                    rect_f(bx - 2.0, layout.day_label_y, col_w + 4.0, 14.0),
                    if day_idx == 6 {
                        (0.84, 0.88, 0.95, 0.92 * a)
                    } else {
                        (0.60, 0.64, 0.72, 0.84 * a)
                    },
                );
            }
        }

        // Dashed horizontal gridlines at 100%, 50%, 0% + Y-axis labels
        let y_ticks = [(0.0f32, "100%"), (0.5f32, "50%"), (1.0f32, "0%")];
        for (frac, lbl) in y_ticks {
            let gy = pr.top + ph * frac;
            self.draw_dashed_h_line(pr.left, pr.right, gy, (1.0, 1.0, 1.0, 0.09 * a));
            self.surface.draw_text_themed(
                cfg,
                lbl,
                &self.fmt_tiny_right,
                rect_f(card_r.left + 4.0, gy - 7.0, 28.0, 14.0),
                (0.56, 0.60, 0.68, 0.82 * a),
            );
        }

        let screen_pts = battery_chart_points(pr, points);
        if screen_pts.len() >= 2 {
            self.fill_battery_area_gradient(pr, &screen_pts, a);
            let line_col = (SKY_STROKE_RGB.0, SKY_STROKE_RGB.1, SKY_STROKE_RGB.2, 0.95 * a);
            for seg in screen_pts.windows(2) {
                self.surface
                    .draw_line(seg[0].x, seg[0].y, seg[1].x, seg[1].y, 1.75, line_col);
            }

            if let Some(idx) = hovered_idx {
                let p = screen_pts[idx];
                self.surface
                    .draw_line(p.x, pr.top, p.x, pr.bottom, 1.0, (1.0, 1.0, 1.0, 0.30 * a));
                self.surface.fill_ellipse(
                    p.x,
                    p.y,
                    6.0,
                    6.0,
                    (SKY_FILL_RGB.0, SKY_FILL_RGB.1, SKY_FILL_RGB.2, 0.32 * a),
                );
                self.surface
                    .fill_ellipse(p.x, p.y, 3.0, 3.0, (0.98, 0.99, 1.0, 0.98 * a));
            } else if let Some(&last) = screen_pts.last() {
                self.surface.fill_ellipse(
                    last.x,
                    last.y,
                    5.0,
                    5.0,
                    (SKY_FILL_RGB.0, SKY_FILL_RGB.1, SKY_FILL_RGB.2, 0.26 * a),
                );
                self.surface
                    .fill_ellipse(last.x, last.y, 2.6, 2.6, (0.98, 0.99, 1.0, 0.96 * a));
            }
        } else {
            // 0 or 1 sample: draw clean current-level indicator dot + unobtrusive hint
            let dot = if let Some(&only) = screen_pts.first() {
                only
            } else {
                let yn = (f32::from(health.percent.min(100)) / 100.0).clamp(0.0, 1.0);
                D2D_POINT_2F {
                    x: pr.right - col_w * 0.22,
                    y: pr.bottom - ph * yn,
                }
            };
            self.surface.fill_ellipse(
                dot.x,
                dot.y,
                6.0,
                6.0,
                (SKY_FILL_RGB.0, SKY_FILL_RGB.1, SKY_FILL_RGB.2, 0.30 * a),
            );
            self.surface
                .fill_ellipse(dot.x, dot.y, 3.0, 3.0, (0.98, 0.99, 1.0, 0.98 * a));
            self.surface.draw_text_themed(
                cfg,
                "Collecting 7-day history...",
                &self.fmt_sub_center,
                rect_f(pr.left, pr.top + ph * 0.5 - 9.0, pw, 18.0),
                (0.62, 0.66, 0.74, 0.78 * a),
            );
        }
    }

    fn draw_dashed_h_line(&self, x0: f32, x1: f32, y: f32, col: (f32, f32, f32, f32)) {
        if x1 <= x0 {
            return;
        }
        let dash = 4.0f32;
        let gap = 4.0f32;
        let mut x = x0;
        while x < x1 {
            let end = (x + dash).min(x1);
            self.surface.draw_line(x, y, end, y, 0.8, col);
            x += dash + gap;
        }
    }

    fn fill_battery_area_gradient(&self, plot_rect: D2D_RECT_F, pts: &[D2D_POINT_2F], a: f32) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: pts[0].x,
                    y: plot_rect.bottom,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            for pt in pts {
                sink.AddLine(*pt);
            }
            sink.AddLine(D2D_POINT_2F {
                x: pts[pts.len() - 1].x,
                y: plot_rect.bottom,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_err() {
                return;
            }
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: SKY_FILL_RGB.0,
                        g: SKY_FILL_RGB.1,
                        b: SKY_FILL_RGB.2,
                        a: 0.28 * a,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: SKY_FILL_RGB.0,
                        g: SKY_FILL_RGB.1,
                        b: SKY_FILL_RGB.2,
                        a: 0.02 * a,
                    },
                },
            ];
            let Ok(collection) = self.surface.dc.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            ) else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: plot_rect.left,
                    y: plot_rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: plot_rect.left,
                    y: plot_rect.bottom,
                },
            };
            if let Ok(brush) = self
                .surface
                .dc
                .CreateLinearGradientBrush(&props, None, &collection)
            {
                self.surface.dc.FillGeometry(&geom, &brush, None);
            }
        }
    }

    fn draw_ac_plug_icon(&self, cx: f32, cy: f32, scale: f32, col: (f32, f32, f32, f32)) {
        let s = scale;
        let sw = (1.35 * s).max(1.0);
        // Two vertical prongs
        self.surface
            .draw_line(cx - 2.3 * s, cy - 5.6 * s, cx - 2.3 * s, cy - 2.4 * s, sw, col);
        self.surface
            .draw_line(cx + 2.3 * s, cy - 5.6 * s, cx + 2.3 * s, cy - 2.4 * s, sw, col);
        // Plug head rounded body
        self.surface.stroke_rounded_rect(
            rect_f(cx - 4.4 * s, cy - 2.4 * s, 8.8 * s, 5.2 * s),
            2.2 * s,
            sw,
            col,
        );
        // Cord stem
        self.surface
            .draw_line(cx, cy + 2.8 * s, cx, cy + 6.0 * s, sw, col);
    }

    fn draw_spec_icon(&self, kind: SpecIconKind, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        match kind {
            SpecIconKind::Status => {
                // Crisp plug glyph
                self.draw_ac_plug_icon(cx, cy, 0.88, col);
            }
            SpecIconKind::CurrentCap => {
                // Battery with partial ~60% fill
                let body = rect_f(cx - 5.4, cy - 3.2, 9.6, 6.4);
                self.surface.stroke_rounded_rect(body, 1.5, 1.25, col);
                self.surface
                    .fill_rounded_rect(rect_f(body.right + 0.7, cy - 1.5, 1.3, 3.0), 0.5, col);
                self.surface.fill_rounded_rect(
                    rect_f(body.left + 1.5, body.top + 1.5, 4.4, 3.4),
                    0.7,
                    col,
                );
            }
            SpecIconKind::FullCharge => {
                // Battery with full fill
                let body = rect_f(cx - 5.4, cy - 3.2, 9.6, 6.4);
                self.surface.stroke_rounded_rect(body, 1.5, 1.25, col);
                self.surface
                    .fill_rounded_rect(rect_f(body.right + 0.7, cy - 1.5, 1.3, 3.0), 0.5, col);
                self.surface.fill_rounded_rect(
                    rect_f(body.left + 1.5, body.top + 1.5, 6.6, 3.4),
                    0.7,
                    col,
                );
            }
            SpecIconKind::DesignCap => {
                // Crisp geometric shield outline
                let pts = [
                    (cx, cy - 5.4),
                    (cx + 4.4, cy - 3.6),
                    (cx + 4.0, cy + 1.2),
                    (cx, cy + 5.4),
                    (cx - 4.0, cy + 1.2),
                    (cx - 4.4, cy - 3.6),
                    (cx, cy - 5.4),
                ];
                for seg in pts.windows(2) {
                    self.surface
                        .draw_line(seg[0].0, seg[0].1, seg[1].0, seg[1].1, 1.25, col);
                }
            }
            SpecIconKind::Voltage => {
                // Crisp lightning bolt
                self.surface
                    .draw_line(cx + 1.1, cy - 5.2, cx - 2.3, cy + 0.3, 1.35, col);
                self.surface
                    .draw_line(cx - 2.3, cy + 0.3, cx + 1.4, cy + 0.3, 1.35, col);
                self.surface
                    .draw_line(cx + 1.4, cy + 0.3, cx - 1.1, cy + 5.3, 1.35, col);
            }
            SpecIconKind::PowerRate => {
                // Crisp gauge arc + needle
                self.surface
                    .draw_arc(cx, cy + 1.4, 4.8, 195.0, 150.0, 1.3, col);
                self.surface
                    .draw_line(cx, cy + 1.8, cx + 2.8, cy - 1.8, 1.3, col);
                self.surface.fill_ellipse(cx, cy + 1.8, 1.2, 1.2, col);
            }
            SpecIconKind::Cycles => {
                // Crisp circular cycle arrow
                self.surface
                    .draw_arc(cx, cy, 4.5, -60.0, 290.0, 1.25, col);
                self.surface
                    .draw_line(cx + 1.8, cy - 4.2, cx + 4.5, cy - 3.6, 1.25, col);
                self.surface
                    .draw_line(cx + 4.5, cy - 3.6, cx + 3.6, cy - 1.1, 1.25, col);
            }
            SpecIconKind::Chemistry => {
                // Crisp hexagonal cell outline + core dot
                let r = 4.9f32;
                let mut hex = [(0.0f32, 0.0f32); 7];
                for (i, slot) in hex.iter_mut().enumerate() {
                    let ang = ((i % 6) as f32 * 60.0 - 90.0).to_radians();
                    *slot = (cx + r * ang.cos(), cy + r * ang.sin());
                }
                for seg in hex.windows(2) {
                    self.surface
                        .draw_line(seg[0].0, seg[0].1, seg[1].0, seg[1].1, 1.25, col);
                }
                self.surface.fill_ellipse(cx, cy, 1.4, 1.4, col);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::{
        merge_connected_batteries, CONTENT_TOP_OFFSET, DETAIL_W, ISLAND_HOST_H, ISLAND_HOST_W,
        TOP_MARGIN,
    };

    #[test]
    fn battery_layout_clamps_safely_and_never_overlaps_across_all_modes_and_widths() {
        const { assert!(BATTERY_EXPANDED_H <= 446.0); }
        for has_battery in [true, false] {
            for connected_count in [0usize, 1, 4] {
                for width in [0.0f32, 78.0, 280.2, 308.0, DETAIL_W] {
                    let x0 = (ISLAND_HOST_W as f32 - width) * 0.5;
                    let y0 = TOP_MARGIN;
                    let content_y = y0 + CONTENT_TOP_OFFSET;
                    let pill_bottom = y0 + BATTERY_EXPANDED_H;
                    assert!(pill_bottom <= ISLAND_HOST_H as f32);

                    let l = battery_layout(x0, content_y, width, has_battery, connected_count);
                    for r in [
                        l.empty_card,
                        l.desktop_devices_card,
                        l.level_card,
                        l.health_card,
                        l.chart_card,
                        l.plot_rect,
                    ]
                    .into_iter()
                    .chain(l.bt_strip_card)
                    .chain(l.spec_cards)
                    .chain(l.ring_slots.into_iter().take(l.ring_slot_count))
                    {
                        assert!(r.left.is_finite() && r.right.is_finite());
                        assert!(r.top.is_finite() && r.bottom.is_finite());
                        assert!(
                            r.right >= r.left,
                            "rect inverted horizontally (has_battery={has_battery}, bt={connected_count}, w={width})"
                        );
                        assert!(
                            r.bottom >= r.top,
                            "rect inverted vertically (has_battery={has_battery}, bt={connected_count}, w={width})"
                        );
                    }

                    // Strict vertical containment inside pill
                    assert!(l.empty_card.bottom <= pill_bottom - 6.0);
                    assert!(l.desktop_devices_card.bottom <= pill_bottom - 6.0);
                    assert!(l.chart_card.bottom <= pill_bottom - 6.0);

                    // Expected ring slot count per mode
                    let expected_slots = match (has_battery, connected_count) {
                        (true, 0) | (false, 0) => 0,
                        (true, n) => (1 + n).min(5),
                        (false, n) => n.min(4),
                    };
                    assert_eq!(l.ring_slot_count, expected_slots);
                    assert_eq!(l.bt_strip_card.is_some(), has_battery && connected_count > 0);

                    if width >= 280.2 {
                        assert!(l.level_card.right < l.health_card.left);
                        if let Some(strip) = l.bt_strip_card {
                            assert!(l.level_card.bottom < strip.top);
                            assert!(strip.bottom < l.spec_cards[0].top);
                        } else {
                            assert!(l.level_card.bottom < l.spec_cards[0].top);
                        }
                        for row in 0..2 {
                            for col in 0..3 {
                                let a = l.spec_cards[row * 4 + col];
                                let b = l.spec_cards[row * 4 + col + 1];
                                assert!(a.right < b.left);
                            }
                        }
                        assert!(l.spec_cards[0].bottom < l.spec_cards[4].top);
                        assert!(l.spec_cards[4].bottom < l.chart_card.top);
                        assert!(l.plot_rect.left >= l.chart_card.left);
                        assert!(l.plot_rect.right <= l.chart_card.right);
                        for pair in l.ring_slots[..l.ring_slot_count].windows(2) {
                            assert!(
                                pair[0].right <= pair[1].left + 0.01,
                                "ring slots overlap (has_battery={has_battery}, bt={connected_count}, w={width})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn battery_header_device_pill_clamps_safely_across_narrow_and_detail_widths() {
        let health = BatteryHealth {
            has_battery: true,
            percent: 86,
            ..Default::default()
        };
        let details = BatteryDetails {
            device_name: Some("DELL Primary 4-Cell Battery".to_string()),
            manufacturer: Some("SMP".to_string()),
            chemistry: Some("Li-ion".to_string()),
        };
        let label = battery_header_device_label(&health, Some(&details), 0).expect("device label");

        // Desktop with connected BT peripherals shows "AC Power" pill; desktop with none omits pill
        let desktop = BatteryHealth::default();
        assert_eq!(battery_header_device_label(&desktop, None, 0), None);
        assert_eq!(
            battery_header_device_label(&desktop, None, 2).as_deref(),
            Some("AC Power")
        );

        for width in [0.0f32, 78.0, 180.0, 280.2, 291.0, 308.0, DETAIL_W] {
            let x0 = (ISLAND_HOST_W as f32 - width) * 0.5;
            let y0 = TOP_MARGIN;
            let _layout = battery_layout(x0, y0 + CONTENT_TOP_OFFSET, width, true, 0);
            let pill = battery_header_device_pill_rect(x0, y0, width, &label);
            if width < 292.0 {
                assert!(
                    pill.is_none(),
                    "device pill must be omitted below 292 DIP (width={width})"
                );
            } else {
                let r = pill.expect("device pill should render at >= 292 DIP");
                let w_pill = r.right - r.left;
                assert!((72.0..=210.0).contains(&w_pill));
                assert!(r.left.is_finite() && r.right.is_finite());
                assert!(r.right < x0 + width - 14.0 - 28.0);
            }
        }
    }

    #[test]
    fn battery_chart_geometry_and_hover_selection_handle_empty_single_and_multi_points() {
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let l = battery_layout(x0, TOP_MARGIN + CONTENT_TOP_OFFSET, DETAIL_W, true, 0);
        let pr = l.plot_rect;
        let mid_y = (pr.top + pr.bottom) * 0.5;

        // Empty series: zero points, no hover match
        assert!(battery_chart_points(pr, &[]).is_empty());
        assert_eq!(
            nearest_history_point_index(pr, Some((pr.left + 20.0, mid_y)), &[]),
            None
        );

        // Single point: maps cleanly and matches any hover inside plot_rect
        let single = vec![BatteryHistoryPoint {
            unix_ts: 1_700_000_000,
            x_norm: 0.9,
            percent: 86,
            charging: true,
            ac_online: true,
            label: "Today 2:15 AM".to_string(),
        }];
        let pts1 = battery_chart_points(pr, &single);
        assert_eq!(pts1.len(), 1);
        assert!(pts1[0].x >= pr.left && pts1[0].x <= pr.right);
        assert!(pts1[0].y >= pr.top && pts1[0].y <= pr.bottom);
        assert_eq!(
            nearest_history_point_index(pr, Some((pr.left + 10.0, mid_y)), &single),
            Some(0)
        );
        // Hover outside plot returns None
        assert_eq!(
            nearest_history_point_index(pr, Some((pr.left - 5.0, mid_y)), &single),
            None
        );

        // Multi-point series: selects nearest by x_norm and clamps out-of-range values
        let multi = vec![
            BatteryHistoryPoint {
                unix_ts: 1,
                x_norm: -0.2,
                percent: 120,
                charging: false,
                ac_online: false,
                label: "Mon 9:00 AM".to_string(),
            },
            BatteryHistoryPoint {
                unix_ts: 2,
                x_norm: 0.5,
                percent: 50,
                charging: false,
                ac_online: true,
                label: "Thu 12:00 PM".to_string(),
            },
            BatteryHistoryPoint {
                unix_ts: 3,
                x_norm: 1.3,
                percent: 86,
                charging: true,
                ac_online: true,
                label: "Today 2:15 AM".to_string(),
            },
        ];
        let pts3 = battery_chart_points(pr, &multi);
        assert_eq!(pts3.len(), 3);
        assert!((pts3[0].x - pr.left).abs() < 0.01);
        assert!((pts3[0].y - pr.top).abs() < 0.01);
        assert!((pts3[2].x - pr.right).abs() < 0.01);

        let pw = pr.right - pr.left;
        assert_eq!(
            nearest_history_point_index(pr, Some((pr.left + pw * 0.08, mid_y)), &multi),
            Some(0)
        );
        assert_eq!(
            nearest_history_point_index(pr, Some((pr.left + pw * 0.48, mid_y)), &multi),
            Some(1)
        );
        assert_eq!(
            nearest_history_point_index(pr, Some((pr.left + pw * 0.92, mid_y)), &multi),
            Some(2)
        );

        // Verify all 3 history readout states: On battery, Plugged in, Charging
        assert_eq!(
            format_history_hover_readout(&multi[0]),
            "100% \u{00B7} Mon 9:00 AM \u{00B7} On battery"
        );
        assert_eq!(
            format_history_hover_readout(&multi[1]),
            "50% \u{00B7} Thu 12:00 PM \u{00B7} Plugged in"
        );
        assert_eq!(
            format_history_hover_readout(&multi[2]),
            "86% \u{00B7} Today 2:15 AM \u{00B7} Charging"
        );

        // Zero-width plot rect safely returns None without panicking
        let zero_pr = rect_f(10.0, 10.0, 0.0, 40.0);
        assert_eq!(
            nearest_history_point_index(zero_pr, Some((10.0, 20.0)), &multi),
            None
        );
    }

    #[test]
    fn battery_formatting_helpers_handle_units_ac_states_and_missing_values() {
        assert_eq!(format_wh_from_mwh(48_500), "48.5 Wh");
        assert_eq!(format_wh_opt(Some(56_320)), "56.3 Wh");
        assert_eq!(format_wh_opt(None), "—");
        assert_eq!(format_wh_if_absolute(56_300, false), "56.3 Wh");
        assert_eq!(format_wh_if_absolute(56_300, true), "—");
        assert_eq!(format_wh_if_absolute(0, false), "—");

        assert_eq!(format_volts(Some(11_420)), "11.42 V");
        assert_eq!(format_volts(Some(0)), "—");
        assert_eq!(format_volts(None), "—");

        assert_eq!(
            format_power_rate(Some(18_800)),
            ("Charge rate", "18.8 W".to_string())
        );
        assert_eq!(
            format_power_rate(Some(-12_460)),
            ("Discharge rate", "12.5 W".to_string())
        );
        assert_eq!(
            format_power_rate(Some(0)),
            ("Power rate", "0.0 W".to_string())
        );
        assert_eq!(format_power_rate(None), ("Power rate", "—".to_string()));

        assert_eq!(format_life_remaining(3 * 3600 + 12 * 60), "3h 12m left");
        assert_eq!(format_life_remaining(45), "1m left");

        let desktop = BatteryHealth::default();
        assert_eq!(format_hub_battery_subtitle(&desktop), "AC Power");
        assert_eq!(battery_charging_status_value(&desktop), "AC Power");
        assert_eq!(battery_hero_status_pill(&desktop), "AC Power");

        let charging = BatteryHealth {
            has_battery: true,
            percent: 86,
            ac_online: true,
            charging: true,
            design_capacity_mwh: 56_300,
            full_charge_mwh: 48_500,
            health_pct: Some(86),
            rate_mw: Some(18_800),
            ..Default::default()
        };
        assert_eq!(format_hub_battery_subtitle(&charging), "86% \u{00B7} 18.8W");
        assert_eq!(battery_capacity_summary(&charging), "48.5 / 56.3 Wh");
        assert_eq!(battery_hero_status_pill(&charging), "Charging");
        assert_eq!(battery_charging_status_value(&charging), "Charging");

        let plugged_full = BatteryHealth {
            has_battery: true,
            percent: 100,
            ac_online: true,
            charging: false,
            ..Default::default()
        };
        assert_eq!(battery_hero_status_pill(&plugged_full), "Full");
        assert_eq!(battery_charging_status_value(&plugged_full), "Fully charged");

        let plugged_idle = BatteryHealth {
            has_battery: true,
            percent: 80,
            ac_online: true,
            charging: false,
            ..Default::default()
        };
        assert_eq!(battery_hero_status_pill(&plugged_idle), "Plugged in");
        assert_eq!(
            battery_charging_status_value(&plugged_idle),
            "Plugged in (idle)"
        );

        let discharging = BatteryHealth {
            has_battery: true,
            percent: 62,
            ac_online: false,
            charging: false,
            ..Default::default()
        };
        assert_eq!(battery_hero_status_pill(&discharging), "Discharging");
        assert_eq!(battery_charging_status_value(&discharging), "Discharging");
    }

    #[test]
    fn battery_ring_sweep_clamps_and_device_names_truncate_cleanly() {
        assert!((battery_ring_sweep_deg(0) - 0.0).abs() < 0.001);
        assert!((battery_ring_sweep_deg(50) - 180.0).abs() < 0.001);
        assert!((battery_ring_sweep_deg(100) - 360.0).abs() < 0.001);
        assert!((battery_ring_sweep_deg(145) - 360.0).abs() < 0.001);
        assert!((battery_ring_sweep_deg(u8::MAX) - 360.0).abs() < 0.001);

        assert_eq!(truncate_ring_device_name("MX Master 3S", 12), "MX Master 3S");
        assert_eq!(
            truncate_ring_device_name("Sony WH-1000XM5 Headphones", 12),
            "Sony WH-100\u{2026}"
        );
        assert_eq!(truncate_ring_device_name("   ", 12), "");
    }

    #[test]
    fn connected_batteries_cache_preserves_across_basic_polls_and_refreshes_on_detailed() {
        let mouse = ConnectedBatteryDevice {
            name: "MX Master 3S".to_string(),
            percent: 82,
            kind: BatteryDeviceKind::Mouse,
        };
        let headphones = ConnectedBatteryDevice {
            name: "WH-1000XM5".to_string(),
            percent: 45,
            kind: BatteryDeviceKind::Headphones,
        };

        // Detailed poll populates cache
        let cached = merge_connected_batteries(&[], vec![mouse.clone()], true);
        assert_eq!(cached, vec![mouse.clone()]);

        // Lightweight basic poll sends empty vec; cache MUST be preserved
        let after_basic = merge_connected_batteries(&cached, Vec::new(), false);
        assert_eq!(after_basic, vec![mouse.clone()]);

        // Detailed poll updates cache verbatim when devices change
        let updated = merge_connected_batteries(
            &after_basic,
            vec![mouse.clone(), headphones.clone()],
            true,
        );
        assert_eq!(updated, vec![mouse, headphones]);

        // Detailed poll clears cache verbatim when all peripherals disconnect
        let cleared = merge_connected_batteries(&updated, Vec::new(), true);
        assert!(cleared.is_empty());
    }

    #[test]
    fn hero_card_percentage_and_right_badges_never_overlap_across_narrow_and_detail_widths() {
        let panel_widths = [78.0f32, 148.0, 180.0, 280.2, 308.0, DETAIL_W];
        let direct_card_widths = [78.0f32, 148.0, 156.0, 160.0, 180.0, 220.0, 280.2, 308.0, 312.0];
        let status_labels = ["Full", "Plugged in", "Charging", "3h 12m left"];
        let cap_labels = ["48.5 / 56.3 Wh", "Relative", "—"];

        // Check via full battery_layout across panel widths (both spacious and compact modes)
        for connected_count in [0usize, 2] {
            for &panel_w in &panel_widths {
                let x0 = (ISLAND_HOST_W as f32 - panel_w) * 0.5;
                let l = battery_layout(x0, TOP_MARGIN + CONTENT_TOP_OFFSET, panel_w, true, connected_count);
                let show_ring = l.bt_strip_card.is_none();
                for &lbl in &status_labels {
                    let (_, kpi_r, pill_opt) = battery_level_hero_rects(l.level_card, show_ring, lbl);
                    assert!(kpi_r.left >= l.level_card.left && kpi_r.right <= l.level_card.right);
                    if let Some(pill_r) = pill_opt {
                        assert!(
                            pill_r.left >= kpi_r.right + 6.0,
                            "level KPI overlaps pill at panel_w={panel_w} (kpi.right={}, pill.left={})",
                            kpi_r.right,
                            pill_r.left
                        );
                        assert!(pill_r.right <= l.level_card.right);
                    }
                }
                for &cap in &cap_labels {
                    let (kpi_r, cap_opt) = battery_health_hero_rects(l.health_card, cap);
                    assert!(kpi_r.left >= l.health_card.left && kpi_r.right <= l.health_card.right);
                    if let Some(cap_r) = cap_opt {
                        assert!(
                            cap_r.left >= kpi_r.right + 6.0,
                            "health KPI overlaps capacity at panel_w={panel_w} (kpi.right={}, cap.left={})",
                            kpi_r.right,
                            cap_r.left
                        );
                        assert!(cap_r.right <= l.health_card.right);
                    }
                }
            }
        }

        // Also check direct card widths (specifically catching 148 DIP card width!)
        for card_h in [72.0f32, 80.0] {
            for show_ring in [false, true] {
                for &cw in &direct_card_widths {
                    let card_r = rect_f(20.0, 60.0, cw, card_h);
                    for &lbl in &status_labels {
                        let (_, kpi_r, pill_opt) = battery_level_hero_rects(card_r, show_ring, lbl);
                        assert!(kpi_r.left >= card_r.left && kpi_r.right <= card_r.right);
                        if let Some(pill_r) = pill_opt {
                            assert!(
                                pill_r.left >= kpi_r.right + 6.0,
                                "level KPI overlaps pill at card_w={cw}, show_ring={show_ring} (kpi.right={}, pill.left={})",
                                kpi_r.right,
                                pill_r.left
                            );
                            assert!(pill_r.right <= card_r.right);
                        }
                    }
                    for &cap in &cap_labels {
                        let (kpi_r, cap_opt) = battery_health_hero_rects(card_r, cap);
                        assert!(kpi_r.left >= card_r.left && kpi_r.right <= card_r.right);
                        if let Some(cap_r) = cap_opt {
                            assert!(
                                cap_r.left >= kpi_r.right + 6.0,
                                "health KPI overlaps capacity at card_w={cw} (kpi.right={}, cap.left={})",
                                kpi_r.right,
                                cap_r.left
                            );
                            assert!(cap_r.right <= card_r.right);
                        }
                    }
                }
            }
        }
    }
}
