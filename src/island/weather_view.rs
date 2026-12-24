use super::{
    clip_hit_rect, measure_text_width_with_trailing, temp_range_bar_fraction,
    weather_search_can_select, DynamicIslandView, HitBox, HitTarget, IslandAction,
    DETAIL_HEADER_H, DETAIL_HEADER_TOP, WEATHER_SEARCH_ROW_GAP, WEATHER_SEARCH_ROW_H,
};
use crate::config::AppConfig;
use crate::gfx::dcomp::{point_in_rect, rect_f, GfxContext, GlassButtonStyle};
use crate::sys::weather::{
    forecast_today_iso, format_temp, now_unix_secs, uv_category, visible_daily_forecasts,
    WeatherKind, WeatherSnapshot,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
    D2D1_COLOR_SPACE_SRGB, D2D1_EXTEND_MODE_CLAMP, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT,
};

pub(super) const WEATHER_EXPANDED_H: f32 = 418.0;
const WEATHER_HERO_PAD: f32 = 12.0;
const WEATHER_HERO_RADIUS: f32 = 18.0;

type WeatherMetricBadge<'a> = (&'a str, (f32, f32, f32, f32));

#[derive(Debug, Clone, Copy)]
pub(super) struct WeatherHeaderControls {
    pub freshness_r: D2D_RECT_F,
    pub unit_toggle_r: D2D_RECT_F,
    pub refresh_r: D2D_RECT_F,
    #[cfg(test)]
    pub settings_r: D2D_RECT_F,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct WeatherHeroLayout {
    pub hero_r: D2D_RECT_F,
    pub left_col_r: D2D_RECT_F,
    #[cfg(test)]
    pub right_col_r: D2D_RECT_F,
    pub loc_pill_r: D2D_RECT_F,
    pub auto_reset_r: Option<D2D_RECT_F>,
    pub metric_cards: [D2D_RECT_F; 4],
    pub hourly_card_r: D2D_RECT_F,
    pub daily_card_r: D2D_RECT_F,
}

pub(super) fn weather_header_controls(x0: f32, y0: f32, w: f32) -> WeatherHeaderControls {
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    let right_edge = x0 + w - 14.0;

    let settings_r = rect_f(right_edge - btn_sz, cy, btn_sz, btn_sz);
    let refresh_r = rect_f(settings_r.left - 6.0 - btn_sz, cy, btn_sz, btn_sz);
    let unit_w = 54.0;
    let unit_h = 26.0;
    let unit_y = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - unit_h) * 0.5;
    let unit_toggle_r = rect_f(refresh_r.left - 8.0 - unit_w, unit_y, unit_w, unit_h);
    let fresh_w = 136.0;
    let freshness_r = rect_f(unit_toggle_r.left - 10.0 - fresh_w, unit_y, fresh_w, unit_h);

    WeatherHeaderControls {
        freshness_r,
        unit_toggle_r,
        refresh_r,
        #[cfg(test)]
        settings_r,
    }
}

pub(super) fn weather_hero_layout(
    x0: f32,
    content_y: f32,
    w: f32,
    is_custom: bool,
) -> WeatherHeroLayout {
    let hero_r = rect_f(
        x0 + WEATHER_HERO_PAD,
        content_y + 2.0,
        (w - WEATHER_HERO_PAD * 2.0).max(200.0),
        354.0,
    );
    let inner_pad = 14.0;
    let inner_x = hero_r.left + inner_pad;
    let inner_y = hero_r.top + inner_pad;
    let inner_w = (hero_r.right - hero_r.left - inner_pad * 2.0).max(160.0);
    let inner_h = (hero_r.bottom - hero_r.top - inner_pad * 2.0).max(160.0);
    let col_gap = 12.0;

    let left_w = ((inner_w - col_gap) * 0.365).round();
    let right_w = (inner_w - col_gap - left_w).max(120.0);

    let left_col_r = rect_f(inner_x, inner_y, left_w, inner_h);
    let right_col_r = rect_f(left_col_r.right + col_gap, inner_y, right_w, inner_h);

    let auto_sz = 26.0;
    let (loc_pill_r, auto_reset_r) = if is_custom {
        let pill_w = (left_w - auto_sz - 6.0).max(96.0);
        let pill = rect_f(left_col_r.left, left_col_r.top, pill_w, 26.0);
        let auto = rect_f(pill.right + 6.0, left_col_r.top, auto_sz, 26.0);
        (pill, Some(auto))
    } else {
        (
            rect_f(left_col_r.left, left_col_r.top, left_w.min(188.0), 26.0),
            None,
        )
    };

    // 2x2 sub-cards anchored at the bottom of the left column
    let sub_gap = 8.0;
    let card_w = (left_w - sub_gap) * 0.5;
    let card_h = 62.0;
    let grid_top = left_col_r.bottom - (card_h * 2.0 + sub_gap);
    let metric_cards = [
        rect_f(left_col_r.left, grid_top, card_w, card_h),
        rect_f(left_col_r.left + card_w + sub_gap, grid_top, card_w, card_h),
        rect_f(left_col_r.left, grid_top + card_h + sub_gap, card_w, card_h),
        rect_f(
            left_col_r.left + card_w + sub_gap,
            grid_top + card_h + sub_gap,
            card_w,
            card_h,
        ),
    ];

    let hourly_h = 104.0;
    let hourly_card_r = rect_f(right_col_r.left, right_col_r.top, right_w, hourly_h);
    let daily_top = hourly_card_r.bottom + 10.0;
    let daily_card_r = rect_f(
        right_col_r.left,
        daily_top,
        right_w,
        (right_col_r.bottom - daily_top).max(120.0),
    );

    WeatherHeroLayout {
        hero_r,
        left_col_r,
        #[cfg(test)]
        right_col_r,
        loc_pill_r,
        auto_reset_r,
        metric_cards,
        hourly_card_r,
        daily_card_r,
    }
}

pub(super) fn sky_gradient_palette(
    kind: WeatherKind,
    is_day: bool,
) -> ((f32, f32, f32), (f32, f32, f32), bool) {
    let night = !is_day || matches!(kind, WeatherKind::ClearNight | WeatherKind::PartlyCloudyNight);
    if night {
        let starry = matches!(
            kind,
            WeatherKind::ClearNight
                | WeatherKind::PartlyCloudyNight
                | WeatherKind::ClearDay
                | WeatherKind::PartlyCloudyDay
        );
        // Deep starry night navy #0D1528 -> #17233D
        return (
            (13.0 / 255.0, 21.0 / 255.0, 40.0 / 255.0),
            (23.0 / 255.0, 35.0 / 255.0, 61.0 / 255.0),
            starry,
        );
    }
    match kind {
        WeatherKind::ClearDay | WeatherKind::PartlyCloudyDay => (
            // Crisp twilight/day sky #142642 -> #1F3C63
            (20.0 / 255.0, 38.0 / 255.0, 66.0 / 255.0),
            (31.0 / 255.0, 60.0 / 255.0, 99.0 / 255.0),
            false,
        ),
        _ => (
            // Overcast/rain charcoal #1A1E26 -> #242A35
            (26.0 / 255.0, 30.0 / 255.0, 38.0 / 255.0),
            (36.0 / 255.0, 42.0 / 255.0, 53.0 / 255.0),
            false,
        ),
    }
}

pub(super) fn format_wind(wind_kmh: u16, use_fahrenheit: bool) -> String {
    if use_fahrenheit {
        let mph = (f32::from(wind_kmh) * 0.621_371).round() as u16;
        format!("{mph} {}", tr!("mph"))
    } else {
        format!("{wind_kmh} {}", tr!("km/h"))
    }
}

/// 把 Open-Meteo 的 "6:42 AM"  sunrise 文案按当前语言本地化（中文用 24 小时制）。
fn display_sunrise_label(label: &str) -> String {
    if crate::i18n::current_lang() != crate::i18n::Lang::Zh {
        return label.to_string();
    }
    let (time_part, suffix) = match label.trim().rsplit_once(' ') {
        Some(v) => v,
        None => return label.to_string(),
    };
    let (h_str, m_str) = match time_part.split_once(':') {
        Some(v) => v,
        None => return label.to_string(),
    };
    let (Ok(h12), Ok(m)) = (h_str.parse::<u16>(), m_str.parse::<u16>()) else {
        return label.to_string();
    };
    if !(1..=12).contains(&h12) || m > 59 {
        return label.to_string();
    }
    let h24 = if suffix.eq_ignore_ascii_case("AM") {
        if h12 == 12 { 0 } else { h12 }
    } else if suffix.eq_ignore_ascii_case("PM") {
        if h12 == 12 { 12 } else { h12 + 12 }
    } else {
        return label.to_string();
    };
    format!("{h24:02}:{m:02}")
}

pub(super) fn weather_freshness_text(weather: &WeatherSnapshot, now_unix: u64) -> String {
    if weather.loading && !weather.has_data {
        return "Updating...".to_string();
    }
    if !weather.has_data {
        return if weather.error.is_some() {
            "Offline".to_string()
        } else {
            String::new()
        };
    }
    weather
        .freshness_label(now_unix)
        .unwrap_or_else(|| {
            if weather.loading {
                "Refreshing...".to_string()
            } else {
                "Updated just now".to_string()
            }
        })
}

pub(super) fn uv_semantic_color(uv: f32, alpha: f32) -> (f32, f32, f32, f32) {
    if uv < 3.0 {
        (0.24, 0.84, 0.52, alpha)
    } else if uv < 6.0 {
        (0.96, 0.74, 0.24, alpha)
    } else if uv < 8.0 {
        (0.98, 0.50, 0.20, alpha)
    } else {
        (0.96, 0.34, 0.42, alpha)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum HourlySlot {
    Hour {
        label: String,
        temp_c: f64,
        kind: WeatherKind,
    },
    Sunrise {
        time_label: String,
    },
}

fn parse_clock_minutes(label: &str) -> Option<u16> {
    let trimmed = label.trim();
    let (time_part, suffix) = trimmed.rsplit_once(' ')?;
    let (hour_str, min_str) = match time_part.split_once(':') {
        Some((h, m)) => (h, m),
        None => (time_part, "0"),
    };
    let h12: u16 = hour_str.trim().parse().ok()?;
    let m: u16 = min_str.trim().parse().ok()?;
    if !(1..=12).contains(&h12) || m > 59 {
        return None;
    }
    let h24 = if suffix.eq_ignore_ascii_case("AM") {
        if h12 == 12 { 0 } else { h12 }
    } else if suffix.eq_ignore_ascii_case("PM") {
        if h12 == 12 { 12 } else { h12 + 12 }
    } else {
        return None;
    };
    Some(h24 * 60 + m)
}

fn hourly_start_hour(weather: &WeatherSnapshot) -> Option<u16> {
    if let Some(h) = weather
        .current_hour_iso
        .split('T')
        .nth(1)
        .and_then(|t| t.get(..2))
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&h| h < 24)
    {
        return Some(h);
    }
    weather
        .hourly
        .get(1)
        .and_then(|slot| parse_clock_minutes(&slot.label))
        .map(|mins| ((mins / 60) + 23) % 24)
}

pub(super) fn build_hourly_strip(weather: &WeatherSnapshot, now_unix: u64) -> Vec<HourlySlot> {
    if weather.is_hourly_stale(now_unix) || weather.hourly.is_empty() {
        return Vec::new();
    }
    let mut slots: Vec<HourlySlot> = weather
        .hourly
        .iter()
        .take(5)
        .map(|h| HourlySlot::Hour {
            label: h.label.clone(),
            temp_c: h.temp_c,
            kind: h.kind,
        })
        .collect();
    let sunrise = weather.sunrise_label.trim();
    if !sunrise.is_empty() && slots.len() >= 2 {
        if let (Some(start_h), Some(sunrise_mins)) =
            (hourly_start_hour(weather), parse_clock_minutes(sunrise))
        {
            let start_mins = i32::from(start_h) * 60;
            let now_local_mins =
                ((now_unix as i64 + i64::from(weather.utc_offset_secs)).rem_euclid(86_400) / 60)
                    as i32;
            let mut now_offset = (now_local_mins - start_mins).rem_euclid(1440);
            if now_offset > 720 {
                now_offset -= 1440;
            }
            let sunrise_offset = (i32::from(sunrise_mins) - start_mins).rem_euclid(1440);
            let window_mins = ((slots.len() - 1) as i32) * 60;
            if sunrise_offset > now_offset && sunrise_offset <= window_mins {
                let insert_idx = (1..slots.len())
                    .find(|&idx| (idx as i32) * 60 >= sunrise_offset)
                    .unwrap_or(slots.len());
                slots.insert(
                    insert_idx,
                    HourlySlot::Sunrise {
                        time_label: sunrise.to_string(),
                    },
                );
            }
        }
    }
    slots.truncate(6);
    slots
}

impl DynamicIslandView {
    pub(super) fn fill_gradient_rounded_rect(
        &self,
        rect: D2D_RECT_F,
        radius: f32,
        start: D2D_POINT_2F,
        end: D2D_POINT_2F,
        stops: &[D2D1_GRADIENT_STOP],
    ) {
        unsafe {
            let Ok(collection) = self.surface.dc.CreateGradientStopCollection(
                stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            ) else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: start,
                endPoint: end,
            };
            let Ok(brush) = self
                .surface
                .dc
                .CreateLinearGradientBrush(&props, None, &collection)
            else {
                return;
            };
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            self.surface.dc.FillRoundedRectangle(&rr, &brush);
        }
    }

    pub(super) fn draw_weather_header_right(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
        weather: &WeatherSnapshot,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let ctrls = weather_header_controls(x0, y0, w);
        let now_unix = now_unix_secs();

        let fresh = weather_freshness_text(weather, now_unix);
        if !fresh.is_empty() {
            let fresh_col = if weather.error.is_some() {
                (0.96, 0.72, 0.30, 0.92 * a)
            } else {
                (0.66, 0.71, 0.79, 0.84 * a)
            };
            self.surface.draw_text_themed(
                cfg,
                &fresh,
                &self.fmt_tiny_right,
                ctrls.freshness_r,
                fresh_col,
            );
        }

        // °C / °F pill toggle
        let unit_r = ctrls.unit_toggle_r;
        let unit_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, unit_r));
        self.surface.fill_rounded_rect(
            unit_r,
            13.0,
            (
                14.0 / 255.0,
                16.0 / 255.0,
                22.0 / 255.0,
                if unit_hov { 0.54 } else { 0.40 } * a,
            ),
        );
        self.surface.stroke_rounded_rect(
            unit_r,
            13.0,
            0.85,
            (1.0, 1.0, 1.0, if unit_hov { 0.22 } else { 0.12 } * a),
        );
        let half_w = (unit_r.right - unit_r.left - 4.0) * 0.5;
        let active_x = if cfg.weather_use_fahrenheit {
            unit_r.left + 2.0 + half_w
        } else {
            unit_r.left + 2.0
        };
        let active_pill = rect_f(
            active_x,
            unit_r.top + 2.0,
            half_w,
            (unit_r.bottom - unit_r.top - 4.0).max(12.0),
        );
        self.surface.fill_rounded_rect(
            active_pill,
            11.0,
            (0.90, 0.92, 0.96, 0.92 * a),
        );
        let c_rect = rect_f(unit_r.left + 2.0, unit_r.top, half_w, unit_r.bottom - unit_r.top);
        let f_rect = rect_f(
            unit_r.left + 2.0 + half_w,
            unit_r.top,
            half_w,
            unit_r.bottom - unit_r.top,
        );
        let dark_ink = (0.08, 0.09, 0.12, 0.98 * a);
        let muted_ink = (0.76, 0.80, 0.86, 0.86 * a);
        self.surface.draw_text(
            "°C",
            &self.fmt_tiny_center,
            c_rect,
            if cfg.weather_use_fahrenheit { muted_ink } else { dark_ink },
        );
        self.surface.draw_text(
            "°F",
            &self.fmt_tiny_center,
            f_rect,
            if cfg.weather_use_fahrenheit { dark_ink } else { muted_ink },
        );
        self.hits.push(HitBox {
            rect: unit_r,
            target: HitTarget::External(IslandAction::SetWeatherFahrenheit(
                !cfg.weather_use_fahrenheit,
            )),
        });

        // Icon-only Refresh button
        let ref_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, ctrls.refresh_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            ctrls.refresh_r,
            14.0,
            GlassButtonStyle::DarkGlass,
            if ref_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.draw_refresh_icon(
            (ctrls.refresh_r.left + ctrls.refresh_r.right) * 0.5,
            (ctrls.refresh_r.top + ctrls.refresh_r.bottom) * 0.5,
            5.0,
            if ref_hov {
                (0.98, 0.99, 1.0, a)
            } else {
                (0.86, 0.89, 0.94, 0.90 * a)
            },
        );
        self.hits.push(HitBox {
            rect: ctrls.refresh_r,
            target: HitTarget::External(IslandAction::RefreshWeather),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_expanded_weather_v2(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        weather: &WeatherSnapshot,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let layout = weather_hero_layout(x0, content_y, w, weather.is_custom_location);
        let use_f = cfg.weather_use_fahrenheit;

        // 1. Atmospheric sky-gradient hero card
        let (top_rgb, bot_rgb, starry) = sky_gradient_palette(weather.kind, weather.is_day);
        let bg_a = if cfg.is_liquid_glass() { 0.72 } else { 0.90 } * a;
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: top_rgb.0,
                    g: top_rgb.1,
                    b: top_rgb.2,
                    a: bg_a,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: bot_rgb.0,
                    g: bot_rgb.1,
                    b: bot_rgb.2,
                    a: bg_a,
                },
            },
        ];
        self.fill_gradient_rounded_rect(
            layout.hero_r,
            WEATHER_HERO_RADIUS,
            D2D_POINT_2F {
                x: layout.hero_r.left,
                y: layout.hero_r.top,
            },
            D2D_POINT_2F {
                x: layout.hero_r.left,
                y: layout.hero_r.bottom,
            },
            &stops,
        );

        let hero_clipped = self
            .surface
            .push_rounded_clip(layout.hero_r, WEATHER_HERO_RADIUS);

        if starry {
            // Subtle procedural starry sky dots in upper half
            const STARS: [(f32, f32, f32, f32); 20] = [
                (0.06, 0.09, 1.1, 0.55),
                (0.14, 0.18, 0.9, 0.35),
                (0.22, 0.07, 1.3, 0.65),
                (0.31, 0.14, 0.9, 0.40),
                (0.38, 0.06, 1.0, 0.48),
                (0.46, 0.19, 1.2, 0.36),
                (0.53, 0.08, 0.9, 0.58),
                (0.61, 0.16, 1.3, 0.44),
                (0.69, 0.06, 1.0, 0.62),
                (0.76, 0.13, 0.9, 0.38),
                (0.84, 0.08, 1.2, 0.54),
                (0.92, 0.15, 1.0, 0.42),
                (0.11, 0.30, 0.85, 0.28),
                (0.27, 0.26, 1.0, 0.32),
                (0.42, 0.29, 0.85, 0.24),
                (0.58, 0.25, 1.1, 0.30),
                (0.73, 0.28, 0.9, 0.26),
                (0.88, 0.24, 1.1, 0.34),
                (0.19, 0.42, 0.85, 0.20),
                (0.82, 0.38, 0.9, 0.22),
            ];
            let hw = layout.hero_r.right - layout.hero_r.left;
            let hh = layout.hero_r.bottom - layout.hero_r.top;
            for (fx, fy, r, sa) in STARS {
                self.surface.fill_ellipse(
                    layout.hero_r.left + hw * fx,
                    layout.hero_r.top + hh * fy,
                    r,
                    r,
                    (0.92, 0.96, 1.0, sa * a),
                );
            }
        } else if matches!(weather.kind, WeatherKind::ClearDay | WeatherKind::PartlyCloudyDay)
            && weather.is_day
        {
            // Subtle warm atmospheric sun-bloom in upper-left sky
            self.surface.fill_ellipse(
                layout.hero_r.left + 72.0,
                layout.hero_r.top + 38.0,
                110.0,
                84.0,
                (0.98, 0.82, 0.46, 0.09 * a),
            );
        }

        // Specular sky rim
        self.surface.stroke_rounded_rect(
            layout.hero_r,
            WEATHER_HERO_RADIUS,
            1.0,
            (1.0, 1.0, 1.0, 0.11 * a),
        );

        // 2. Inline City Search Overlay
        if self.weather_search_open {
            self.draw_weather_search_inline(gfx, cfg, layout.hero_r, a, weather);
            if hero_clipped {
                self.surface.pop_rounded_clip();
            }
            return;
        }

        // 3. Loading / Error / Empty states when no weather snapshot exists yet
        if !weather.has_data {
            self.draw_weather_location_pill(cfg, &layout, weather, a);
            let msg = if weather.loading {
                "Fetching local forecast..."
            } else if weather.error.is_some() {
                "Weather unavailable offline — tap refresh or pick a city"
            } else {
                "No weather data yet"
            };
            self.draw_weather_icon(
                (layout.hero_r.left + layout.hero_r.right) * 0.5,
                layout.hero_r.top + 148.0,
                1.6,
                WeatherKind::PartlyCloudyDay,
                a,
            );
            self.surface.draw_text_themed(
                cfg,
                msg,
                &self.fmt_center,
                rect_f(
                    layout.hero_r.left + 32.0,
                    layout.hero_r.top + 194.0,
                    (layout.hero_r.right - layout.hero_r.left - 64.0).max(80.0),
                    24.0,
                ),
                (0.86, 0.90, 0.96, 0.90 * a),
            );
            if hero_clipped {
                self.surface.pop_rounded_clip();
            }
            return;
        }

        // 4. Left Column: Location pill, 48pt Temp, Condition, H/L, 2x2 sub-cards
        self.draw_weather_location_pill(cfg, &layout, weather, a);

        let lx = layout.left_col_r.left;
        let lw = layout.left_col_r.right - layout.left_col_r.left;

        // Big 48pt hero temperature
        let temp_str = format_temp(weather.temp_c, use_f);
        self.surface.draw_text_themed(
            cfg,
            &temp_str,
            &self.fmt_weather_hero,
            rect_f(lx - 2.0, layout.loc_pill_r.bottom + 8.0, lw, 58.0),
            (0.98, 0.99, 1.0, 0.98 * a),
        );

        // 3D weather icon + Condition text
        let cond_y = layout.loc_pill_r.bottom + 72.0;
        self.draw_weather_icon(lx + 14.0, cond_y + 11.0, 0.82, weather.kind, a);
        let cond_label = if weather.condition.is_empty() {
            "Clear"
        } else {
            weather.condition.as_str()
        };
        self.surface.draw_text_themed(
            cfg,
            cond_label,
            &self.fmt_title,
            rect_f(lx + 32.0, cond_y + 1.0, (lw - 34.0).max(60.0), 20.0),
            (0.95, 0.97, 1.0, 0.95 * a),
        );

        // H:.. L:.. row
        let hl_str = format!(
            "H:{}   L:{}",
            format_temp(weather.high_c, use_f),
            format_temp(weather.low_c, use_f)
        );
        self.surface.draw_text_themed(
            cfg,
            &hl_str,
            &self.fmt_sub,
            rect_f(lx + 2.0, cond_y + 26.0, lw, 18.0),
            (0.76, 0.82, 0.92, 0.88 * a),
        );

        // 2x2 Translucent Sub-Cards: FEELS LIKE, HUMIDITY, WIND, UV
        let metrics: [(&str, String, Option<WeatherMetricBadge<'_>>); 4] = [
            ("FEELS LIKE", format_temp(weather.feels_like_c, use_f), None),
            ("HUMIDITY", format!("{}%", weather.humidity_pct), None),
            ("WIND", format_wind(weather.wind_kmh, use_f), None),
            (
                "UV",
                format!("{}", weather.uv_index.round() as u32),
                Some((
                    uv_category(weather.uv_index),
                    uv_semantic_color(weather.uv_index, 0.94 * a),
                )),
            ),
        ];
        for (card_r, (label, value, badge)) in layout.metric_cards.iter().zip(metrics.iter()) {
            self.draw_weather_subcard(cfg, *card_r, label, value, *badge, a);
        }

        // 5. Right Column Top: Hourly Forecast Card
        self.draw_weather_hourly_card(cfg, layout.hourly_card_r, weather, use_f, a);

        // 6. Right Column Bottom: 7-Day Forecast Card
        self.draw_weather_daily_card(cfg, layout.daily_card_r, weather, use_f, a);

        if hero_clipped {
            self.surface.pop_rounded_clip();
        }
    }

    fn draw_weather_location_pill(
        &mut self,
        cfg: &AppConfig,
        layout: &WeatherHeroLayout,
        weather: &WeatherSnapshot,
        a: f32,
    ) {
        let pill_r = layout.loc_pill_r;
        let hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, pill_r));
        self.surface.fill_rounded_rect(
            pill_r,
            13.0,
            (1.0, 1.0, 1.0, if hov { 0.16 } else { 0.10 } * a),
        );
        self.surface.stroke_rounded_rect(
            pill_r,
            13.0,
            0.85,
            (1.0, 1.0, 1.0, if hov { 0.24 } else { 0.14 } * a),
        );
        let mid_y = (pill_r.top + pill_r.bottom) * 0.5;
        let text_left = if weather.is_custom_location {
            self.draw_map_pin_icon(
                pill_r.left + 12.0,
                mid_y,
                0.78,
                (0.92, 0.95, 1.0, 0.94 * a),
            );
            pill_r.left + 22.0
        } else {
            pill_r.left + 11.0
        };
        let city_lbl = if weather.city.trim().is_empty() {
            "Choose City"
        } else {
            weather.city.as_str()
        };
        self.surface.draw_text_themed(
            cfg,
            city_lbl,
            &self.fmt_title,
            rect_f(
                text_left,
                pill_r.top + 4.0,
                (pill_r.right - 22.0 - text_left).max(40.0),
                18.0,
            ),
            (0.97, 0.98, 1.0, 0.98 * a),
        );
        // Crisp downward chevron ⌄
        let cx = pill_r.right - 12.0;
        let ch_col = (0.84, 0.88, 0.96, 0.88 * a);
        self.surface
            .draw_line(cx - 3.2, mid_y - 1.4, cx, mid_y + 1.8, 1.35, ch_col);
        self.surface
            .draw_line(cx, mid_y + 1.8, cx + 3.2, mid_y - 1.4, 1.35, ch_col);

        self.hits.push(HitBox {
            rect: pill_r,
            target: HitTarget::External(IslandAction::WeatherSearchFocusChanged(true)),
        });

        if let Some(auto_r) = layout.auto_reset_r {
            let auto_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, auto_r));
            self.surface.fill_rounded_rect(
                auto_r,
                13.0,
                (1.0, 1.0, 1.0, if auto_hov { 0.18 } else { 0.10 } * a),
            );
            self.surface.stroke_rounded_rect(
                auto_r,
                13.0,
                0.85,
                (1.0, 1.0, 1.0, if auto_hov { 0.24 } else { 0.14 } * a),
            );
            self.draw_crosshair_icon(
                (auto_r.left + auto_r.right) * 0.5,
                (auto_r.top + auto_r.bottom) * 0.5,
                0.82,
                (0.92, 0.95, 1.0, if auto_hov { 1.0 } else { 0.88 } * a),
            );
            self.hits.push(HitBox {
                rect: auto_r,
                target: HitTarget::External(IslandAction::ResetWeatherLocationAuto),
            });
        }
    }

    fn draw_weather_subcard(
        &self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        label: &str,
        value: &str,
        badge: Option<WeatherMetricBadge<'_>>,
        a: f32,
    ) {
        self.surface.fill_rounded_rect(
            rect,
            12.0,
            (8.0 / 255.0, 12.0 / 255.0, 22.0 / 255.0, 0.34 * a),
        );
        self.surface
            .stroke_rounded_rect(rect, 12.0, 0.85, (1.0, 1.0, 1.0, 0.09 * a));

        let w = (rect.right - rect.left - 18.0).max(20.0);
        self.surface.draw_text_themed(
            cfg,
            label,
            &self.fmt_tiny,
            rect_f(rect.left + 9.0, rect.top + 8.0, w, 14.0),
            (0.68, 0.74, 0.84, 0.84 * a),
        );
        if let Some((cat, col)) = badge {
            self.surface.draw_text_themed(
                cfg,
                value,
                &self.fmt_title_lg,
                rect_f(rect.left + 9.0, rect.top + 25.0, 34.0, 22.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                cat,
                &self.fmt_tiny,
                rect_f(rect.left + 36.0, rect.top + 30.0, (w - 28.0).max(30.0), 15.0),
                col,
            );
        } else {
            self.surface.draw_text_themed(
                cfg,
                value,
                &self.fmt_title_lg,
                rect_f(rect.left + 9.0, rect.top + 26.0, w, 24.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
        }
    }

    fn draw_sunrise_glyph(&self, cx: f32, cy: f32, a: f32) {
        let gold = (0.98, 0.78, 0.28, 0.96 * a);
        // Horizon line
        self.surface
            .draw_line(cx - 7.5, cy + 3.8, cx + 7.5, cy + 3.8, 1.35, gold);
        // Rising sun semicircle + rays
        self.surface
            .draw_arc(cx, cy + 3.5, 4.4, 180.0, 180.0, 1.5, gold);
        self.surface
            .draw_line(cx, cy - 3.0, cx, cy - 6.2, 1.3, gold);
        self.surface
            .draw_line(cx - 2.0, cy - 4.4, cx, cy - 6.5, 1.2, gold);
        self.surface
            .draw_line(cx + 2.0, cy - 4.4, cx, cy - 6.5, 1.2, gold);
    }

    fn draw_weather_hourly_card(
        &mut self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        weather: &WeatherSnapshot,
        use_f: bool,
        a: f32,
    ) {
        self.surface.fill_rounded_rect(
            card_r,
            14.0,
            (8.0 / 255.0, 12.0 / 255.0, 22.0 / 255.0, 0.34 * a),
        );
        self.surface
            .stroke_rounded_rect(card_r, 14.0, 0.85, (1.0, 1.0, 1.0, 0.09 * a));

        let inner_w = (card_r.right - card_r.left - 24.0).max(80.0);
        let summary = format!(
            "{} · Feels like {} · Wind {}",
            if weather.condition.is_empty() {
                "Clear"
            } else {
                weather.condition.as_str()
            },
            format_temp(weather.feels_like_c, use_f),
            format_wind(weather.wind_kmh, use_f)
        );
        self.surface.draw_text_themed(
            cfg,
            &summary,
            &self.fmt_tiny,
            rect_f(card_r.left + 12.0, card_r.top + 8.0, inner_w, 15.0),
            (0.76, 0.82, 0.90, 0.88 * a),
        );
        self.surface.draw_line(
            card_r.left + 12.0,
            card_r.top + 27.0,
            card_r.right - 12.0,
            card_r.top + 27.0,
            0.8,
            (1.0, 1.0, 1.0, 0.09 * a),
        );

        let now_unix = now_unix_secs();
        let stale = weather.is_hourly_stale(now_unix);
        let slots = build_hourly_strip(weather, now_unix);
        if slots.is_empty() {
            let empty_msg = if stale && !weather.hourly.is_empty() {
                "Hourly forecast outdated · Click to refresh"
            } else {
                "Hourly forecast unavailable"
            };
            self.surface.draw_text_themed(
                cfg,
                empty_msg,
                &self.fmt_sub_center,
                rect_f(card_r.left + 12.0, card_r.top + 52.0, inner_w, 20.0),
                (0.74, 0.80, 0.90, 0.86 * a),
            );
            if stale {
                self.hits.push(HitBox {
                    rect: card_r,
                    target: HitTarget::External(IslandAction::RefreshWeather),
                });
            }
            return;
        }

        let count = slots.len().max(1);
        let slot_w = inner_w / count as f32;
        for (i, slot) in slots.iter().enumerate() {
            let sx = card_r.left + 12.0 + i as f32 * slot_w;
            let cx = sx + slot_w * 0.5;
            match slot {
                HourlySlot::Hour {
                    label,
                    temp_c,
                    kind,
                } => {
                    self.surface.draw_text_themed(
                        cfg,
                        label,
                        &self.fmt_tiny_center,
                        rect_f(sx, card_r.top + 33.0, slot_w, 15.0),
                        if i == 0 {
                            (0.98, 0.99, 1.0, 0.96 * a)
                        } else {
                            (0.72, 0.78, 0.88, 0.84 * a)
                        },
                    );
                    self.draw_weather_icon(cx, card_r.top + 61.0, 0.70, *kind, a);
                    self.surface.draw_text_themed(
                        cfg,
                        &format_temp(*temp_c, use_f),
                        &self.fmt_center,
                        rect_f(sx, card_r.top + 79.0, slot_w, 18.0),
                        (0.96, 0.98, 1.0, 0.96 * a),
                    );
                }
                HourlySlot::Sunrise { time_label } => {
                    self.surface.draw_text_themed(
                        cfg,
                        &display_sunrise_label(time_label),
                        &self.fmt_tiny_center,
                        rect_f(sx, card_r.top + 33.0, slot_w, 15.0),
                        (0.98, 0.84, 0.44, 0.92 * a),
                    );
                    self.draw_sunrise_glyph(cx, card_r.top + 61.0, a);
                    self.surface.draw_text_themed(
                        cfg,
                        "Sunrise",
                        &self.fmt_tiny_center,
                        rect_f(sx, card_r.top + 79.0, slot_w, 17.0),
                        (0.98, 0.84, 0.44, 0.92 * a),
                    );
                }
            }
        }
    }

    fn draw_weather_daily_card(
        &self,
        cfg: &AppConfig,
        card_r: D2D_RECT_F,
        weather: &WeatherSnapshot,
        use_f: bool,
        a: f32,
    ) {
        self.surface.fill_rounded_rect(
            card_r,
            14.0,
            (8.0 / 255.0, 12.0 / 255.0, 22.0 / 255.0, 0.34 * a),
        );
        self.surface
            .stroke_rounded_rect(card_r, 14.0, 0.85, (1.0, 1.0, 1.0, 0.09 * a));

        let inner_x = card_r.left + 12.0;
        let inner_w = (card_r.right - card_r.left - 24.0).max(80.0);
        self.surface.draw_text_themed(
            cfg,
            "7-DAY FORECAST",
            &self.fmt_tiny,
            rect_f(inner_x, card_r.top + 8.0, inner_w, 14.0),
            (0.68, 0.74, 0.84, 0.84 * a),
        );
        self.surface.draw_line(
            inner_x,
            card_r.top + 25.0,
            card_r.right - 12.0,
            card_r.top + 25.0,
            0.8,
            (1.0, 1.0, 1.0, 0.08 * a),
        );

        let today_iso = forecast_today_iso(now_unix_secs(), weather.utc_offset_secs);
        let rows = visible_daily_forecasts(&weather.daily, &today_iso, 7);
        if rows.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                "Daily forecast unavailable",
                &self.fmt_sub_center,
                rect_f(inner_x, card_r.top + 88.0, inner_w, 20.0),
                (0.68, 0.74, 0.84, 0.78 * a),
            );
            return;
        }

        let week_min = rows
            .iter()
            .map(|(d, _)| d.low_c)
            .fold(f64::INFINITY, f64::min);
        let week_max = rows
            .iter()
            .map(|(d, _)| d.high_c)
            .fold(f64::NEG_INFINITY, f64::max);

        let list_top = card_r.top + 28.0;
        let avail_h = (card_r.bottom - list_top - 6.0).max(60.0);
        let row_h = (avail_h / rows.len().max(1) as f32).min(27.0);

        let day_w = 46.0;
        let icon_w = 24.0;
        let rain_w = 34.0;
        let low_w = 34.0;
        let high_w = 34.0;
        let bar_gap = 8.0;
        let bar_x = inner_x + day_w + icon_w + rain_w + low_w + bar_gap;
        let bar_w = (inner_x + inner_w - high_w - bar_gap - bar_x).max(48.0);

        for (idx, (day, label)) in rows.iter().enumerate() {
            let ry = list_top + idx as f32 * row_h;
            let mid_y = ry + row_h * 0.5;

            if idx > 0 {
                self.surface.draw_line(
                    inner_x,
                    ry,
                    inner_x + inner_w,
                    ry,
                    0.6,
                    (1.0, 1.0, 1.0, 0.05 * a),
                );
            }

            // Day label
            self.surface.draw_text_themed(
                cfg,
                label,
                &self.fmt_title,
                rect_f(inner_x, ry + 3.0, day_w, row_h - 4.0),
                if idx == 0 {
                    (0.98, 0.99, 1.0, 0.98 * a)
                } else {
                    (0.84, 0.88, 0.94, 0.90 * a)
                },
            );

            // 3D Weather icon
            self.draw_weather_icon(inner_x + day_w + 11.0, mid_y, 0.62, day.kind, a);

            // Optional sky-blue rain % badge
            if day.precip_prob_pct > 0 {
                self.surface.draw_text_themed(
                    cfg,
                    &format!("{}%", day.precip_prob_pct),
                    &self.fmt_tiny_center,
                    rect_f(inner_x + day_w + icon_w, ry + 5.0, rain_w, row_h - 6.0),
                    (0.22, 0.74, 0.97, 0.95 * a),
                );
            }

            // Low temp
            self.surface.draw_text_themed(
                cfg,
                &format_temp(day.low_c, use_f),
                &self.fmt_right,
                rect_f(
                    inner_x + day_w + icon_w + rain_w,
                    ry + 4.0,
                    low_w,
                    row_h - 4.0,
                ),
                (0.68, 0.74, 0.84, 0.84 * a),
            );

            // Thermal gradient range bar
            let track_r = rect_f(bar_x, mid_y - 2.5, bar_w, 5.0);
            self.surface
                .fill_rounded_rect(track_r, 2.5, (1.0, 1.0, 1.0, 0.13 * a));
            let (lo_f, hi_f) = temp_range_bar_fraction(day.low_c, day.high_c, week_min, week_max);
            let seg_l = bar_x + bar_w * lo_f;
            let seg_w = (bar_w * (hi_f - lo_f)).max(6.0).min(bar_x + bar_w - seg_l);
            let seg_r = rect_f(seg_l, mid_y - 2.5, seg_w, 5.0);
            let thermal_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 0.133,
                        g: 0.773,
                        b: 0.369,
                        a: 0.95 * a,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.55,
                    color: D2D1_COLOR_F {
                        r: 0.961,
                        g: 0.620,
                        b: 0.043,
                        a: 0.96 * a,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: 0.976,
                        g: 0.451,
                        b: 0.086,
                        a: 0.98 * a,
                    },
                },
            ];
            self.fill_gradient_rounded_rect(
                seg_r,
                2.5,
                D2D_POINT_2F { x: bar_x, y: mid_y },
                D2D_POINT_2F {
                    x: bar_x + bar_w,
                    y: mid_y,
                },
                &thermal_stops,
            );

            // Current-temp dot on Today row
            if idx == 0 {
                let (cur_f, _) =
                    temp_range_bar_fraction(weather.temp_c, weather.temp_c, week_min, week_max);
                let dot_x = (bar_x + bar_w * cur_f).clamp(bar_x + 3.0, bar_x + bar_w - 3.0);
                self.surface
                    .fill_ellipse(dot_x, mid_y, 4.3, 4.3, (0.04, 0.07, 0.14, 0.85 * a));
                self.surface
                    .fill_ellipse(dot_x, mid_y, 2.8, 2.8, (0.98, 0.99, 1.0, 0.98 * a));
            }

            // High temp
            self.surface.draw_text_themed(
                cfg,
                &format_temp(day.high_c, use_f),
                &self.fmt_right,
                rect_f(inner_x + inner_w - high_w, ry + 4.0, high_w, row_h - 4.0),
                (0.96, 0.98, 1.0, 0.96 * a),
            );
        }
    }

    fn draw_weather_search_inline(
        &mut self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        hero_r: D2D_RECT_F,
        alpha: f32,
        weather: &WeatherSnapshot,
    ) {
        let pad = 16.0;
        let inner_w = (hero_r.right - hero_r.left - pad * 2.0).max(160.0);
        let input_r = rect_f(hero_r.left + pad, hero_r.top + pad, inner_w, 36.0);
        let clear_r = rect_f(input_r.right - 30.0, input_r.top + 7.0, 22.0, 22.0);
        let list_y = input_r.bottom + 10.0;

        self.surface.fill_rounded_rect(
            input_r,
            12.0,
            (8.0 / 255.0, 12.0 / 255.0, 20.0 / 255.0, 0.46 * alpha),
        );
        self.surface
            .stroke_rounded_rect(input_r, 12.0, 1.0, (1.0, 1.0, 1.0, 0.18 * alpha));
        self.draw_search_icon(
            input_r.left + 16.0,
            (input_r.top + input_r.bottom) * 0.5,
            0.88,
            (0.76, 0.80, 0.88, 0.90 * alpha),
        );

        let text_left = input_r.left + 34.0;
        let text_w = (clear_r.left - 8.0 - text_left).max(40.0);
        let text_r = rect_f(text_left, input_r.top + 9.0, text_w, 18.0);
        let caret_top = input_r.top + 9.0;
        let caret_bot = input_r.bottom - 9.0;

        if self.weather_search_query.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                "Search city...",
                &self.fmt_title,
                text_r,
                (0.68, 0.74, 0.84, 0.78 * alpha),
            );
            if self.weather_search_caret_on {
                self.surface.draw_line(
                    text_r.left + 0.5,
                    caret_top,
                    text_r.left + 0.5,
                    caret_bot,
                    1.5,
                    (0.95, 0.97, 1.0, 0.94 * alpha),
                );
            }
        } else {
            self.surface.draw_text_themed(
                cfg,
                &self.weather_search_query,
                &self.fmt_title,
                text_r,
                (0.97, 0.98, 1.0, alpha),
            );
            if self.weather_search_caret_on {
                let measured_w = measure_text_width_with_trailing(
                    gfx,
                    &self.weather_search_query,
                    &self.fmt_title,
                );
                let caret_x = (text_r.left + measured_w + 1.5).min(text_r.right - 1.5);
                self.surface.draw_line(
                    caret_x,
                    caret_top,
                    caret_x,
                    caret_bot,
                    1.5,
                    (0.95, 0.97, 1.0, 0.95 * alpha),
                );
            }
        }

        self.hits.push(HitBox {
            rect: input_r,
            target: HitTarget::External(IslandAction::WeatherSearchFocusChanged(true)),
        });

        let clear_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, clear_r));
        let ccx = (clear_r.left + clear_r.right) * 0.5;
        let ccy = (clear_r.top + clear_r.bottom) * 0.5;
        self.surface.fill_ellipse(
            ccx,
            ccy,
            10.5,
            10.5,
            (1.0, 1.0, 1.0, if clear_hov { 0.20 } else { 0.08 } * alpha),
        );
        self.draw_close_x_icon(
            ccx,
            ccy,
            3.5,
            if clear_hov {
                (0.98, 0.99, 1.0, alpha)
            } else {
                (0.76, 0.80, 0.88, 0.92 * alpha)
            },
        );
        let clear_action = if self.weather_search_query.is_empty() {
            IslandAction::WeatherSearchFocusChanged(false)
        } else {
            IslandAction::SearchWeatherLocations(String::new())
        };
        self.hits.push(HitBox {
            rect: clear_r,
            target: HitTarget::External(clear_action),
        });

        let trimmed = self.weather_search_query.trim();
        let row_rect = |idx: usize| {
            rect_f(
                hero_r.left + pad,
                list_y + idx as f32 * (WEATHER_SEARCH_ROW_H + WEATHER_SEARCH_ROW_GAP),
                inner_w,
                WEATHER_SEARCH_ROW_H,
            )
        };

        if trimmed.is_empty() {
            if weather.is_custom_location {
                let auto_row = row_rect(0);
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, auto_row));
                self.surface.fill_rounded_rect(
                    auto_row,
                    11.0,
                    (1.0, 1.0, 1.0, if hov { 0.14 } else { 0.08 } * alpha),
                );
                self.surface.stroke_rounded_rect(
                    auto_row,
                    11.0,
                    0.8,
                    (1.0, 1.0, 1.0, 0.10 * alpha),
                );
                self.draw_crosshair_icon(
                    auto_row.left + 17.0,
                    (auto_row.top + auto_row.bottom) * 0.5,
                    0.88,
                    (0.92, 0.95, 1.0, 0.94 * alpha),
                );
                self.surface.draw_text_themed(
                    cfg,
                    "Use Automatic Location",
                    &self.fmt_title,
                    rect_f(auto_row.left + 34.0, auto_row.top + 9.0, inner_w - 46.0, 18.0),
                    (0.95, 0.97, 1.0, alpha),
                );
                self.hits.push(HitBox {
                    rect: auto_row,
                    target: HitTarget::External(IslandAction::ResetWeatherLocationAuto),
                });
            }
            self.surface.draw_text_themed(
                cfg,
                "Type at least 2 characters to search any city",
                &self.fmt_center,
                rect_f(
                    hero_r.left + pad,
                    list_y + if weather.is_custom_location { 62.0 } else { 42.0 },
                    inner_w,
                    22.0,
                ),
                (0.72, 0.78, 0.88, 0.82 * alpha),
            );
            return;
        }

        if trimmed.chars().count() < 2 {
            self.surface.draw_text_themed(
                cfg,
                "Keep typing to search...",
                &self.fmt_center,
                rect_f(hero_r.left + pad, list_y + 42.0, inner_w, 22.0),
                (0.72, 0.78, 0.88, 0.82 * alpha),
            );
            return;
        }

        if self.weather_search_loading {
            self.surface.draw_text_themed(
                cfg,
                "Searching cities...",
                &self.fmt_center,
                rect_f(hero_r.left + pad, list_y + 42.0, inner_w, 22.0),
                (0.80, 0.86, 0.94, 0.88 * alpha),
            );
            return;
        }

        if let Some(ref err) = self.weather_search_error {
            self.surface.draw_text_themed(
                cfg,
                err,
                &self.fmt_center,
                rect_f(hero_r.left + pad, list_y + 42.0, inner_w, 22.0),
                (0.98, 0.68, 0.42, 0.92 * alpha),
            );
            return;
        }

        if self.weather_search_results.is_empty() {
            self.surface.draw_text_themed(
                cfg,
                "No matching cities found",
                &self.fmt_center,
                rect_f(hero_r.left + pad, list_y + 42.0, inner_w, 22.0),
                (0.72, 0.78, 0.88, 0.84 * alpha),
            );
            return;
        }

        let results = self.weather_search_results.clone();
        let can_select = weather_search_can_select(self.weather_search_loading, &results);
        for (idx, loc) in results.iter().take(5).enumerate() {
            let rr = row_rect(idx);
            let Some(clamped) = clip_hit_rect(rr, hero_r) else {
                continue;
            };
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, clamped));
            let active = idx == self.weather_search_selected || hov;
            self.surface.fill_rounded_rect(
                rr,
                11.0,
                (1.0, 1.0, 1.0, if active { 0.16 } else { 0.07 } * alpha),
            );
            if active {
                self.surface
                    .stroke_rounded_rect(rr, 11.0, 0.85, (1.0, 1.0, 1.0, 0.16 * alpha));
            }
            self.draw_map_pin_icon(
                rr.left + 16.0,
                (rr.top + rr.bottom) * 0.5,
                0.78,
                (0.92, 0.95, 1.0, if active { 0.98 } else { 0.76 } * alpha),
            );
            let subtitle = loc.subtitle();
            self.surface.draw_text_themed(
                cfg,
                &loc.city,
                &self.fmt_title,
                rect_f(rr.left + 32.0, rr.top + 8.0, inner_w * 0.45, 20.0),
                (0.97, 0.98, 1.0, alpha),
            );
            if !subtitle.is_empty() {
                self.surface.draw_text_themed(
                    cfg,
                    &subtitle,
                    &self.fmt_sub_right,
                    rect_f(
                        rr.left + inner_w * 0.48,
                        rr.top + 9.0,
                        inner_w * 0.50 - 10.0,
                        18.0,
                    ),
                    (0.74, 0.80, 0.90, 0.86 * alpha),
                );
            }
            if can_select {
                self.hits.push(HitBox {
                    rect: clamped,
                    target: HitTarget::External(IslandAction::SelectWeatherLocation(loc.clone())),
                });
            }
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
    use crate::sys::weather::HourlyForecast;

    #[test]
    fn weather_v2_layout_fits_inside_detail_bounds_without_overlap() {
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let pill_bottom = y0 + WEATHER_EXPANDED_H;
        assert!(pill_bottom <= ISLAND_HOST_H as f32);

        for is_custom in [false, true] {
            let layout = weather_hero_layout(x0, content_y, DETAIL_W, is_custom);
            assert!(layout.hero_r.left >= x0);
            assert!(layout.hero_r.right <= x0 + DETAIL_W);
            assert!(layout.hero_r.top >= content_y);
            assert!(layout.hero_r.bottom <= pill_bottom - 4.0);
            assert!(layout.left_col_r.right < layout.right_col_r.left);
            assert!(layout.hourly_card_r.bottom < layout.daily_card_r.top);
            assert!(layout.daily_card_r.bottom <= layout.hero_r.bottom);
            assert_eq!(layout.auto_reset_r.is_some(), is_custom);
            for card in layout.metric_cards {
                assert!(card.left >= layout.left_col_r.left - 0.1);
                assert!(card.right <= layout.left_col_r.right + 0.1);
                assert!(card.bottom <= layout.left_col_r.bottom + 0.1);
            }
        }
    }

    #[test]
    fn weather_header_unit_toggle_and_refresh_hit_test_cleanly() {
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let ctrls = weather_header_controls(x0, y0, DETAIL_W);
        assert!(ctrls.freshness_r.right < ctrls.unit_toggle_r.left);
        assert!(ctrls.unit_toggle_r.right < ctrls.refresh_r.left);
        assert!(ctrls.refresh_r.right < ctrls.settings_r.left);
        assert!(ctrls.settings_r.right <= x0 + DETAIL_W);

        let pill = rect_f(x0, y0, DETAIL_W, WEATHER_EXPANDED_H);
        let hits = vec![
            HitBox {
                rect: ctrls.unit_toggle_r,
                target: HitTarget::External(IslandAction::SetWeatherFahrenheit(true)),
            },
            HitBox {
                rect: ctrls.refresh_r,
                target: HitTarget::External(IslandAction::RefreshWeather),
            },
        ];

        let ucx = (ctrls.unit_toggle_r.left + ctrls.unit_toggle_r.right) * 0.5;
        let ucy = (ctrls.unit_toggle_r.top + ctrls.unit_toggle_r.bottom) * 0.5;
        assert!(matches!(
            resolve_island_click(ucx, ucy, true, false, false, pill, &hits),
            Some(HitTarget::External(IslandAction::SetWeatherFahrenheit(true)))
        ));

        let rcx = (ctrls.refresh_r.left + ctrls.refresh_r.right) * 0.5;
        let rcy = (ctrls.refresh_r.top + ctrls.refresh_r.bottom) * 0.5;
        assert!(matches!(
            resolve_island_click(rcx, rcy, true, false, false, pill, &hits),
            Some(HitTarget::External(IslandAction::RefreshWeather))
        ));
    }

    #[test]
    fn weather_hourly_strip_inserts_sunrise_chronologically_and_suppresses_stale_now() {
        // UTC midnight for a clean calendar day (day_start % 86400 == 0), utc_offset_secs = 0
        let day_midnight: u64 = 1_766_188_800; // 2025-12-20 00:00:00 UTC
        let at_hm = |h: u64, m: u64| day_midnight + h * 3600 + m * 60;

        let make_snap =
            |updated: u64, current_hour_iso: &str, labels: [&str; 4], sunrise: &str| {
                WeatherSnapshot {
                    has_data: true,
                    updated_unix: updated,
                    utc_offset_secs: 0,
                    current_hour_iso: current_hour_iso.into(),
                    sunrise_label: sunrise.into(),
                    hourly: labels
                        .into_iter()
                        .enumerate()
                        .map(|(i, lbl)| HourlyForecast {
                            label: lbl.into(),
                            temp_c: 18.0 + i as f64,
                            kind: WeatherKind::ClearDay,
                        })
                        .collect(),
                    ..Default::default()
                }
            };

        // At 5:15 AM local, 6:42 AM sunrise falls between 6 AM (idx 1) and 7 AM (idx 2)
        let morning_now = at_hm(5, 15);
        let morning = make_snap(
            morning_now - 300,
            "2026-12-20T05",
            ["Now", "6 AM", "7 AM", "8 AM"],
            "6:42 AM",
        );
        let strip = build_hourly_strip(&morning, morning_now);
        assert_eq!(strip.len(), 5);
        assert!(matches!(
            strip[2],
            HourlySlot::Sunrise { ref time_label } if time_label == "6:42 AM"
        ));

        // Minute-accurate check: at 6:30 AM local, 6:42 AM sunrise IS included after "Now"
        let before_sunrise = at_hm(6, 30);
        let dawn = make_snap(
            before_sunrise - 300,
            "2026-12-20T06",
            ["Now", "7 AM", "8 AM", "9 AM"],
            "6:42 AM",
        );
        let strip_before = build_hourly_strip(&dawn, before_sunrise);
        assert_eq!(strip_before.len(), 5);
        assert!(matches!(
            strip_before[1],
            HourlySlot::Sunrise { ref time_label } if time_label == "6:42 AM"
        ));

        // Minute-accurate check: at 6:50 AM local, 6:42 AM sunrise has ALREADY passed -> OMITTED
        let after_sunrise = at_hm(6, 50);
        let strip_after = build_hourly_strip(&dawn, after_sunrise);
        assert_eq!(strip_after.len(), 4);
        assert!(strip_after
            .iter()
            .all(|s| !matches!(s, HourlySlot::Sunrise { .. })));

        // Nighttime window (10:15 PM..1 AM) does NOT contain 6:42 AM sunrise -> omitted
        let night_now = at_hm(22, 15);
        let night = make_snap(
            night_now - 300,
            "2026-12-20T22",
            ["Now", "11 PM", "12 AM", "1 AM"],
            "6:42 AM",
        );
        let strip_night = build_hourly_strip(&night, night_now);
        assert_eq!(strip_night.len(), 4);
        assert!(strip_night
            .iter()
            .all(|s| !matches!(s, HourlySlot::Sunrise { .. })));

        // Stale cache (>= 1h old) suppresses outdated "Now" hourly strip completely
        assert!(build_hourly_strip(&morning, morning_now + crate::sys::weather::STALE_AFTER_SECS + 1000).is_empty());

        assert_eq!(format_wind(16, false), "16 km/h");
        assert_eq!(format_wind(16, true), "10 mph");
    }
}
