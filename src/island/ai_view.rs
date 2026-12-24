use super::{
    account_chip_base_width, detail_header_back_rect, detail_header_settings_rect, usage_color,
    visible_account_window, DynamicIslandView, HitBox, HitTarget, IslandAction, DETAIL_HEADER_H,
    DETAIL_HEADER_TOP,
};
use crate::ai::analytics::{AiActivityRange, ProviderAnalyticsSnapshot};
use crate::ai::quota::{AiQuotaManager, ProviderUsageState};
use crate::ai::store::{AiProvider, MAX_SLOTS_PER_PROVIDER};
use crate::config::AppConfig;
use crate::gfx::dcomp::{point_in_rect, rect_f, GlassButtonStyle};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

pub(super) const AI_EXPANDED_H: f32 = 236.0;

pub(super) fn provider_tab_label(provider: AiProvider) -> &'static str {
    match provider {
        AiProvider::Claude => "Claude",
        AiProvider::Codex => "ChatGPT",
    }
}

pub(super) fn provider_accent_rgb(provider: AiProvider) -> (f32, f32, f32) {
    match provider {
        AiProvider::Claude => (224.0 / 255.0, 122.0 / 255.0, 95.0 / 255.0), // Warm Coral #E07A5F
        AiProvider::Codex => (16.0 / 255.0, 185.0 / 255.0, 129.0 / 255.0),  // Emerald #10B981
    }
}

pub(super) fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.1}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 10_000 {
        format!("{:.0}K", tokens as f64 / 1_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

pub(super) fn format_count(n: u32) -> String {
    let s = n.to_string();
    let len = s.len();
    if len <= 3 {
        return s;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub(super) fn format_spend_usd(usd: f64) -> String {
    if usd < 0.005 {
        "$0.00".to_string()
    } else {
        format!("${usd:.2}")
    }
}

pub(super) fn format_delta_badge(delta: Option<i32>) -> Option<(String, (f32, f32, f32))> {
    let pct = delta?;
    if pct >= 0 {
        Some((
            format!("\u{2197} {pct}%"),
            (34.0 / 255.0, 197.0 / 255.0, 94.0 / 255.0), // Green #22C55E
        ))
    } else {
        Some((
            format!("\u{2198} {}%", pct.saturating_abs()),
            (244.0 / 255.0, 63.0 / 255.0, 94.0 / 255.0), // Rose #F43F5E
        ))
    }
}

pub(super) fn format_active_summary(mins: u32, runs: u32) -> String {
    if mins == 0 && runs == 0 {
        return "No runs yet today".to_string();
    }
    let dur = if mins >= 60 {
        let h = mins / 60;
        let m = mins % 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        format!("{mins}m")
    };
    let run_lbl = if runs == 1 { "1 run".to_string() } else { format!("{runs} runs") };
    format!("{dur} active \u{00B7} {run_lbl}")
}

pub(super) fn format_hub_ai_subtitle(
    provider: AiProvider,
    snap: &ProviderAnalyticsSnapshot,
    quota_used: Option<f32>,
    needs_sign_in: bool,
) -> String {
    let name = provider_tab_label(provider);
    if let Some(proj) = &snap.working_project {
        let short_proj: String = proj.chars().take(10).collect();
        return format!("Working \u{00B7} {short_proj}");
    }
    if let Some(used) = quota_used {
        return format!("{name} \u{00B7} {}%", (used * 100.0).round() as i32);
    }
    if snap.total_tokens > 0 {
        return format!("{name} \u{00B7} {}", format_compact_tokens(snap.total_tokens));
    }
    if needs_sign_in {
        return format!("{name} \u{00B7} Sign in");
    }
    name.to_string()
}

pub(super) fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}\u{2026}")
    } else {
        taken
    }
}

pub(super) fn primary_quota_header_label(state: &ProviderUsageState) -> String {
    let Some(win) = state.windows.first() else {
        return "QUOTA".to_string();
    };
    let trimmed = win.label.trim();
    let lower = trimmed.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let has_tok = |needle: &str| tokens.contains(&needle);
    let has_pair = |a: &str, b: &str| tokens.windows(2).any(|w| w[0] == a && w[1] == b);
    if has_tok("5h") || has_pair("5", "h") || has_pair("5", "hour") || has_tok("session") {
        "SESSION \u{00B7} 5H".to_string()
    } else if has_tok("7d")
        || has_pair("7", "d")
        || has_pair("7", "day")
        || has_tok("weekly")
        || has_tok("week")
    {
        "WEEKLY QUOTA".to_string()
    } else if !trimmed.is_empty() {
        trimmed.to_ascii_uppercase()
    } else {
        "QUOTA".to_string()
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AiHeaderLayout {
    pub switcher_trough_r: D2D_RECT_F,
    pub provider_pills: [D2D_RECT_F; 2],
    pub refresh_r: D2D_RECT_F,
    pub more_r: D2D_RECT_F,
    pub streak_r: D2D_RECT_F,
    pub working_r: Option<D2D_RECT_F>,
    #[cfg(test)]
    pub settings_r: D2D_RECT_F,
}

pub(super) fn ai_header_layout(
    x0: f32,
    y0: f32,
    w: f32,
    has_streak: bool,
    working_project: Option<&str>,
) -> AiHeaderLayout {
    let back_r = detail_header_back_rect(x0, y0);
    let settings_r = detail_header_settings_rect(x0, y0, w);
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;

    let switcher_w = 186.0;
    let switcher_trough_r = rect_f(back_r.right + 8.0, cy, switcher_w, btn_sz);
    let pad = 3.0;
    let seg_gap = 2.0;
    let pill_w = (switcher_w - pad * 2.0 - seg_gap) * 0.5;
    let pill_h = btn_sz - pad * 2.0;
    let provider_pills = [
        rect_f(
            switcher_trough_r.left + pad,
            switcher_trough_r.top + pad,
            pill_w,
            pill_h,
        ),
        rect_f(
            switcher_trough_r.left + pad + pill_w + seg_gap,
            switcher_trough_r.top + pad,
            pill_w,
            pill_h,
        ),
    ];

    let more_r = rect_f(settings_r.left - 6.0 - btn_sz, cy, btn_sz, btn_sz);
    let refresh_r = rect_f(more_r.left - 6.0 - btn_sz, cy, btn_sz, btn_sz);

    let badge_h = 24.0;
    let badge_y = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - badge_h) * 0.5;
    let streak_w = if has_streak { 48.0 } else { 0.0 };
    let streak_r = if has_streak {
        rect_f(refresh_r.left - 8.0 - streak_w, badge_y, streak_w, badge_h)
    } else {
        rect_f(refresh_r.left, badge_y, 0.0, badge_h)
    };

    let right_limit = if has_streak {
        streak_r.left - 6.0
    } else {
        refresh_r.left - 8.0
    };
    let left_limit = switcher_trough_r.right + 10.0;
    let max_work_w = (right_limit - left_limit).max(0.0);
    let working_r = working_project.and_then(|proj| {
        if max_work_w < 96.0 {
            return None;
        }
        let est_w = (78.0 + proj.chars().count().min(18) as f32 * 5.8).clamp(96.0, max_work_w);
        Some(rect_f(right_limit - est_w, badge_y, est_w, badge_h))
    });

    AiHeaderLayout {
        switcher_trough_r,
        provider_pills,
        refresh_r,
        more_r,
        streak_r,
        working_r,
        #[cfg(test)]
        settings_r,
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AiBentoLayout {
    pub account_bar_r: Option<D2D_RECT_F>,
    pub kpi_cards: [D2D_RECT_F; 4],
    pub activity_card: D2D_RECT_F,
    pub range_trough_r: D2D_RECT_F,
    pub range_segs: [D2D_RECT_F; 4],
    pub plot_rect: D2D_RECT_F,
    pub quota_card: D2D_RECT_F,
    pub today_card: D2D_RECT_F,
    pub timeline_track: D2D_RECT_F,
}

pub(super) fn ai_bento_layout(
    x0: f32,
    content_y: f32,
    w: f32,
    account_bar_open: bool,
) -> AiBentoLayout {
    let pad = 14.0;
    let gap = 8.0;
    let inner_x = x0 + pad;
    let inner_w = (w - pad * 2.0).max(320.0);

    let (account_bar_r, row1_y, activity_h) = if account_bar_open {
        let bar = rect_f(inner_x, content_y + 2.0, inner_w, 30.0);
        (Some(bar), bar.bottom + 6.0, 98.0)
    } else {
        (None, content_y + 2.0, 128.0)
    };

    let kpi_h = 70.0;
    let kpi_w = (inner_w - gap * 3.0) / 4.0;
    let kpi_cards = std::array::from_fn(|i| {
        rect_f(inner_x + i as f32 * (kpi_w + gap), row1_y, kpi_w, kpi_h)
    });

    let act_y = row1_y + kpi_h + gap;
    let activity_card = rect_f(inner_x, act_y, inner_w, activity_h);
    let range_w = 132.0;
    let range_h = 22.0;
    let range_trough_r = rect_f(
        activity_card.right - 10.0 - range_w,
        activity_card.top + 8.0,
        range_w,
        range_h,
    );
    let rpad = 2.0;
    let rgap = 2.0;
    let rseg_w = (range_w - rpad * 2.0 - rgap * 3.0) / 4.0;
    let rseg_h = range_h - rpad * 2.0;
    let range_segs = std::array::from_fn(|i| {
        rect_f(
            range_trough_r.left + rpad + i as f32 * (rseg_w + rgap),
            range_trough_r.top + rpad,
            rseg_w,
            rseg_h,
        )
    });

    let plot_rect = rect_f(
        activity_card.left + 12.0,
        activity_card.top + 36.0,
        (inner_w - 24.0).max(120.0),
        (activity_h - 58.0).max(40.0),
    );

    let bot_y = activity_card.bottom + gap;
    let bot_h = 90.0;
    let quota_w = ((inner_w - gap) * 0.44).round();
    let today_w = (inner_w - gap - quota_w).max(140.0);
    let quota_card = rect_f(inner_x, bot_y, quota_w, bot_h);
    let today_card = rect_f(quota_card.right + gap, bot_y, today_w, bot_h);

    let timeline_track = rect_f(
        today_card.left + 12.0,
        today_card.top + 46.0,
        (today_w - 24.0).max(80.0),
        18.0,
    );

    AiBentoLayout {
        account_bar_r,
        kpi_cards,
        activity_card,
        range_trough_r,
        range_segs,
        plot_rect,
        quota_card,
        today_card,
        timeline_track,
    }
}

pub(super) fn hovered_activity_bucket(
    plot_rect: D2D_RECT_F,
    mouse_pos: Option<(f32, f32)>,
    bucket_count: usize,
) -> Option<usize> {
    if bucket_count == 0 {
        return None;
    }
    let (mx, my) = mouse_pos?;
    if !point_in_rect(mx, my, plot_rect) {
        return None;
    }
    let pw = (plot_rect.right - plot_rect.left).max(1.0);
    let slot_w = pw / bucket_count as f32;
    let idx = ((mx - plot_rect.left) / slot_w).floor() as isize;
    if idx < 0 || idx as usize >= bucket_count {
        None
    } else {
        Some(idx as usize)
    }
}

fn current_day_fraction() -> f32 {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let mins = f32::from(st.wHour) * 60.0 + f32::from(st.wMinute);
    (mins / 1440.0).clamp(0.0, 1.0)
}

impl DynamicIslandView {
    /// Custom AI Analytics header right of the `<` back button and left of Settings gear.
    #[allow(dead_code)]
    pub(super) fn draw_ai_header_controls(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let provider = self.active_ai_provider();
        let snap = &self.ai_analytics_snap;
        let has_streak = snap.streak_days > 0;
        let working_proj = snap.working_project.as_deref();
        let hdr = ai_header_layout(x0, y0, w, has_streak, working_proj);

        // 1. Provider switcher pill (Claude | ChatGPT)
        self.draw_glass_plate(hdr.switcher_trough_r, 14.0, a, 0.28);
        for (idx, prov) in AiProvider::ALL.into_iter().enumerate() {
            let pr = hdr.provider_pills[idx];
            let is_sel = prov == provider;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, pr));
            if is_sel {
                self.surface.draw_glass_button_capsule(
                    cfg,
                    pr,
                    11.0,
                    GlassButtonStyle::LightGlass,
                    if hov { 0.5 } else { 0.0 },
                    0.0,
                    a,
                );
            } else if hov {
                self.surface
                    .fill_rounded_rect(pr, 11.0, (1.0, 1.0, 1.0, 0.09 * a));
            }
            if let Some(bmp) = self.ai_logos.get(&prov) {
                self.surface
                    .draw_bitmap(bmp, rect_f(pr.left + 7.0, pr.top + 4.0, 14.0, 14.0), a);
            }
            self.surface.draw_text(
                provider_tab_label(prov),
                &self.fmt_tiny,
                rect_f(pr.left + 25.0, pr.top, (pr.right - pr.left - 28.0).max(24.0), 22.0),
                if is_sel {
                    (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
                } else {
                    (0.86, 0.89, 0.95, if hov { 0.98 } else { 0.78 } * a)
                },
            );
            self.hits.push(HitBox {
                rect: pr,
                target: HitTarget::SelectAiProvider(idx),
            });
        }

        // 2. Live Working · <project> pill
        if let (Some(proj), Some(wr)) = (working_proj, hdr.working_r) {
            self.surface.fill_rounded_rect(
                wr,
                12.0,
                (249.0 / 255.0, 115.0 / 255.0, 22.0 / 255.0, 0.14 * a),
            );
            self.surface.stroke_rounded_rect(
                wr,
                12.0,
                0.85,
                (249.0 / 255.0, 115.0 / 255.0, 22.0 / 255.0, 0.36 * a),
            );
            let dot_y = (wr.top + wr.bottom) * 0.5;
            self.surface.fill_ellipse(
                wr.left + 11.0,
                dot_y,
                3.0,
                3.0,
                (249.0 / 255.0, 115.0 / 255.0, 22.0 / 255.0, 0.98 * a),
            );
            let lbl = format!("Working \u{00B7} {}", truncate_chars(proj, 16));
            self.surface.draw_text_themed(
                cfg,
                &lbl,
                &self.fmt_tiny,
                rect_f(
                    wr.left + 19.0,
                    wr.top,
                    (wr.right - wr.left - 26.0).max(40.0),
                    24.0,
                ),
                (0.98, 0.88, 0.78, 0.96 * a),
            );
        }

        // 3. Flame streak pill
        if has_streak {
            let sr = hdr.streak_r;
            self.draw_glass_plate(sr, 12.0, a, 0.28);
            self.draw_flame_icon(
                sr.left + 13.0,
                (sr.top + sr.bottom) * 0.5,
                (249.0 / 255.0, 115.0 / 255.0, 22.0 / 255.0, 0.96 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &format!("{}d", snap.streak_days),
                &self.fmt_tiny,
                rect_f(sr.left + 21.0, sr.top, (sr.right - sr.left - 24.0).max(16.0), 24.0),
                (0.95, 0.96, 0.99, 0.95 * a),
            );
        }

        // 4. Icon-only Refresh button
        let ref_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, hdr.refresh_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            hdr.refresh_r,
            14.0,
            GlassButtonStyle::DarkGlass,
            if ref_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.draw_refresh_icon(
            (hdr.refresh_r.left + hdr.refresh_r.right) * 0.5,
            (hdr.refresh_r.top + hdr.refresh_r.bottom) * 0.5,
            5.0,
            if ref_hov {
                (0.98, 0.99, 1.0, a)
            } else {
                (0.88, 0.90, 0.95, 0.92 * a)
            },
        );
        self.hits.push(HitBox {
            rect: hdr.refresh_r,
            target: HitTarget::External(IslandAction::RefreshAi(provider)),
        });

        // 5. Icon-only Account/More (⋯) toggle button
        let more_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, hdr.more_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            hdr.more_r,
            14.0,
            if self.ai_account_bar_open {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if more_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let mcx = (hdr.more_r.left + hdr.more_r.right) * 0.5;
        let mcy = (hdr.more_r.top + hdr.more_r.bottom) * 0.5;
        let dot_col = if self.ai_account_bar_open {
            (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
        } else if more_hov {
            (0.98, 0.99, 1.0, a)
        } else {
            (0.88, 0.90, 0.95, 0.92 * a)
        };
        for dx in [-4.5_f32, 0.0, 4.5] {
            self.surface.fill_ellipse(mcx + dx, mcy, 1.4, 1.4, dot_col);
        }
        self.hits.push(HitBox {
            rect: hdr.more_r,
            target: HitTarget::AiToggleAccountBar,
        });
    }

    #[allow(dead_code)]
    pub(super) fn draw_expanded_ai(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        ai: &AiQuotaManager,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let provider = self.active_ai_provider();
        let layout = ai_bento_layout(x0, content_y, w, self.ai_account_bar_open);

        // Optional inline account / sign-in bar
        if let Some(bar_r) = layout.account_bar_r {
            self.draw_ai_inline_account_bar(cfg, bar_r, provider, a);
        }

        // Row 1: 4 KPI Cards
        self.draw_ai_kpi_row(cfg, &layout.kpi_cards, a);

        // Row 2: Activity Dual-Bar Chart Card
        self.draw_ai_activity_card(cfg, &layout, provider, a);

        // Row 3: Session 5H Quota Card (Left) + TODAY Timeline Card (Right)
        self.draw_ai_quota_card(cfg, layout.quota_card, provider, ai, a);
        self.draw_ai_today_card(cfg, layout.today_card, layout.timeline_track, provider, a);
        self.draw_api_key_strip(cfg, x0, content_y + 314.0, w, a);
        self.draw_ai_usage_row(cfg, x0, content_y + 396.0, w, a);
    }

    /// 近 1 / 7 / 10 / 15 / 30 天所用额度（本地日志折算花费 + token）。
    fn draw_ai_usage_row(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        a: f32,
    ) {
        let pad = 16.0;
        let r = rect_f(x0 + pad, y0, w - pad * 2.0, 42.0);
        self.draw_glass_plate(r, 11.0, a, 0.30);
        self.surface.draw_text_themed(
            cfg,
            "Recent usage",
            &self.fmt_tiny,
            rect_f(r.left + 12.0, r.top + 6.0, 110.0, 13.0),
            (0.68, 0.74, 0.84, a),
        );
        let cols = 5usize;
        let inner_x = r.left + 12.0;
        let inner_w = r.right - r.left - 24.0;
        let col_w = inner_w / cols as f32;
        for (i, &(days, spend, tokens)) in self.ai_usage_windows.iter().enumerate() {
            let cx = inner_x + i as f32 * col_w;
            let label = format!("{days} 天");
            self.surface.draw_text_themed(
                cfg,
                &label,
                &self.fmt_tiny,
                rect_f(cx, r.top + 6.0, col_w - 6.0, 13.0),
                (0.62, 0.68, 0.78, a),
            );
            let value = if spend > 0.0 {
                format_spend_usd(spend)
            } else if tokens > 0 {
                format_compact_tokens(tokens)
            } else {
                "$0.00".to_string()
            };
            self.surface.draw_text(
                &value,
                &self.fmt_sub_bold,
                rect_f(cx, r.top + 19.0, col_w - 6.0, 17.0),
                (0.96, 0.97, 1.0, a),
            );
        }
    }

    fn draw_ai_inline_account_bar(
        &mut self,
        cfg: &AppConfig,
        bar_r: D2D_RECT_F,
        provider: AiProvider,
        a: f32,
    ) {
        self.draw_glass_plate(bar_r, 11.0, a, 0.34);

        let slots = self.cached_ai_slots(provider).to_vec();
        let active = self.cached_ai_active_slot(provider);
        let blur_on = self.cached_ai_blur();

        let mut cx = bar_r.left + 6.0;
        let cy = bar_r.top + 3.0;
        let chip_h = 24.0;
        let right_tools_w = 88.0; // + Add, Eye blur, Dashboard
        let strip_max_w = (bar_r.right - bar_r.left - right_tools_w - 14.0).max(80.0);
        let (win_start, win_end) = visible_account_window(&slots, &active.id, strip_max_w);

        if win_start > 0 {
            let prev_r = rect_f(cx, cy, 20.0, chip_h);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, prev_r));
            self.surface.fill_rounded_rect(
                prev_r,
                8.0,
                (1.0, 1.0, 1.0, if hov { 0.16 } else { 0.07 } * a),
            );
            let pcx = prev_r.left + 10.0;
            let pcy = prev_r.top + 12.0;
            let cc = (0.86, 0.90, 0.96, a);
            self.surface
                .draw_line(pcx + 2.0, pcy - 3.4, pcx - 1.8, pcy, 1.35, cc);
            self.surface
                .draw_line(pcx - 1.8, pcy, pcx + 2.0, pcy + 3.4, 1.35, cc);
            self.hits.push(HitBox {
                rect: prev_r,
                target: HitTarget::External(IslandAction::SelectAiAccount(
                    provider,
                    slots[win_start - 1].id.clone(),
                )),
            });
            cx += 24.0;
        }

        for slot in &slots[win_start..win_end] {
            let is_act = slot.id.eq_ignore_ascii_case(&active.id);
            let chip_w = account_chip_base_width(slot);
            let r = rect_f(cx, cy, chip_w, chip_h);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            if is_act {
                self.surface.draw_glass_button_capsule(
                    cfg,
                    r,
                    9.0,
                    GlassButtonStyle::LightGlass,
                    if hov { 0.5 } else { 0.0 },
                    0.0,
                    a,
                );
            } else {
                self.draw_glass_plate(r, 9.0, a, if hov { 0.28 } else { 0.16 });
            }
            let txt_col = if is_act {
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
            } else {
                (0.76, 0.80, 0.86, a)
            };
            if blur_on && slot.is_sensitive_label() {
                self.surface
                    .draw_blurred_text(&slot.label, &self.fmt_tiny_center, r, txt_col, 3.6);
            } else {
                self.surface
                    .draw_text(&slot.label, &self.fmt_tiny_center, r, txt_col);
            }
            self.hits.push(HitBox {
                rect: r,
                target: HitTarget::External(IslandAction::SelectAiAccount(
                    provider,
                    slot.id.clone(),
                )),
            });
            cx += chip_w + 5.0;

            if !slot.is_default && is_act {
                let del_r = rect_f(cx, cy + 1.0, 22.0, 22.0);
                let del_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, del_r));
                let xcx = del_r.left + 11.0;
                let xcy = del_r.top + 11.0;
                self.surface.fill_ellipse(
                    xcx,
                    xcy,
                    10.0,
                    10.0,
                    (1.0, 1.0, 1.0, if del_hov { 0.18 } else { 0.08 } * a),
                );
                self.draw_close_x_icon(xcx, xcy, 3.0, (0.88, 0.90, 0.95, a));
                self.hits.push(HitBox {
                    rect: del_r,
                    target: HitTarget::External(IslandAction::RemoveAiAccount(
                        provider,
                        slot.id.clone(),
                    )),
                });
                cx += 26.0;
            }
        }

        if win_end < slots.len() {
            let next_r = rect_f(cx, cy, 20.0, chip_h);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, next_r));
            self.surface.fill_rounded_rect(
                next_r,
                8.0,
                (1.0, 1.0, 1.0, if hov { 0.16 } else { 0.07 } * a),
            );
            let ncx = next_r.left + 10.0;
            let ncy = next_r.top + 12.0;
            let cc = (0.86, 0.90, 0.96, a);
            self.surface
                .draw_line(ncx - 2.0, ncy - 3.4, ncx + 1.8, ncy, 1.35, cc);
            self.surface
                .draw_line(ncx + 1.8, ncy, ncx - 2.0, ncy + 3.4, 1.35, cc);
            self.hits.push(HitBox {
                rect: next_r,
                target: HitTarget::External(IslandAction::SelectAiAccount(
                    provider,
                    slots[win_end].id.clone(),
                )),
            });
        }

        // Right icon-only controls: + Add, Eye Blur, External Dashboard
        let at_limit = slots.len() >= MAX_SLOTS_PER_PROVIDER;
        let dash_r = rect_f(bar_r.right - 6.0 - 24.0, cy, 24.0, 24.0);
        let eye_r = rect_f(dash_r.left - 5.0 - 24.0, cy, 24.0, 24.0);
        let add_r = rect_f(eye_r.left - 5.0 - 24.0, cy, 24.0, 24.0);

        // + Add
        let add_hov = !at_limit
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, add_r));
        if at_limit {
            self.surface.fill_ellipse(
                add_r.left + 12.0,
                add_r.top + 12.0,
                11.5,
                11.5,
                (1.0, 1.0, 1.0, 0.04 * a),
            );
        } else {
            self.surface.draw_glass_button_capsule(
                cfg,
                add_r,
                12.0,
                GlassButtonStyle::DarkGlass,
                if add_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
        }
        let ac_col = (0.90, 0.92, 0.96, if at_limit { 0.28 } else { 1.0 } * a);
        let acx = add_r.left + 12.0;
        let acy = add_r.top + 12.0;
        self.surface
            .draw_line(acx - 3.8, acy, acx + 3.8, acy, 1.45, ac_col);
        self.surface
            .draw_line(acx, acy - 3.8, acx, acy + 3.8, 1.45, ac_col);
        if !at_limit {
            self.hits.push(HitBox {
                rect: add_r,
                target: HitTarget::External(IslandAction::AddAiAccount(provider)),
            });
        }

        // Eye blur toggle
        let eye_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, eye_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            eye_r,
            12.0,
            if blur_on {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if eye_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let ecx = eye_r.left + 12.0;
        let ecy = eye_r.top + 12.0;
        let ec_col = if blur_on {
            (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
        } else {
            (0.95, 0.96, 0.99, a)
        };
        self.surface
            .stroke_ellipse(ecx, ecy, 5.2, 3.2, 1.3, ec_col);
        self.surface.fill_ellipse(ecx, ecy, 1.5, 1.5, ec_col);
        if blur_on {
            self.surface
                .draw_line(ecx - 4.4, ecy + 4.0, ecx + 4.4, ecy - 4.0, 1.4, ec_col);
        }
        self.hits.push(HitBox {
            rect: eye_r,
            target: HitTarget::External(IslandAction::ToggleAiBlur),
        });

        // External Dashboard button
        let dash_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, dash_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            dash_r,
            12.0,
            GlassButtonStyle::DarkGlass,
            if dash_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        let dcx = dash_r.left + 12.0;
        let dcy = dash_r.top + 12.0;
        let dc_col = (0.90, 0.92, 0.97, a);
        self.surface
            .draw_line(dcx - 4.0, dcy - 2.0, dcx - 4.0, dcy + 4.0, 1.3, dc_col);
        self.surface
            .draw_line(dcx - 4.0, dcy + 4.0, dcx + 2.0, dcy + 4.0, 1.3, dc_col);
        self.surface
            .draw_line(dcx - 1.0, dcy + 1.0, dcx + 4.0, dcy - 4.0, 1.35, dc_col);
        self.surface
            .draw_line(dcx + 0.6, dcy - 4.0, dcx + 4.0, dcy - 4.0, 1.3, dc_col);
        self.surface
            .draw_line(dcx + 4.0, dcy - 4.0, dcx + 4.0, dcy - 0.6, 1.3, dc_col);
        self.hits.push(HitBox {
            rect: dash_r,
            target: HitTarget::External(IslandAction::OpenAiDashboard(provider)),
        });
    }

    fn draw_ai_kpi_row(&self, cfg: &AppConfig, cards: &[D2D_RECT_F; 4], a: f32) {
        let s = &self.ai_analytics_snap;
        let sessions_sub = if s.sessions == 1 {
            "1 session".to_string()
        } else {
            format!("{} sessions", format_count(s.sessions))
        };
        let specs: [(&str, String, Option<i32>, String); 4] = [
            (
                "TOKENS",
                format_compact_tokens(s.total_tokens),
                s.tokens_delta_pct,
                format!("{} output", format_compact_tokens(s.output_tokens)),
            ),
            (
                "PROMPTS",
                format_count(s.prompts),
                s.prompts_delta_pct,
                sessions_sub,
            ),
            (
                "TOOL CALLS",
                format_count(s.tool_calls),
                s.tool_calls_delta_pct,
                format!("{} yesterday", format_count(s.yesterday_tool_calls)),
            ),
            (
                "SPEND",
                format_spend_usd(s.api_spend_usd),
                s.spend_delta_pct,
                "API-equivalent".to_string(),
            ),
        ];

        for (card_r, (title, value, delta, sub)) in cards.iter().zip(specs.iter()) {
            self.draw_glass_plate(*card_r, 13.0, a, 0.36);
            let cw = card_r.right - card_r.left;
            self.surface.draw_text_themed(
                cfg,
                title,
                &self.fmt_tiny,
                rect_f(card_r.left + 11.0, card_r.top + 9.0, 74.0, 14.0),
                (0.64, 0.68, 0.76, 0.92 * a),
            );
            if let Some((badge, col)) = format_delta_badge(*delta) {
                self.surface.draw_text_themed(
                    cfg,
                    &badge,
                    &self.fmt_tiny_right,
                    rect_f(card_r.right - 66.0, card_r.top + 9.0, 55.0, 14.0),
                    (col.0, col.1, col.2, 0.96 * a),
                );
            }
            self.surface.draw_text_themed(
                cfg,
                value,
                &self.fmt_kpi,
                rect_f(card_r.left + 11.0, card_r.top + 26.0, cw - 22.0, 28.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                sub,
                &self.fmt_tiny,
                rect_f(card_r.left + 11.0, card_r.bottom - 19.0, cw - 22.0, 14.0),
                (0.60, 0.65, 0.74, 0.86 * a),
            );
        }
    }

    fn draw_ai_activity_card(
        &mut self,
        cfg: &AppConfig,
        layout: &AiBentoLayout,
        provider: AiProvider,
        a: f32,
    ) {
        let card = layout.activity_card;
        let pr = layout.plot_rect;
        self.draw_glass_plate(card, 14.0, a, 0.36);

        let accent = provider_accent_rgb(provider);
        let msg_col = (228.0 / 255.0, 228.0 / 255.0, 231.0 / 255.0); // Platinum silver #E4E4E7
        let snap = &self.ai_analytics_snap;
        let range = self.ai_activity_range;
        let hovered = if snap.has_local_logs {
            hovered_activity_bucket(pr, self.mouse_pos, snap.activity_bars.len())
        } else {
            None
        };

        // Header left: bar glyph + "Activity" + legend (or hovered readout)
        let gx = card.left + 12.0;
        let gy = card.top + 19.0;
        self.surface.fill_rounded_rect(
            rect_f(gx, gy - 4.0, 2.5, 6.0),
            1.0,
            (msg_col.0, msg_col.1, msg_col.2, 0.85 * a),
        );
        self.surface.fill_rounded_rect(
            rect_f(gx + 3.8, gy - 7.0, 2.5, 9.0),
            1.0,
            (accent.0, accent.1, accent.2, 0.95 * a),
        );
        self.surface.fill_rounded_rect(
            rect_f(gx + 7.6, gy - 5.0, 2.5, 7.0),
            1.0,
            (msg_col.0, msg_col.1, msg_col.2, 0.70 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            "Activity",
            &self.fmt_title,
            rect_f(gx + 16.0, card.top + 10.0, 62.0, 18.0),
            (0.96, 0.97, 0.99, 0.96 * a),
        );

        // Legend dots
        let leg_x = gx + 82.0;
        self.surface.fill_ellipse(
            leg_x,
            card.top + 19.0,
            2.8,
            2.8,
            (msg_col.0, msg_col.1, msg_col.2, 0.92 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            "Messages",
            &self.fmt_tiny,
            rect_f(leg_x + 7.0, card.top + 12.0, 58.0, 14.0),
            (0.72, 0.76, 0.84, 0.88 * a),
        );
        let leg2_x = leg_x + 70.0;
        self.surface.fill_ellipse(
            leg2_x,
            card.top + 19.0,
            2.8,
            2.8,
            (accent.0, accent.1, accent.2, 0.96 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            "Tool calls",
            &self.fmt_tiny,
            rect_f(leg2_x + 7.0, card.top + 12.0, 60.0, 14.0),
            (0.72, 0.76, 0.84, 0.88 * a),
        );

        if let Some(idx) = hovered {
            if let Some(b) = snap.activity_bars.get(idx) {
                let lbl = if range == AiActivityRange::OneDay {
                    format!("{}:00", b.label)
                } else {
                    b.label.clone()
                };
                let tip = format!("{lbl} \u{00B7} {} msg \u{00B7} {} tools", b.messages, b.tool_calls);
                self.surface.draw_text_themed(
                    cfg,
                    &tip,
                    &self.fmt_tiny_right,
                    rect_f(
                        layout.range_trough_r.left - 190.0,
                        card.top + 12.0,
                        182.0,
                        14.0,
                    ),
                    (0.95, 0.96, 0.99, 0.94 * a),
                );
            }
        }

        // 1D | 7D | 1M | 1Y monochrome segmented pill
        self.draw_glass_plate(layout.range_trough_r, 11.0, a, 0.28);
        for (idx, r_opt) in AiActivityRange::ALL.into_iter().enumerate() {
            let sr = layout.range_segs[idx];
            let active = range == r_opt;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, sr));
            if active {
                self.surface.draw_glass_button_capsule(
                    cfg,
                    sr,
                    9.0,
                    GlassButtonStyle::LightGlass,
                    if hov { 0.5 } else { 0.0 },
                    0.0,
                    a,
                );
            } else if hov {
                self.surface
                    .fill_rounded_rect(sr, 9.0, (1.0, 1.0, 1.0, 0.09 * a));
            }
            self.surface.draw_text(
                r_opt.label(),
                &self.fmt_tiny_center,
                sr,
                if active {
                    (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
                } else {
                    (0.84, 0.87, 0.93, if hov { 0.98 } else { 0.76 } * a)
                },
            );
            self.hits.push(HitBox {
                rect: sr,
                target: HitTarget::AiSetActivityRange(r_opt),
            });
        }

        // Subtle horizontal guidelines
        let pw = (pr.right - pr.left).max(1.0);
        let ph = (pr.bottom - pr.top).max(1.0);
        for step in 0..=2 {
            let gy = pr.top + ph * (step as f32 / 2.0);
            self.surface
                .draw_line(pr.left, gy, pr.right, gy, 0.75, (1.0, 1.0, 1.0, 0.06 * a));
        }

        if !snap.has_local_logs {
            let cli_name = match provider {
                AiProvider::Claude => "Claude Code",
                AiProvider::Codex => "Codex CLI",
            };
            self.surface.draw_text_themed(
                cfg,
                &format!("No local {cli_name} logs found yet \u{2014} quota still tracks below"),
                &self.fmt_sub_center,
                rect_f(pr.left, pr.top + ph * 0.5 - 10.0, pw, 20.0),
                (0.64, 0.68, 0.76, 0.86 * a),
            );
            return;
        }

        let bars = &snap.activity_bars;
        if bars.is_empty() {
            return;
        }
        let max_val = bars
            .iter()
            .map(|b| b.messages.max(b.tool_calls))
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let count = bars.len();
        let slot_w = pw / count as f32;
        let pair_gap = if count > 20 { 1.5 } else { 2.5 };
        let bar_w = match count {
            1..=8 => (slot_w * 0.24).clamp(6.0, 16.0),
            9..=14 => (slot_w * 0.28).clamp(5.0, 11.0),
            _ => (slot_w * 0.32).clamp(3.0, 6.5),
        };
        let bar_r = (bar_w * 0.35).min(3.0);

        for (i, bar) in bars.iter().enumerate() {
            let slot_x = pr.left + i as f32 * slot_w;
            let is_hov = hovered == Some(i);
            let dim = if hovered.is_some() && !is_hov {
                0.56
            } else {
                1.0
            };
            if is_hov {
                self.surface.fill_rounded_rect(
                    rect_f(slot_x + 1.0, pr.top, (slot_w - 2.0).max(2.0), ph),
                    4.0,
                    (1.0, 1.0, 1.0, 0.06 * a),
                );
            }

            let pair_w = bar_w * 2.0 + pair_gap;
            let x_msg = slot_x + (slot_w - pair_w) * 0.5;
            let x_tool = x_msg + bar_w + pair_gap;

            let min_bar_h = 2.5_f32.min(ph);
            if bar.messages > 0 {
                let h = ((bar.messages as f32 / max_val) * ph).clamp(min_bar_h, ph);
                self.surface.fill_rounded_rect(
                    rect_f(x_msg, pr.bottom - h, bar_w, h),
                    bar_r,
                    (msg_col.0, msg_col.1, msg_col.2, 0.88 * dim * a),
                );
            } else {
                self.surface.fill_rounded_rect(
                    rect_f(x_msg, pr.bottom - 1.5, bar_w, 1.5),
                    0.75,
                    (1.0, 1.0, 1.0, 0.08 * dim * a),
                );
            }

            if bar.tool_calls > 0 {
                let h = ((bar.tool_calls as f32 / max_val) * ph).clamp(min_bar_h, ph);
                self.surface.fill_rounded_rect(
                    rect_f(x_tool, pr.bottom - h, bar_w, h),
                    bar_r,
                    (accent.0, accent.1, accent.2, 0.96 * dim * a),
                );
            } else {
                self.surface.fill_rounded_rect(
                    rect_f(x_tool, pr.bottom - 1.5, bar_w, 1.5),
                    0.75,
                    (accent.0, accent.1, accent.2, 0.12 * dim * a),
                );
            }
        }

        // X-axis labels
        let tick_y = pr.bottom + 4.0;
        match range {
            AiActivityRange::OneDay => {
                for idx in (0..count).step_by(3) {
                    let tx = pr.left + idx as f32 * slot_w;
                    self.surface.draw_text_themed(
                        cfg,
                        &format!("{}:00", bars[idx].label),
                        &self.fmt_micro,
                        rect_f(tx - 6.0, tick_y, 34.0, 12.0),
                        (0.60, 0.65, 0.74, 0.84 * a),
                    );
                }
            }
            AiActivityRange::SevenDays | AiActivityRange::OneYear => {
                for (idx, bar) in bars.iter().enumerate() {
                    let tx = pr.left + idx as f32 * slot_w;
                    self.surface.draw_text_themed(
                        cfg,
                        &bar.label,
                        &self.fmt_micro,
                        rect_f(tx, tick_y, slot_w, 12.0),
                        (0.60, 0.65, 0.74, 0.84 * a),
                    );
                }
            }
            AiActivityRange::TenDays
            | AiActivityRange::FifteenDays
            | AiActivityRange::OneMonth => {
                for idx in (0..count).step_by(5) {
                    let tx = pr.left + idx as f32 * slot_w;
                    self.surface.draw_text_themed(
                        cfg,
                        &bars[idx].label,
                        &self.fmt_micro,
                        rect_f(tx - 6.0, tick_y, 24.0, 12.0),
                        (0.60, 0.65, 0.74, 0.84 * a),
                    );
                }
            }
        }
    }

    fn draw_ai_quota_card(
        &mut self,
        cfg: &AppConfig,
        card: D2D_RECT_F,
        provider: AiProvider,
        ai: &AiQuotaManager,
        a: f32,
    ) {
        self.draw_glass_plate(card, 14.0, a, 0.36);

        let active = self.cached_ai_active_slot(provider);
        let blur_on = self.cached_ai_blur();
        let state = ai.get_state(provider, &active.id);
        let inner_x = card.left + 12.0;
        let inner_w = (card.right - card.left - 24.0).max(80.0);

        let quota_hdr = primary_quota_header_label(&state);
        self.surface.draw_text_themed(
            cfg,
            &quota_hdr,
            &self.fmt_tiny,
            rect_f(inner_x, card.top + 10.0, 136.0, 14.0),
            (0.64, 0.68, 0.76, 0.92 * a),
        );

        if let Some(plan) = &state.plan {
            self.surface.draw_text_themed(
                cfg,
                plan,
                &self.fmt_tiny_right,
                rect_f(card.right - 112.0, card.top + 10.0, 100.0, 14.0),
                (0.72, 0.76, 0.84, 0.86 * a),
            );
        }

        if state.needs_sign_in {
            self.surface.draw_text_themed(
                cfg,
                "Sign in to sync live session quota",
                &self.fmt_sub,
                rect_f(inner_x, card.top + 30.0, inner_w, 18.0),
                (0.74, 0.78, 0.84, 0.90 * a),
            );
            let safe_lbl = if blur_on && active.is_sensitive_label() {
                "Account"
            } else {
                active.label.as_str()
            };
            let btn = rect_f(inner_x, card.bottom - 38.0, 134.0, 28.0);
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, btn));
            self.surface.draw_glass_button_capsule(
                cfg,
                btn,
                14.0,
                GlassButtonStyle::LightGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.draw_text(
                &format!("Sign in ({safe_lbl})"),
                &self.fmt_tiny_center,
                btn,
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a),
            );
            self.hits.push(HitBox {
                rect: btn,
                target: HitTarget::External(IslandAction::SignInAiAccount(provider, active)),
            });
            return;
        }

        if state.windows.is_empty() {
            let msg = if state.loading {
                format!("Syncing {} quota...", provider.display_name())
            } else {
                state
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "Quota unavailable".to_string())
            };
            self.surface.draw_text_themed(
                cfg,
                &msg,
                &self.fmt_sub,
                rect_f(inner_x, card.top + 38.0, inner_w, 20.0),
                (0.72, 0.76, 0.84, 0.86 * a),
            );
            return;
        }

        // Primary 5H window
        let win0 = &state.windows[0];
        let pct0 = (win0.used.clamp(0.0, 1.0) * 100.0).round() as i32;
        let col0 = usage_color(win0.used);
        self.surface.draw_text_themed(
            cfg,
            &format!("{pct0}%"),
            &self.fmt_kpi,
            rect_f(inner_x, card.top + 25.0, 74.0, 26.0),
            (0.97, 0.98, 1.0, 0.98 * a),
        );
        let reset_lbl = if win0.reset_text.is_empty() {
            "new window"
        } else {
            win0.reset_text.as_str()
        };
        self.surface.draw_text_themed(
            cfg,
            reset_lbl,
            &self.fmt_tiny_right,
            rect_f(inner_x + 70.0, card.top + 33.0, (inner_w - 70.0).max(50.0), 15.0),
            (0.66, 0.70, 0.78, 0.88 * a),
        );
        let bar0_y = card.top + 56.0;
        self.surface.fill_rounded_rect(
            rect_f(inner_x, bar0_y, inner_w, 5.0),
            2.5,
            (1.0, 1.0, 1.0, 0.12 * a),
        );
        if win0.used > 0.005 {
            self.surface.fill_rounded_rect(
                rect_f(inner_x, bar0_y, (inner_w * win0.used.clamp(0.0, 1.0)).max(3.0), 5.0),
                2.5,
                (col0.0, col0.1, col0.2, 0.96 * a),
            );
        }

        // Optional secondary (Weekly) window
        if let Some(win1) = state.windows.get(1) {
            let pct1 = (win1.used.clamp(0.0, 1.0) * 100.0).round() as i32;
            let col1 = usage_color(win1.used);
            self.surface.draw_text_themed(
                cfg,
                &win1.label,
                &self.fmt_tiny,
                rect_f(inner_x, card.top + 68.0, inner_w - 46.0, 14.0),
                (0.70, 0.74, 0.82, 0.88 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &format!("{pct1}%"),
                &self.fmt_tiny_right,
                rect_f(inner_x + inner_w - 44.0, card.top + 68.0, 44.0, 14.0),
                (0.86, 0.90, 0.96, 0.94 * a),
            );
            let bar1_y = card.bottom - 14.0;
            self.surface.fill_rounded_rect(
                rect_f(inner_x, bar1_y, inner_w, 3.5),
                1.75,
                (1.0, 1.0, 1.0, 0.11 * a),
            );
            if win1.used > 0.005 {
                self.surface.fill_rounded_rect(
                    rect_f(inner_x, bar1_y, (inner_w * win1.used.clamp(0.0, 1.0)).max(3.0), 3.5),
                    1.75,
                    (col1.0, col1.1, col1.2, 0.92 * a),
                );
            }
        } else {
            let sub = if state.stale {
                format!("Cached \u{00B7} {}", state.updated_label)
            } else {
                format!("Updated {}", state.updated_label)
            };
            self.surface.draw_text_themed(
                cfg,
                &sub,
                &self.fmt_tiny,
                rect_f(inner_x, card.bottom - 20.0, inner_w, 14.0),
                (0.58, 0.63, 0.72, 0.82 * a),
            );
        }
    }

    fn draw_ai_today_card(
        &self,
        cfg: &AppConfig,
        card: D2D_RECT_F,
        track: D2D_RECT_F,
        provider: AiProvider,
        a: f32,
    ) {
        self.draw_glass_plate(card, 14.0, a, 0.36);

        let snap = &self.ai_analytics_snap;
        let accent = provider_accent_rgb(provider);
        let inner_x = card.left + 12.0;
        let inner_w = (card.right - card.left - 24.0).max(80.0);

        self.surface.draw_text_themed(
            cfg,
            "TODAY",
            &self.fmt_tiny,
            rect_f(inner_x, card.top + 10.0, 72.0, 14.0),
            (0.64, 0.68, 0.76, 0.92 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            &format_active_summary(snap.today_active_mins, snap.today_runs),
            &self.fmt_tiny_right,
            rect_f(inner_x + 70.0, card.top + 10.0, (inner_w - 70.0).max(60.0), 14.0),
            (0.84, 0.88, 0.94, 0.92 * a),
        );

        // Recessed timeline track
        self.surface
            .fill_rounded_rect(track, 6.0, (1.0, 1.0, 1.0, 0.08 * a));
        self.surface
            .stroke_rounded_rect(track, 6.0, 0.75, (1.0, 1.0, 1.0, 0.10 * a));

        let tw = (track.right - track.left).max(1.0);
        let th = track.bottom - track.top;

        // Quarter-day subtle ticks inside track
        for q in 1..4 {
            let qx = track.left + tw * (q as f32 * 0.25);
            self.surface.draw_line(
                qx,
                track.top + 3.0,
                qx,
                track.bottom - 3.0,
                0.75,
                (1.0, 1.0, 1.0, 0.07 * a),
            );
        }

        // Active run spans
        for span in &snap.today_spans {
            if !span.start_frac.is_finite() || !span.end_frac.is_finite() {
                continue;
            }
            let s = span.start_frac.clamp(0.0, 1.0);
            let e = span.end_frac.clamp(s, 1.0);
            let sx = track.left + s * tw;
            let sw = ((e - s) * tw).max(3.0).min(track.right - sx);
            if sw > 0.5 {
                self.surface.fill_rounded_rect(
                    rect_f(sx, track.top + 2.0, sw, th - 4.0),
                    4.0,
                    (accent.0, accent.1, accent.2, 0.92 * a),
                );
            }
        }

        // Live "Now" marker
        let now_x = track.left + current_day_fraction() * tw;
        self.surface.draw_line(
            now_x,
            track.top - 3.0,
            now_x,
            track.bottom + 3.0,
            1.35,
            (0.98, 0.99, 1.0, 0.88 * a),
        );
        self.surface.fill_ellipse(
            now_x,
            track.top - 3.5,
            2.6,
            2.6,
            (accent.0, accent.1, accent.2, 0.98 * a),
        );

        // Axis labels below track
        let lbl_y = track.bottom + 10.0;
        self.surface.draw_text_themed(
            cfg,
            "12:00 AM",
            &self.fmt_tiny,
            rect_f(track.left, lbl_y, 70.0, 14.0),
            (0.60, 0.65, 0.74, 0.84 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            "12:00 PM",
            &self.fmt_tiny_center,
            rect_f(track.left + tw * 0.5 - 35.0, lbl_y, 70.0, 14.0),
            (0.60, 0.65, 0.74, 0.80 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            "Now",
            &self.fmt_tiny_right,
            rect_f(track.right - 48.0, lbl_y, 48.0, 14.0),
            (0.86, 0.90, 0.96, 0.92 * a),
        );
    }

    fn draw_flame_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        // Minimal geometric flame glyph (outer teardrop + warm inner core)
        self.surface.fill_ellipse(cx, cy + 1.6, 3.2, 3.6, col);
        self.surface.fill_triangle(
            (cx - 2.8, cy + 0.5),
            (cx + 2.8, cy + 0.5),
            (cx + 0.2, cy - 5.2),
            col,
        );
        self.surface.fill_ellipse(
            cx,
            cy + 2.4,
            1.4,
            1.8,
            (1.0, 0.88, 0.62, col.3),
        );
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
    fn ai_providers_have_only_claude_and_chatgpt_zero_antigravity() {
        assert_eq!(AiProvider::ALL.len(), 2);
        assert_eq!(AiProvider::ALL, [AiProvider::Claude, AiProvider::Codex]);
        assert_eq!(provider_tab_label(AiProvider::Claude), "Claude");
        assert_eq!(provider_tab_label(AiProvider::Codex), "ChatGPT");
        for p in AiProvider::ALL {
            assert!(!p.key().eq_ignore_ascii_case("antigravity"));
            assert!(!provider_tab_label(p).eq_ignore_ascii_case("antigravity"));
        }
    }

    #[test]
    fn ai_layout_bounds_and_switcher_hit_testing_fit_cleanly() {
        assert!(DETAIL_W <= ISLAND_HOST_W as f32);
        assert!(TOP_MARGIN + AI_EXPANDED_H <= ISLAND_HOST_H as f32);

        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let pill = rect_f(x0, y0, DETAIL_W, AI_EXPANDED_H);

        // Header geometry with working project + streak
        let hdr = ai_header_layout(x0, y0, DETAIL_W, true, Some("ChalzDock"));
        let back_r = detail_header_back_rect(x0, y0);
        let working_r = hdr.working_r.expect("working badge fits at DETAIL_W");
        assert!(back_r.right < hdr.switcher_trough_r.left);
        assert!(hdr.provider_pills[0].right < hdr.provider_pills[1].left);
        assert!(hdr.switcher_trough_r.right < working_r.left);
        assert!(working_r.right < hdr.streak_r.left);
        assert!(hdr.streak_r.right < hdr.refresh_r.left);
        assert!(hdr.refresh_r.right < hdr.more_r.left);
        assert!(hdr.more_r.right < hdr.settings_r.left);

        // Bento geometry (both collapsed and expanded account bar fit inside AI_EXPANDED_H)
        for account_open in [false, true] {
            let layout = ai_bento_layout(x0, content_y, DETAIL_W, account_open);
            assert_eq!(layout.account_bar_r.is_some(), account_open);
            if let Some(bar) = layout.account_bar_r {
                assert!(bar.top >= content_y);
                assert!(bar.bottom < layout.kpi_cards[0].top);
            }
            for i in 0..4 {
                assert!(layout.kpi_cards[i].left >= x0 + 12.0);
                assert!(layout.kpi_cards[i].right <= x0 + DETAIL_W - 12.0 + 0.5);
                if i < 3 {
                    assert!(layout.kpi_cards[i].right < layout.kpi_cards[i + 1].left);
                }
            }
            assert!(layout.kpi_cards[0].bottom < layout.activity_card.top);
            assert!(layout.activity_card.bottom < layout.quota_card.top);
            assert!(layout.quota_card.right < layout.today_card.left);
            // 现行 AI 页只绘制四张余额卡 + API Key 卡片，需完整落在 AI_EXPANDED_H 内
            assert!(CONTENT_TOP_OFFSET + 86.0 + 76.0 + 14.0 <= AI_EXPANDED_H);
            for i in 0..3 {
                assert!(layout.range_segs[i].right < layout.range_segs[i + 1].left);
            }
        }

        // Hit testing: Claude/ChatGPT provider switcher, 1D/7D/1M/1Y range, and account bar toggle
        let layout = ai_bento_layout(x0, content_y, DETAIL_W, false);
        let mut hits = vec![
            HitBox {
                rect: hdr.provider_pills[0],
                target: HitTarget::SelectAiProvider(0),
            },
            HitBox {
                rect: hdr.provider_pills[1],
                target: HitTarget::SelectAiProvider(1),
            },
            HitBox {
                rect: hdr.more_r,
                target: HitTarget::AiToggleAccountBar,
            },
        ];
        for (i, r) in AiActivityRange::ALL.into_iter().enumerate() {
            hits.push(HitBox {
                rect: layout.range_segs[i],
                target: HitTarget::AiSetActivityRange(r),
            });
        }

        assert!(matches!(
            resolve_island_click(
                (hdr.provider_pills[0].left + hdr.provider_pills[0].right) * 0.5,
                (hdr.provider_pills[0].top + hdr.provider_pills[0].bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::SelectAiProvider(0))
        ));
        assert!(matches!(
            resolve_island_click(
                (hdr.provider_pills[1].left + hdr.provider_pills[1].right) * 0.5,
                (hdr.provider_pills[1].top + hdr.provider_pills[1].bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::SelectAiProvider(1))
        ));
        assert!(matches!(
            resolve_island_click(
                (hdr.more_r.left + hdr.more_r.right) * 0.5,
                (hdr.more_r.top + hdr.more_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::AiToggleAccountBar)
        ));
        for (i, expected) in AiActivityRange::ALL.into_iter().enumerate() {
            let sr = layout.range_segs[i];
            assert!(matches!(
                resolve_island_click(
                    (sr.left + sr.right) * 0.5,
                    (sr.top + sr.bottom) * 0.5,
                    true,
                    false,
                    false,
                    pill,
                    &hits
                ),
                Some(HitTarget::AiSetActivityRange(r)) if r == expected
            ));
        }
    }

    #[test]
    fn ai_token_spend_count_and_delta_formatting() {
        assert_eq!(format_compact_tokens(0), "0");
        assert_eq!(format_compact_tokens(950), "950");
        assert_eq!(format_compact_tokens(1_250), "1.2K");
        assert_eq!(format_compact_tokens(420_000), "420K");
        assert_eq!(format_compact_tokens(77_700_000), "77.7M");
        assert_eq!(format_compact_tokens(1_500_000_000), "1.5B");

        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(1_428), "1,428");
        assert_eq!(format_count(1_234_567), "1,234,567");

        assert_eq!(format_spend_usd(0.0), "$0.00");
        assert_eq!(format_spend_usd(0.002), "$0.00");
        assert_eq!(format_spend_usd(12.345), "$12.35");

        let (up_lbl, _) = format_delta_badge(Some(62)).unwrap();
        assert_eq!(up_lbl, "\u{2197} 62%");
        let (dn_lbl, _) = format_delta_badge(Some(-29)).unwrap();
        assert_eq!(dn_lbl, "\u{2198} 29%");
        assert!(format_delta_badge(None).is_none());

        assert_eq!(format_active_summary(0, 0), "No runs yet today");
        assert_eq!(format_active_summary(45, 1), "45m active \u{00B7} 1 run");
        assert_eq!(format_active_summary(138, 4), "2h 18m active \u{00B7} 4 runs");
    }

    #[test]
    fn ai_layout_survives_narrow_animated_collapse_widths_without_panic() {
        let long_project = Some("super-long-monorepo-workspace-project-name");
        for w in [0.0_f32, 78.0, 180.0, 308.0, 660.0] {
            let x0 = (ISLAND_HOST_W as f32 - w) * 0.5;
            let hdr = ai_header_layout(x0, TOP_MARGIN, w, true, long_project);
            if w < 480.0 {
                assert!(
                    hdr.working_r.is_none(),
                    "narrow animated width {w} must omit working badge instead of panicking"
                );
            } else {
                let wr = hdr.working_r.expect("working badge should render at full width");
                assert!(wr.right - wr.left >= 96.0);
                assert!(wr.left >= hdr.switcher_trough_r.right);
                assert!(wr.right <= hdr.streak_r.left);
            }
            let _ = ai_bento_layout(x0, TOP_MARGIN + CONTENT_TOP_OFFSET, w, false);
            let _ = ai_bento_layout(x0, TOP_MARGIN + CONTENT_TOP_OFFSET, w, true);
        }
    }

    #[test]
    fn quota_header_label_matches_actual_window_and_never_mislabels_weekly_as_5h() {
        use crate::ai::quota::QuotaWindow;

        let empty = ProviderUsageState::default();
        assert_eq!(primary_quota_header_label(&empty), "QUOTA");

        let session_5h = ProviderUsageState {
            windows: vec![QuotaWindow {
                group: None,
                label: "5-hour session".into(),
                used: 0.4,
                reset_text: "2h left".into(),
            }],
            ..Default::default()
        };
        assert_eq!(primary_quota_header_label(&session_5h), "SESSION \u{00B7} 5H");

        let weekly_only = ProviderUsageState {
            windows: vec![QuotaWindow {
                group: None,
                label: "Weekly limit".into(),
                used: 0.25,
                reset_text: "4d left".into(),
            }],
            ..Default::default()
        };
        let weekly_lbl = primary_quota_header_label(&weekly_only);
        assert_eq!(weekly_lbl, "WEEKLY QUOTA");
        assert!(!weekly_lbl.contains("5H"));

        let seven_day_only = ProviderUsageState {
            windows: vec![QuotaWindow {
                group: None,
                label: "7-day all models".into(),
                used: 0.5,
                reset_text: "".into(),
            }],
            ..Default::default()
        };
        assert_eq!(primary_quota_header_label(&seven_day_only), "WEEKLY QUOTA");

        let fifteen_h = ProviderUsageState {
            windows: vec![QuotaWindow {
                group: None,
                label: "15h".into(),
                used: 0.2,
                reset_text: "".into(),
            }],
            ..Default::default()
        };
        assert_eq!(primary_quota_header_label(&fifteen_h), "15H");

        let fourteen_d = ProviderUsageState {
            windows: vec![QuotaWindow {
                group: None,
                label: "14d".into(),
                used: 0.3,
                reset_text: "".into(),
            }],
            ..Default::default()
        };
        assert_eq!(primary_quota_header_label(&fourteen_d), "14D");

        let custom = ProviderUsageState {
            windows: vec![QuotaWindow {
                group: None,
                label: "Monthly credits".into(),
                used: 0.1,
                reset_text: "".into(),
            }],
            ..Default::default()
        };
        assert_eq!(primary_quota_header_label(&custom), "MONTHLY CREDITS");
    }
}
