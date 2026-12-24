use super::{
    DynamicIslandView, HitBox, HitTarget, IslandAction, DETAIL_HEADER_H, DETAIL_HEADER_TOP,
};
use crate::config::AppConfig;
use crate::gfx::dcomp::{point_in_rect, rect_f, GlassButtonStyle};
use crate::sys::power::BatteryHealth;
use crate::sys::stats::SystemSnapshot;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
    D2D1_COLOR_SPACE_SRGB, D2D1_EXTEND_MODE_CLAMP, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
};

pub(super) const STATS_EXPANDED_H: f32 = 436.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatsMetric {
    #[default]
    Cpu,
    Memory,
    Network,
    Disk,
}

impl StatsMetric {
    pub const ALL: [Self; 4] = [Self::Cpu, Self::Memory, Self::Network, Self::Disk];

    pub fn history_title(self) -> &'static str {
        match self {
            Self::Cpu => "CPU HISTORY",
            Self::Memory => "MEMORY HISTORY",
            Self::Network => "NETWORK HISTORY",
            Self::Disk => "DISK HISTORY",
        }
    }

    pub fn accent_rgb(self, disk_used_pct: u8) -> (f32, f32, f32) {
        match self {
            Self::Cpu => (46.0 / 255.0, 144.0 / 255.0, 250.0 / 255.0), // #2E90FA
            Self::Memory => (34.0 / 255.0, 197.0 / 255.0, 94.0 / 255.0), // #22C55E
            Self::Network => (245.0 / 255.0, 158.0 / 255.0, 11.0 / 255.0), // #F59E0B
            Self::Disk if disk_used_pct >= 85 => (244.0 / 255.0, 63.0 / 255.0, 94.0 / 255.0), // #F43F5E
            Self::Disk => (148.0 / 255.0, 194.0 / 255.0, 248.0 / 255.0),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct StatsBentoLayout {
    pub top_cards: [D2D_RECT_F; 4],
    pub history_card: D2D_RECT_F,
    pub plot_rect: D2D_RECT_F,
    pub battery_card: D2D_RECT_F,
    pub system_card: D2D_RECT_F,
    pub peak_card: D2D_RECT_F,
    pub energy_card: D2D_RECT_F,
}

pub(super) fn stats_header_monitor_button_rect(x0: f32, y0: f32, w: f32) -> D2D_RECT_F {
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    let settings_left = x0 + w - 14.0 - btn_sz;
    rect_f(settings_left - 6.0 - btn_sz, cy, btn_sz, btn_sz)
}

pub(super) fn stats_bento_layout(x0: f32, content_y: f32, w: f32) -> StatsBentoLayout {
    let pad = 14.0;
    let gap = 8.0;
    let inner_x = x0 + pad;
    let inner_w = (w - pad * 2.0).max(200.0);

    // Top row: 4 equal clickable metric cards
    let top_y = content_y + 4.0;
    let top_h = 84.0;
    let card_w = (inner_w - gap * 3.0) / 4.0;
    let top_cards = [
        rect_f(inner_x, top_y, card_w, top_h),
        rect_f(inner_x + (card_w + gap), top_y, card_w, top_h),
        rect_f(inner_x + (card_w + gap) * 2.0, top_y, card_w, top_h),
        rect_f(inner_x + (card_w + gap) * 3.0, top_y, card_w, top_h),
    ];

    // Middle row: Left (~64%) History card, Right (~36%) Battery + System stacked
    let mid_y = top_y + top_h + gap;
    let mid_h = 142.0;
    let hist_w = ((inner_w - gap) * 0.64).round();
    let right_w = (inner_w - gap - hist_w).max(120.0);
    let history_card = rect_f(inner_x, mid_y, hist_w, mid_h);
    let plot_rect = rect_f(
        history_card.left + 12.0,
        history_card.top + 32.0,
        (history_card.right - history_card.left - 24.0).max(60.0),
        (history_card.bottom - history_card.top - 44.0).max(40.0),
    );

    let bat_h = 76.0;
    let sys_h = (mid_h - bat_h - gap).max(48.0);
    let battery_card = rect_f(history_card.right + gap, mid_y, right_w, bat_h);
    let system_card = rect_f(history_card.right + gap, battery_card.bottom + gap, right_w, sys_h);

    // Bottom row: 2 equal cards (Peak Hours + Energy & Top Apps)
    let bot_y = mid_y + mid_h + gap;
    let bot_h = 132.0;
    let half_w = (inner_w - gap) * 0.5;
    let peak_card = rect_f(inner_x, bot_y, half_w, bot_h);
    let energy_card = rect_f(peak_card.right + gap, bot_y, half_w, bot_h);

    StatsBentoLayout {
        top_cards,
        history_card,
        plot_rect,
        battery_card,
        system_card,
        peak_card,
        energy_card,
    }
}

pub(super) fn format_rate_bps(bps: u64) -> String {
    if bps >= 1_000_000_000 {
        format!("{:.1} GB/s", bps as f64 / 1_000_000_000.0)
    } else if bps >= 1_000_000 {
        format!("{:.1} MB/s", bps as f64 / 1_000_000.0)
    } else if bps >= 1_000 {
        format!("{:.0} KB/s", bps as f64 / 1_000.0)
    } else {
        format!("{bps} B/s")
    }
}

pub(super) fn history_series_for_metric(
    stats: &SystemSnapshot,
    metric: StatsMetric,
) -> (&[u32], u32) {
    match metric {
        StatsMetric::Cpu => (&stats.cpu_history, 100),
        StatsMetric::Memory => (&stats.ram_history, 100),
        StatsMetric::Network => {
            let max_v = stats
                .net_history_kbps
                .iter()
                .copied()
                .max()
                .unwrap_or(0)
                .max(100);
            (&stats.net_history_kbps, max_v)
        }
        StatsMetric::Disk => (&stats.disk_history, 100),
    }
}

pub(super) fn format_metric_sample(
    metric: StatsMetric,
    sample: u32,
    stats: &SystemSnapshot,
) -> String {
    match metric {
        StatsMetric::Cpu => format!("{sample}%"),
        StatsMetric::Memory => {
            if stats.ram_total_gb > 0.1 {
                let gb = (sample as f32 / 100.0) * stats.ram_total_gb;
                format!("{sample}% · {gb:.1} GB")
            } else {
                format!("{sample}%")
            }
        }
        StatsMetric::Network => format_rate_bps(u64::from(sample).saturating_mul(1000)),
        StatsMetric::Disk => format!("{sample}% used"),
    }
}

pub(super) fn system_load_badge(cpu_pct: u32) -> (&'static str, (f32, f32, f32)) {
    if cpu_pct < 45 {
        ("Cool", (0.133, 0.773, 0.369))
    } else if cpu_pct < 80 {
        ("Warm", (0.961, 0.620, 0.043))
    } else {
        ("High", (0.957, 0.247, 0.369))
    }
}

pub(super) fn battery_subtitle(battery: &BatteryHealth) -> String {
    if !battery.has_battery {
        return "Desktop · AC Power".to_string();
    }
    match (battery.health_pct, battery.cycle_count) {
        (Some(h), Some(c)) => format!("Health {h}% · {c} cycles"),
        (Some(h), None) => format!("Health {h}%"),
        (None, Some(c)) => format!("{c} cycles"),
        (None, None) => {
            if battery.charging {
                "Charging on AC".to_string()
            } else if battery.ac_online {
                "Plugged in · Full".to_string()
            } else {
                "Running on battery".to_string()
            }
        }
    }
}

pub(super) fn format_uptime_short(uptime_text: &str) -> String {
    let stripped = uptime_text
        .strip_prefix("Up ")
        .or_else(|| uptime_text.strip_prefix("up "))
        .unwrap_or(uptime_text)
        .trim();
    if stripped.is_empty() {
        "—".to_string()
    } else {
        stripped.to_string()
    }
}

pub(super) fn hovered_sample_index(
    plot_rect: D2D_RECT_F,
    mouse_pos: Option<(f32, f32)>,
    sample_count: usize,
) -> Option<usize> {
    if sample_count < 2 {
        return None;
    }
    let (mx, my) = mouse_pos?;
    if !point_in_rect(mx, my, plot_rect) {
        return None;
    }
    let pw = (plot_rect.right - plot_rect.left).max(1.0);
    let frac = ((mx - plot_rect.left) / pw).clamp(0.0, 1.0);
    let idx = (frac * (sample_count - 1) as f32).round() as usize;
    Some(idx.min(sample_count - 1))
}

impl DynamicIslandView {
    pub(super) fn draw_stats_header_right(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let mon_r = stats_header_monitor_button_rect(x0, y0, w);
        let hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, mon_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            mon_r,
            14.0,
            GlassButtonStyle::DarkGlass,
            if hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let cx = (mon_r.left + mon_r.right) * 0.5;
        let cy = (mon_r.top + mon_r.bottom) * 0.5;
        let col = if hov {
            (0.98, 0.99, 1.0, a)
        } else {
            (0.86, 0.89, 0.94, 0.90 * a)
        };
        // Icon-only external-window / full System Monitor glyph
        self.surface
            .stroke_rounded_rect(rect_f(cx - 5.5, cy - 4.5, 9.5, 9.0), 1.8, 1.25, col);
        self.surface
            .draw_line(cx + 0.8, cy - 0.8, cx + 5.5, cy - 5.5, 1.35, col);
        self.surface
            .draw_line(cx + 2.2, cy - 5.5, cx + 5.5, cy - 5.5, 1.35, col);
        self.surface
            .draw_line(cx + 5.5, cy - 5.5, cx + 5.5, cy - 2.2, 1.35, col);

        self.hits.push(HitBox {
            rect: mon_r,
            target: HitTarget::External(IslandAction::OpenSystemMonitor),
        });
    }

    pub(super) fn draw_stats_pulse_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        let pts = [
            (cx - 6.8 * s, cy + 0.6 * s),
            (cx - 3.6 * s, cy + 0.6 * s),
            (cx - 1.8 * s, cy - 4.8 * s),
            (cx + 1.2 * s, cy + 4.8 * s),
            (cx + 3.4 * s, cy - 1.2 * s),
            (cx + 6.8 * s, cy - 1.2 * s),
        ];
        for seg in pts.windows(2) {
            self.surface
                .draw_line(seg[0].0, seg[0].1, seg[1].0, seg[1].1, 1.45, col);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_expanded_stats(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        stats: &SystemSnapshot,
        battery: &BatteryHealth,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let layout = stats_bento_layout(x0, content_y, w);
        let selected = self.stats_selected_metric;

        // 1. Top Row: 4 clickable Bento Metric Cards
        for (i, &metric) in StatsMetric::ALL.iter().enumerate() {
            let card_r = layout.top_cards[i];
            let active = metric == selected;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, card_r));
            let accent = metric.accent_rgb(stats.disk_used_pct);

            // Subtle raised glass well — semantic rim on active, zero one-sided accent bar
            let base_fill = if active {
                (
                    24.0 / 255.0 + accent.0 * 0.08,
                    26.0 / 255.0 + accent.1 * 0.08,
                    34.0 / 255.0 + accent.2 * 0.08,
                    if cfg.is_liquid_glass() { 0.44 } else { 0.72 } * a,
                )
            } else {
                (
                    22.0 / 255.0,
                    23.0 / 255.0,
                    28.0 / 255.0,
                    if hov { 0.56 } else { 0.42 } * a,
                )
            };
            self.surface.fill_rounded_rect(card_r, 13.0, base_fill);
            let rim = if active {
                (accent.0, accent.1, accent.2, 0.52 * a)
            } else if hov {
                (1.0, 1.0, 1.0, 0.16 * a)
            } else {
                (1.0, 1.0, 1.0, 0.08 * a)
            };
            self.surface.stroke_rounded_rect(card_r, 13.0, 1.0, rim);
            if active {
                self.surface.draw_line(
                    card_r.left + 12.0,
                    card_r.top + 0.9,
                    card_r.right - 12.0,
                    card_r.top + 0.9,
                    0.9,
                    (1.0, 1.0, 1.0, 0.22 * a),
                );
            }

            let cw = card_r.right - card_r.left;
            match metric {
                StatsMetric::Cpu => {
                    self.surface.draw_text_themed(
                        cfg,
                        "CPU",
                        &self.fmt_tiny,
                        rect_f(card_r.left + 11.0, card_r.top + 9.0, 72.0, 14.0),
                        (0.64, 0.68, 0.76, 0.90 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &format!("{}%", stats.cpu_pct),
                        &self.fmt_kpi,
                        rect_f(card_r.left + 11.0, card_r.top + 27.0, 84.0, 28.0),
                        (0.97, 0.98, 1.0, 0.98 * a),
                    );
                    let cores = stats.cpu_cores.max(1);
                    self.surface.draw_text_themed(
                        cfg,
                        &format!("{cores} cores"),
                        &self.fmt_tiny,
                        rect_f(card_r.left + 11.0, card_r.bottom - 20.0, 88.0, 14.0),
                        (0.62, 0.66, 0.74, 0.86 * a),
                    );
                    let rcx = card_r.right - 27.0;
                    let rcy = card_r.top + 43.0;
                    let frac = (stats.cpu_pct.min(100) as f32) / 100.0;
                    self.surface
                        .stroke_ellipse(rcx, rcy, 17.5, 17.5, 3.2, (1.0, 1.0, 1.0, 0.11 * a));
                    if frac > 0.005 {
                        self.surface.draw_arc(
                            rcx,
                            rcy,
                            17.5,
                            -90.0,
                            360.0 * frac,
                            3.2,
                            (accent.0, accent.1, accent.2, 0.96 * a),
                        );
                    }
                }
                StatsMetric::Memory => {
                    self.surface.draw_text_themed(
                        cfg,
                        "MEMORY",
                        &self.fmt_tiny,
                        rect_f(card_r.left + 11.0, card_r.top + 9.0, 80.0, 14.0),
                        (0.64, 0.68, 0.76, 0.90 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &format!("{:.1} GB", stats.ram_used_gb),
                        &self.fmt_title_lg,
                        rect_f(card_r.left + 11.0, card_r.top + 30.0, 92.0, 24.0),
                        (0.97, 0.98, 1.0, 0.98 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &format!("of {:.0} GB", stats.ram_total_gb),
                        &self.fmt_tiny,
                        rect_f(card_r.left + 11.0, card_r.bottom - 20.0, 90.0, 14.0),
                        (0.62, 0.66, 0.74, 0.86 * a),
                    );
                    let rcx = card_r.right - 27.0;
                    let rcy = card_r.top + 43.0;
                    let frac = (stats.ram_pct.min(100) as f32) / 100.0;
                    self.surface
                        .stroke_ellipse(rcx, rcy, 17.5, 17.5, 3.2, (1.0, 1.0, 1.0, 0.11 * a));
                    if frac > 0.005 {
                        self.surface.draw_arc(
                            rcx,
                            rcy,
                            17.5,
                            -90.0,
                            360.0 * frac,
                            3.2,
                            (accent.0, accent.1, accent.2, 0.96 * a),
                        );
                    }
                }
                StatsMetric::Network => {
                    self.surface.draw_text_themed(
                        cfg,
                        "NETWORK",
                        &self.fmt_tiny,
                        rect_f(card_r.left + 11.0, card_r.top + 9.0, cw - 22.0, 14.0),
                        (0.64, 0.68, 0.76, 0.90 * a),
                    );
                    let down_y = card_r.top + 31.0;
                    let up_y = card_r.top + 54.0;
                    // Down arrow glyph
                    let ax = card_r.left + 15.0;
                    let down_col = (accent.0, accent.1, accent.2, 0.96 * a);
                    self.surface
                        .draw_line(ax, down_y + 3.0, ax, down_y + 12.0, 1.5, down_col);
                    self.surface
                        .draw_line(ax - 3.0, down_y + 9.0, ax, down_y + 12.2, 1.5, down_col);
                    self.surface
                        .draw_line(ax + 3.0, down_y + 9.0, ax, down_y + 12.2, 1.5, down_col);
                    self.surface.draw_text_themed(
                        cfg,
                        &format_rate_bps(stats.net_down_bps),
                        &self.fmt_title,
                        rect_f(card_r.left + 25.0, down_y - 1.0, cw - 34.0, 18.0),
                        (0.97, 0.98, 1.0, 0.96 * a),
                    );

                    // Up arrow glyph
                    let up_col = (0.76, 0.82, 0.92, 0.90 * a);
                    self.surface
                        .draw_line(ax, up_y + 3.0, ax, up_y + 12.0, 1.5, up_col);
                    self.surface
                        .draw_line(ax - 3.0, up_y + 6.0, ax, up_y + 2.8, 1.5, up_col);
                    self.surface
                        .draw_line(ax + 3.0, up_y + 6.0, ax, up_y + 2.8, 1.5, up_col);
                    self.surface.draw_text_themed(
                        cfg,
                        &format_rate_bps(stats.net_up_bps),
                        &self.fmt_sub,
                        rect_f(card_r.left + 25.0, up_y, cw - 34.0, 16.0),
                        (0.80, 0.84, 0.92, 0.90 * a),
                    );
                }
                StatsMetric::Disk => {
                    self.surface.draw_text_themed(
                        cfg,
                        "DISK",
                        &self.fmt_tiny,
                        rect_f(card_r.left + 11.0, card_r.top + 9.0, 60.0, 14.0),
                        (0.64, 0.68, 0.76, 0.90 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &format!("{}%", stats.disk_used_pct),
                        &self.fmt_tiny_right,
                        rect_f(card_r.right - 46.0, card_r.top + 9.0, 35.0, 14.0),
                        (accent.0, accent.1, accent.2, 0.95 * a),
                    );
                    let free_lbl = if stats.disk_total_gb > 0.1 {
                        format!("{:.0} GB", stats.disk_free_gb)
                    } else {
                        "—".to_string()
                    };
                    self.surface.draw_text_themed(
                        cfg,
                        &free_lbl,
                        &self.fmt_title_lg,
                        rect_f(card_r.left + 11.0, card_r.top + 28.0, cw - 22.0, 22.0),
                        (0.97, 0.98, 1.0, 0.98 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        "free",
                        &self.fmt_tiny,
                        rect_f(card_r.left + 11.0, card_r.top + 49.0, 56.0, 14.0),
                        (0.62, 0.66, 0.74, 0.86 * a),
                    );
                    let bar_r = rect_f(card_r.left + 11.0, card_r.bottom - 14.0, cw - 22.0, 4.0);
                    self.surface
                        .fill_rounded_rect(bar_r, 2.0, (1.0, 1.0, 1.0, 0.12 * a));
                    let fill_w =
                        ((cw - 22.0) * (f32::from(stats.disk_used_pct.min(100)) / 100.0)).max(3.0);
                    self.surface.fill_rounded_rect(
                        rect_f(bar_r.left, bar_r.top, fill_w, 4.0),
                        2.0,
                        (accent.0, accent.1, accent.2, 0.96 * a),
                    );
                }
            }

            self.hits.push(HitBox {
                rect: card_r,
                target: HitTarget::SelectStatsMetric(metric),
            });
        }

        // 2. Middle Left: Interactive History Card
        self.draw_stats_history_card(cfg, &layout, stats, selected, a);

        // 3. Middle Right: Battery + System Cards
        self.draw_stats_battery_card(cfg, layout.battery_card, battery, a);
        self.draw_stats_system_card(cfg, layout.system_card, stats, a);

        // 4. Bottom Row: Peak Hours Heatmap + Energy / Top Apps
        self.draw_stats_peak_hours_card(cfg, layout.peak_card, stats, a);
        self.draw_stats_energy_card(cfg, layout.energy_card, stats, battery, a);
    }

    fn draw_stats_history_card(
        &self,
        cfg: &AppConfig,
        layout: &StatsBentoLayout,
        stats: &SystemSnapshot,
        metric: StatsMetric,
        a: f32,
    ) {
        let card_r = layout.history_card;
        self.draw_glass_plate(card_r, 14.0, a, 0.36);

        let accent = metric.accent_rgb(stats.disk_used_pct);
        let (series, max_val) = history_series_for_metric(stats, metric);
        let hovered_idx = hovered_sample_index(layout.plot_rect, self.mouse_pos, series.len());

        self.surface.draw_text_themed(
            cfg,
            metric.history_title(),
            &self.fmt_tiny,
            rect_f(card_r.left + 12.0, card_r.top + 10.0, 160.0, 15.0),
            (0.66, 0.70, 0.78, 0.90 * a),
        );

        let readout_val = hovered_idx
            .and_then(|idx| series.get(idx).copied())
            .or_else(|| series.last().copied())
            .unwrap_or(0);
        let readout = format_metric_sample(metric, readout_val, stats);
        self.surface.draw_text_themed(
            cfg,
            &readout,
            &self.fmt_right,
            rect_f(card_r.right - 148.0, card_r.top + 9.0, 136.0, 16.0),
            (accent.0, accent.1, accent.2, 0.98 * a),
        );

        let pr = layout.plot_rect;
        let pw = (pr.right - pr.left).max(1.0);
        let ph = (pr.bottom - pr.top).max(1.0);

        // Subtle horizontal baseline grid lines (25%, 50%, 75%, 100%)
        for step in 0..=3 {
            let gy = pr.top + ph * (step as f32 / 3.0);
            self.surface
                .draw_line(pr.left, gy, pr.right, gy, 0.75, (1.0, 1.0, 1.0, 0.06 * a));
        }

        if series.len() < 2 {
            self.surface.draw_text_themed(
                cfg,
                "Collecting live telemetry...",
                &self.fmt_sub_center,
                rect_f(pr.left, pr.top + ph * 0.5 - 10.0, pw, 20.0),
                (0.64, 0.68, 0.76, 0.80 * a),
            );
            return;
        }

        let denom = max_val.max(1) as f32;
        let count = series.len();
        let pts: Vec<D2D_POINT_2F> = series
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let x = pr.left + pw * (i as f32 / (count - 1) as f32);
                let norm = (v as f32 / denom).clamp(0.0, 1.0);
                let y = pr.bottom - ph * norm;
                D2D_POINT_2F { x, y }
            })
            .collect();

        // Gradient fill polygon under curve
        self.fill_area_under_curve(pr, &pts, accent, a);

        // Crisp curve polyline
        let line_col = (accent.0, accent.1, accent.2, 0.96 * a);
        for seg in pts.windows(2) {
            self.surface
                .draw_line(seg[0].x, seg[0].y, seg[1].x, seg[1].y, 1.85, line_col);
        }

        // Interactive hover hairline + dot (or live tail dot when not hovered)
        let focus_idx = hovered_idx.unwrap_or(count - 1);
        let p = pts[focus_idx];
        if hovered_idx.is_some() {
            self.surface
                .draw_line(p.x, pr.top, p.x, pr.bottom, 1.0, (1.0, 1.0, 1.0, 0.28 * a));
        }
        self.surface
            .fill_ellipse(p.x, p.y, 5.2, 5.2, (accent.0, accent.1, accent.2, 0.28 * a));
        self.surface
            .fill_ellipse(p.x, p.y, 2.8, 2.8, (0.98, 0.99, 1.0, 0.98 * a));
    }

    fn fill_area_under_curve(
        &self,
        plot_rect: D2D_RECT_F,
        pts: &[D2D_POINT_2F],
        accent: (f32, f32, f32),
        a: f32,
    ) {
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
                        r: accent.0,
                        g: accent.1,
                        b: accent.2,
                        a: 0.30 * a,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: accent.0,
                        g: accent.1,
                        b: accent.2,
                        a: 0.0,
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

    fn draw_stats_battery_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        battery: &BatteryHealth,
        a: f32,
    ) {
        self.draw_glass_plate(card_r, 14.0, a, 0.36);
        let cw = card_r.right - card_r.left;
        let label = if battery.has_battery {
            "BATTERY"
        } else {
            "POWER"
        };
        self.surface.draw_text_themed(
            cfg,
            label,
            &self.fmt_tiny,
            rect_f(card_r.left + 12.0, card_r.top + 9.0, 80.0, 14.0),
            (0.64, 0.68, 0.76, 0.90 * a),
        );

        let charge_col = if !battery.has_battery {
            (0.133, 0.773, 0.369, 0.90 * a)
        } else if battery.percent <= 15 && !battery.charging {
            (0.957, 0.247, 0.369, 0.96 * a)
        } else if battery.percent <= 25 && !battery.charging {
            (0.961, 0.620, 0.043, 0.96 * a)
        } else {
            (0.133, 0.773, 0.369, 0.96 * a)
        };

        if battery.has_battery {
            self.surface.draw_text_themed(
                cfg,
                &format!("{}%", battery.percent),
                &self.fmt_kpi_right,
                rect_f(card_r.right - 88.0, card_r.top + 6.0, 76.0, 26.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
            if battery.charging {
                self.draw_bolt_icon(card_r.left + 68.0, card_r.top + 15.5, 0.75, charge_col);
            }
        } else {
            self.surface.draw_text_themed(
                cfg,
                "AC",
                &self.fmt_right,
                rect_f(card_r.right - 54.0, card_r.top + 9.0, 42.0, 16.0),
                charge_col,
            );
        }

        let sub = battery_subtitle(battery);
        self.surface.draw_text_themed(
            cfg,
            &sub,
            &self.fmt_sub,
            rect_f(card_r.left + 12.0, card_r.top + 34.0, cw - 24.0, 16.0),
            (0.76, 0.80, 0.88, 0.88 * a),
        );

        let bar_r = rect_f(card_r.left + 12.0, card_r.bottom - 14.0, cw - 24.0, 4.5);
        self.surface
            .fill_rounded_rect(bar_r, 2.25, (1.0, 1.0, 1.0, 0.12 * a));
        let frac = if battery.has_battery {
            (f32::from(battery.percent.min(100)) / 100.0).clamp(0.03, 1.0)
        } else {
            1.0
        };
        self.surface.fill_rounded_rect(
            rect_f(bar_r.left, bar_r.top, (cw - 24.0) * frac, 4.5),
            2.25,
            charge_col,
        );
    }

    fn draw_stats_system_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        stats: &SystemSnapshot,
        a: f32,
    ) {
        self.draw_glass_plate(card_r, 14.0, a, 0.36);
        self.surface.draw_text_themed(
            cfg,
            "SYSTEM",
            &self.fmt_tiny,
            rect_f(card_r.left + 12.0, card_r.top + 9.0, 80.0, 14.0),
            (0.64, 0.68, 0.76, 0.90 * a),
        );

        let up_str = format!("{} up", format_uptime_short(&stats.uptime_text));
        self.surface.draw_text_themed(
            cfg,
            &up_str,
            &self.fmt_title,
            rect_f(card_r.left + 12.0, card_r.top + 28.0, 132.0, 20.0),
            (0.96, 0.97, 0.99, 0.96 * a),
        );

        let (badge_lbl, badge_rgb) = system_load_badge(stats.cpu_pct);
        let pill_r = rect_f(card_r.right - 64.0, card_r.top + 18.0, 52.0, 22.0);
        self.surface.fill_rounded_rect(
            pill_r,
            11.0,
            (badge_rgb.0, badge_rgb.1, badge_rgb.2, 0.18 * a),
        );
        self.surface.stroke_rounded_rect(
            pill_r,
            11.0,
            0.85,
            (badge_rgb.0, badge_rgb.1, badge_rgb.2, 0.45 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            badge_lbl,
            &self.fmt_tiny_center,
            pill_r,
            (
                (badge_rgb.0 + 0.18).min(1.0),
                (badge_rgb.1 + 0.14).min(1.0),
                (badge_rgb.2 + 0.14).min(1.0),
                0.98 * a,
            ),
        );
    }

    fn draw_stats_peak_hours_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        stats: &SystemSnapshot,
        a: f32,
    ) {
        self.draw_glass_plate(card_r, 14.0, a, 0.36);
        let cw = card_r.right - card_r.left;
        let peak = &stats.peak_hours;

        self.surface.draw_text_themed(
            cfg,
            "PEAK HOURS",
            &self.fmt_tiny,
            rect_f(card_r.left + 12.0, card_r.top + 9.0, 96.0, 14.0),
            (0.64, 0.68, 0.76, 0.90 * a),
        );
        let peak_lbl = if peak.peak_window_label.trim().is_empty() {
            "Collecting..."
        } else {
            peak.peak_window_label.as_str()
        };
        self.surface.draw_text_themed(
            cfg,
            peak_lbl,
            &self.fmt_tiny_right,
            rect_f(card_r.right - 144.0, card_r.top + 9.0, 132.0, 14.0),
            (0.96, 0.72, 0.24, 0.94 * a),
        );

        // 7-day x 6-slot amber intensity heatmap
        let grid_x = card_r.left + 12.0;
        let grid_y = card_r.top + 29.0;
        let grid_w = (cw - 24.0).max(120.0);
        let grid_h = 64.0;
        let col_gap = 4.0;
        let row_gap = 2.5;
        let cell_w = (grid_w - col_gap * 6.0) / 7.0;
        let cell_h = (grid_h - row_gap * 5.0) / 6.0;

        for day_idx in 0..7 {
            let cx = grid_x + day_idx as f32 * (cell_w + col_gap);
            for slot_idx in 0..6 {
                let cy = grid_y + slot_idx as f32 * (cell_h + row_gap);
                let val = peak.slots[day_idx][slot_idx].clamp(0.0, 100.0);
                let intensity = (val / 100.0).clamp(0.0, 1.0);
                let cell_col = if val <= 0.5 {
                    (1.0, 1.0, 1.0, 0.06 * a)
                } else {
                    (
                        0.961,
                        0.620,
                        0.043,
                        (0.14 + 0.78 * intensity) * a,
                    )
                };
                self.surface
                    .fill_rounded_rect(rect_f(cx, cy, cell_w, cell_h), 2.5, cell_col);
            }
            let day_lbl = peak
                .day_labels
                .get(day_idx)
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][day_idx]);
            self.surface.draw_text_themed(
                cfg,
                day_lbl,
                &self.fmt_micro,
                rect_f(cx - 2.0, grid_y + grid_h + 4.0, cell_w + 4.0, 13.0),
                (0.62, 0.66, 0.74, 0.84 * a),
            );
        }

        let footer_left = "Highest load";
        let footer_right = format!("Avg {:.0}% this week", peak.avg_load_pct.clamp(0.0, 100.0));
        self.surface.draw_text_themed(
            cfg,
            footer_left,
            &self.fmt_tiny,
            rect_f(card_r.left + 12.0, card_r.bottom - 18.0, 100.0, 14.0),
            (0.58, 0.62, 0.70, 0.82 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            &footer_right,
            &self.fmt_tiny_right,
            rect_f(card_r.right - 140.0, card_r.bottom - 18.0, 128.0, 14.0),
            (0.74, 0.78, 0.86, 0.88 * a),
        );
    }

    fn draw_bolt_icon(&self, cx: f32, cy: f32, scale: f32, col: (f32, f32, f32, f32)) {
        let s = scale;
        self.surface
            .draw_line(cx + 1.4 * s, cy - 5.5 * s, cx - 2.4 * s, cy + 0.4 * s, 1.5, col);
        self.surface
            .draw_line(cx - 2.4 * s, cy + 0.4 * s, cx + 1.6 * s, cy + 0.4 * s, 1.5, col);
        self.surface
            .draw_line(cx + 1.6 * s, cy + 0.4 * s, cx - 1.4 * s, cy + 5.8 * s, 1.5, col);
    }

    fn draw_stats_energy_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        stats: &SystemSnapshot,
        battery: &BatteryHealth,
        a: f32,
    ) {
        self.draw_glass_plate(card_r, 14.0, a, 0.36);
        let cw = card_r.right - card_r.left;
        let amber = (0.961, 0.620, 0.043, 0.96 * a);

        self.draw_bolt_icon(card_r.left + 17.0, card_r.top + 16.0, 0.88, amber);
        self.surface.draw_text_themed(
            cfg,
            "ENERGY & LOAD",
            &self.fmt_tiny,
            rect_f(card_r.left + 26.0, card_r.top + 9.0, 112.0, 14.0),
            (0.64, 0.68, 0.76, 0.90 * a),
        );

        if let Some(rate_mw) = battery.rate_mw {
            let watts = rate_mw.unsigned_abs() as f32 / 1000.0;
            let state_lbl = if rate_mw < 0 {
                "On battery"
            } else if rate_mw > 0 {
                "Charging"
            } else {
                "Idle"
            };
            self.surface.draw_text_themed(
                cfg,
                &format!("{watts:.2} W · {state_lbl}"),
                &self.fmt_tiny_right,
                rect_f(card_r.right - 148.0, card_r.top + 9.0, 136.0, 14.0),
                if rate_mw > 0 {
                    (0.24, 0.86, 0.52, 0.95 * a)
                } else {
                    amber
                },
            );
        } else {
            self.surface.draw_text_themed(
                cfg,
                "CPU Impact",
                &self.fmt_tiny_right,
                rect_f(card_r.right - 96.0, card_r.top + 9.0, 84.0, 14.0),
                (0.72, 0.76, 0.84, 0.86 * a),
            );
        }

        if stats.top_cpu_apps.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                "Sampling active apps...",
                &self.fmt_sub_center,
                rect_f(card_r.left + 12.0, card_r.top + 60.0, cw - 24.0, 20.0),
                (0.64, 0.68, 0.76, 0.80 * a),
            );
            return;
        }

        let max_cpu = stats
            .top_cpu_apps
            .iter()
            .take(3)
            .map(|r| r.cpu_pct)
            .fold(10.0_f32, f32::max);

        let list_y = card_r.top + 32.0;
        let row_h = 30.0;
        for (idx, row) in stats.top_cpu_apps.iter().take(3).enumerate() {
            let ry = list_y + idx as f32 * row_h;
            let bar_w = (cw - 24.0).max(60.0);
            self.surface.draw_text_themed(
                cfg,
                &row.name,
                &self.fmt_sub,
                rect_f(card_r.left + 12.0, ry, bar_w * 0.54, 16.0),
                (0.95, 0.97, 1.0, 0.96 * a),
            );
            let meta = format!("{:.1}% · {} MB", row.cpu_pct, row.mem_mb);
            self.surface.draw_text_themed(
                cfg,
                &meta,
                &self.fmt_tiny_right,
                rect_f(card_r.left + 12.0 + bar_w * 0.52, ry + 1.0, bar_w * 0.48, 15.0),
                (0.70, 0.74, 0.82, 0.88 * a),
            );
            let track_r = rect_f(card_r.left + 12.0, ry + 18.0, bar_w, 3.5);
            self.surface
                .fill_rounded_rect(track_r, 1.75, (1.0, 1.0, 1.0, 0.10 * a));
            let frac = (row.cpu_pct / max_cpu).clamp(0.05, 1.0);
            let bar_col = if row.cpu_pct >= 45.0 {
                (0.957, 0.247, 0.369, 0.92 * a)
            } else if row.cpu_pct >= 20.0 {
                amber
            } else {
                (0.180, 0.565, 0.980, 0.90 * a)
            };
            self.surface.fill_rounded_rect(
                rect_f(track_r.left, track_r.top, bar_w * frac, 3.5),
                1.75,
                bar_col,
            );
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
    fn stats_bento_layout_fits_inside_detail_bounds_without_overlap() {
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let pill_bottom = y0 + STATS_EXPANDED_H;
        assert!(pill_bottom <= ISLAND_HOST_H as f32);

        let layout = stats_bento_layout(x0, content_y, DETAIL_W);
        for i in 0..4 {
            assert!(layout.top_cards[i].left >= x0);
            assert!(layout.top_cards[i].right <= x0 + DETAIL_W);
            if i > 0 {
                assert!(layout.top_cards[i - 1].right < layout.top_cards[i].left);
            }
        }
        assert!(layout.history_card.top > layout.top_cards[0].bottom);
        assert!(layout.history_card.right < layout.battery_card.left);
        assert!(layout.battery_card.bottom < layout.system_card.top);
        assert!(layout.peak_card.top > layout.history_card.bottom);
        assert!(layout.peak_card.right < layout.energy_card.left);
        assert!(layout.peak_card.bottom <= pill_bottom - 4.0);
        assert!(layout.energy_card.bottom <= pill_bottom - 4.0);
    }

    #[test]
    fn stats_metric_cards_switch_history_series_and_hover_index() {
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let layout = stats_bento_layout(x0, content_y, DETAIL_W);
        let pill = rect_f(x0, y0, DETAIL_W, STATS_EXPANDED_H);

        let hits: Vec<HitBox> = StatsMetric::ALL
            .iter()
            .enumerate()
            .map(|(i, &m)| HitBox {
                rect: layout.top_cards[i],
                target: HitTarget::SelectStatsMetric(m),
            })
            .collect();

        for (i, &metric) in StatsMetric::ALL.iter().enumerate() {
            let r = layout.top_cards[i];
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            assert!(matches!(
                resolve_island_click(cx, cy, true, false, false, pill, &hits),
                Some(HitTarget::SelectStatsMetric(m)) if m == metric
            ));
        }

        let snap = SystemSnapshot {
            cpu_history: vec![10, 20, 30],
            ram_history: vec![40, 50],
            net_history_kbps: vec![100, 1500, 200],
            disk_history: vec![72, 72, 73, 73],
            ram_total_gb: 32.0,
            ..Default::default()
        };
        assert_eq!(history_series_for_metric(&snap, StatsMetric::Cpu), (&[10, 20, 30][..], 100));
        assert_eq!(history_series_for_metric(&snap, StatsMetric::Memory), (&[40, 50][..], 100));
        assert_eq!(
            history_series_for_metric(&snap, StatsMetric::Network),
            (&[100, 1500, 200][..], 1500)
        );
        assert_eq!(
            history_series_for_metric(&snap, StatsMetric::Disk),
            (&[72, 72, 73, 73][..], 100)
        );

        let pr = layout.plot_rect;
        assert_eq!(hovered_sample_index(pr, Some((pr.left + 1.0, pr.top + 5.0)), 4), Some(0));
        assert_eq!(
            hovered_sample_index(pr, Some((pr.right - 1.0, pr.top + 5.0)), 4),
            Some(3)
        );
        assert_eq!(hovered_sample_index(pr, Some((0.0, 0.0)), 4), None);
        assert_eq!(format_rate_bps(1_500_000), "1.5 MB/s");
        assert_eq!(format_rate_bps(42_000), "42 KB/s");
    }
}
