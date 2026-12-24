use super::{
    detail_header_settings_rect, DynamicIslandView, HitBox, HitTarget, IslandAction,
    DETAIL_HEADER_H, DETAIL_HEADER_TOP,
};
use crate::config::AppConfig;
use crate::gfx::dcomp::{point_in_rect, rect_f, GfxContext, GlassButtonStyle};
use crate::shell::icons::{extract_icon, RawIcon};
use crate::sys::screentime::{AppCategory, AppUsageRow, ScreenTimeBarBucket, ScreenTimeRange};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::mpsc;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

pub(super) const SCREENTIME_EXPANDED_H: f32 = 432.0;
pub(super) const SCREENTIME_VISIBLE_APPS: usize = 6;
const MAX_CACHED_APP_ICONS: usize = 64;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;

/// Returns `Some([X, ':', '\\', 0])` only for plain ASCII drive-letter paths (`X:\...`).
/// Rejects UNC (`\\server\share`), forward-slash UNC (`//server/share`), extended device/UNC
/// prefixes (`\\?\`, `\\.\`), and relative paths so icon extraction never touches network shares.
fn local_drive_root_wide(path: &str) -> Option<[u16; 4]> {
    let bytes = path.as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    if path.starts_with(r"\\") || path.starts_with("//") {
        return None;
    }
    let drive = bytes[0];
    if !drive.is_ascii_alphabetic() || bytes[1] != b':' || (bytes[2] != b'\\' && bytes[2] != b'/') {
        return None;
    }
    Some([u16::from(drive.to_ascii_uppercase()), u16::from(b':'), u16::from(b'\\'), 0])
}

/// Validates that `path` points to a local fixed or removable drive (never UNC/remote/device).
pub(super) fn is_local_icon_path(path: &str) -> bool {
    let Some(root) = local_drive_root_wide(path) else {
        return false;
    };
    let drive_type = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    matches!(drive_type, DRIVE_FIXED | DRIVE_REMOVABLE)
}

fn is_ordinary_file_attrs(attrs: u32) -> bool {
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0
}

/// Validates a canonicalized Windows path (which may carry a `\\?\` verbatim prefix)
/// still resolves to a local fixed/removable drive (rejecting `\\?\UNC\...`).
fn canonical_path_stays_local(canonical: &Path) -> bool {
    let Some(s) = canonical.to_str() else {
        return false;
    };
    let normalized = s.strip_prefix(r"\\?\").unwrap_or(s);
    is_local_icon_path(normalized)
}

/// Worker-only check (never called on the UI thread): validates local drive syntax,
/// walks the target file and all ancestor directories below the drive root rejecting any
/// `FILE_ATTRIBUTE_REPARSE_POINT` (symlinks/junctions/mount points) or unreadable metadata
/// (fail-closed), and confirms canonical resolution stays on a local fixed/removable drive.
fn is_safe_local_icon_target(path: &str) -> bool {
    if !is_local_icon_path(path) {
        return false;
    }
    let target = Path::new(path);
    // Validate every ancestor directory from root to leaf BEFORE querying the leaf,
    // so a directory symlink targeting a UNC share cannot trigger network access.
    let mut ancestors: Vec<&Path> = target
        .ancestors()
        .skip(1)
        .take_while(|p| p.parent().is_some())
        .collect();
    ancestors.reverse();
    for ancestor in ancestors {
        let Ok(meta) = fs::symlink_metadata(ancestor) else {
            return false;
        };
        if !meta.is_dir() || !is_ordinary_file_attrs(meta.file_attributes()) {
            return false;
        }
    }
    let Ok(leaf_meta) = fs::symlink_metadata(target) else {
        return false;
    };
    if !leaf_meta.is_file() || !is_ordinary_file_attrs(leaf_meta.file_attributes()) {
        return false;
    }
    let Ok(canonical) = fs::canonicalize(target) else {
        return false;
    };
    canonical_path_stays_local(&canonical)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MostUsedMode {
    #[default]
    Apps,
    Types,
}

/// Non-blocking off-thread app icon cache keyed by `exe_path`.
/// Never touches disk or Shell COM on the UI thread during `render()`.
pub(super) struct ScreenTimeIconCache {
    tx: Option<mpsc::Sender<String>>,
    rx: Option<mpsc::Receiver<(String, Option<RawIcon>)>>,
    requested: HashSet<String>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap1>>,
}

impl ScreenTimeIconCache {
    pub fn new() -> Self {
        Self {
            tx: None,
            rx: None,
            requested: HashSet::new(),
            bitmaps: HashMap::new(),
        }
    }

    fn ensure_worker(&mut self) {
        if self.tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<String>();
        let (res_tx, res_rx) = mpsc::channel::<(String, Option<RawIcon>)>();
        let spawned = std::thread::Builder::new()
            .name("st-icon-loader".into())
            .spawn(move || {
                let com_ok =
                    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                while let Ok(path) = req_rx.recv() {
                    let raw = if is_safe_local_icon_target(&path) {
                        extract_icon(&path, 32)
                    } else {
                        None
                    };
                    if res_tx.send((path, raw)).is_err() {
                        break;
                    }
                }
                if com_ok {
                    unsafe { CoUninitialize() };
                }
            });
        if spawned.is_ok() {
            self.tx = Some(req_tx);
            self.rx = Some(res_rx);
        }
    }

    /// Drains any completed icon extractions from the worker and queues newly visible `exe_path`s.
    /// Returns `true` if any new bitmap became available (caller should mark `render_dirty`).
    pub fn sync_for_rows(
        &mut self,
        gfx: &GfxContext,
        dc: &ID2D1DeviceContext,
        rows: &[AppUsageRow],
    ) -> bool {
        let mut updated = false;
        if let Some(rx) = &self.rx {
            while let Ok((path, raw)) = rx.try_recv() {
                let bmp = raw.and_then(|icon| {
                    if icon.width == 0
                        || icon.height == 0
                        || icon.bgra.len() != (icon.width as usize) * (icon.height as usize) * 4
                    {
                        return None;
                    }
                    gfx.load_bitmap_from_bgra(dc, icon.width, icon.height, &icon.bgra)
                        .ok()
                });
                self.bitmaps.insert(path, bmp);
                updated = true;
            }
        }

        for row in rows.iter().take(16) {
            if !is_local_icon_path(&row.exe_path)
                || self.requested.contains(&row.exe_path)
                || self.requested.len() >= MAX_CACHED_APP_ICONS
            {
                continue;
            }
            self.ensure_worker();
            if let Some(tx) = &self.tx {
                if tx.send(row.exe_path.clone()).is_ok() {
                    self.requested.insert(row.exe_path.clone());
                }
            }
        }

        updated
    }

    pub fn get(&self, exe_path: &str) -> Option<&ID2D1Bitmap1> {
        self.bitmaps.get(exe_path).and_then(|opt| opt.as_ref())
    }
}

pub(super) fn category_rgb(cat: AppCategory) -> (f32, f32, f32) {
    match cat {
        AppCategory::Productivity => (6.0 / 255.0, 182.0 / 255.0, 212.0 / 255.0), // Teal #06B6D4
        AppCategory::Social => (46.0 / 255.0, 144.0 / 255.0, 250.0 / 255.0),      // Blue #2E90FA
        AppCategory::Browsing => (168.0 / 255.0, 85.0 / 255.0, 247.0 / 255.0),    // Purple #A855F7
        AppCategory::Entertainment => (249.0 / 255.0, 115.0 / 255.0, 22.0 / 255.0), // Amber #F97316
        AppCategory::Other => (113.0 / 255.0, 113.0 / 255.0, 122.0 / 255.0),      // Zinc #71717A
    }
}

pub(super) fn format_duration_short(secs: u64) -> String {
    if secs == 0 {
        return "0m".to_string();
    }
    if secs < 60 {
        return "<1m".to_string();
    }
    let total_mins = secs / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours == 0 {
        format!("{mins}m")
    } else if mins == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {mins}m")
    }
}

pub(super) fn format_hub_screentime_subtitle(enabled: bool, today_secs: u64) -> String {
    if !enabled {
        "Paused".to_string()
    } else if today_secs == 0 {
        "0m today".to_string()
    } else {
        format!("{} today", format_duration_short(today_secs))
    }
}

pub(super) fn format_hour_window(hour: usize) -> String {
    fn fmt_h(h: usize) -> String {
        let h24 = h % 24;
        let h12 = (h24 + 11) % 12 + 1;
        let suffix = if h24 < 12 { "AM" } else { "PM" };
        format!("{h12} {suffix}")
    }
    format!("{} \u{2013} {}", fmt_h(hour), fmt_h(hour + 1))
}

pub(super) fn format_bucket_header(
    range: ScreenTimeRange,
    idx: usize,
    bucket: &ScreenTimeBarBucket,
) -> String {
    match range {
        ScreenTimeRange::Day => format_hour_window(idx),
        ScreenTimeRange::Week => bucket.label.clone(),
        ScreenTimeRange::Month => format!("Day {}", bucket.label),
    }
}

pub(super) fn nice_y_ceiling_secs(range: ScreenTimeRange, max_bucket_secs: u64) -> u64 {
    if range == ScreenTimeRange::Day {
        return if max_bucket_secs <= 1800 {
            1800 // 30m ceiling when light
        } else {
            3600 // 60m hourly cap
        };
    }
    const STEPS: [u64; 9] = [
        1800,  // 30m
        3600,  // 1h
        7200,  // 2h
        14400, // 4h
        21600, // 6h
        28800, // 8h
        43200, // 12h
        57600, // 16h
        86400, // 24h
    ];
    STEPS
        .into_iter()
        .find(|&s| s >= max_bucket_secs)
        .unwrap_or(86400)
}

pub(super) fn format_axis_label(secs: u64) -> String {
    if secs == 0 {
        "0".to_string()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else {
        format!("{:.1}h", secs as f64 / 3600.0)
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScreenTimeHeaderControls {
    pub pager_r: D2D_RECT_F,
    pub prev_r: D2D_RECT_F,
    pub next_r: D2D_RECT_F,
    pub range_trough_r: D2D_RECT_F,
    pub range_segs: [D2D_RECT_F; 3],
    #[cfg(test)]
    pub settings_r: D2D_RECT_F,
}

pub(super) fn screentime_header_controls(x0: f32, y0: f32, w: f32) -> ScreenTimeHeaderControls {
    let settings_r = detail_header_settings_rect(x0, y0, w);
    let pill_h = 26.0;
    let pill_y = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - pill_h) * 0.5;

    let range_w = 152.0;
    let range_trough_r = rect_f(settings_r.left - 8.0 - range_w, pill_y, range_w, pill_h);
    let pad = 2.5;
    let seg_gap = 2.0;
    let seg_w = (range_w - pad * 2.0 - seg_gap * 2.0) / 3.0;
    let seg_h = pill_h - pad * 2.0;
    let range_segs = std::array::from_fn(|idx| {
        rect_f(
            range_trough_r.left + pad + idx as f32 * (seg_w + seg_gap),
            range_trough_r.top + pad,
            seg_w,
            seg_h,
        )
    });

    let pager_w = 152.0;
    let pager_r = rect_f(range_trough_r.left - 8.0 - pager_w, pill_y, pager_w, pill_h);
    let nav_w = 24.0;
    let prev_r = rect_f(pager_r.left, pager_r.top, nav_w, pill_h);
    let next_r = rect_f(pager_r.right - nav_w, pager_r.top, nav_w, pill_h);

    ScreenTimeHeaderControls {
        pager_r,
        prev_r,
        next_r,
        range_trough_r,
        range_segs,
        #[cfg(test)]
        settings_r,
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScreenTimeBentoLayout {
    pub chart_card: D2D_RECT_F,
    pub plot_rect: D2D_RECT_F,
    pub kpi_cards: [D2D_RECT_F; 3],
    pub most_used_card: D2D_RECT_F,
    pub mode_trough_r: D2D_RECT_F,
    pub mode_segs: [D2D_RECT_F; 2],
    pub list_area: D2D_RECT_F,
    pub resume_btn_r: D2D_RECT_F,
}

pub(super) fn screentime_bento_layout(x0: f32, content_y: f32, w: f32) -> ScreenTimeBentoLayout {
    let pad = 14.0;
    let col_gap = 10.0;
    let row_gap = 8.0;
    let inner_x = x0 + pad;
    let inner_y = content_y + 2.0;
    let inner_w = (w - pad * 2.0).max(320.0);
    let total_h = 368.0; // content_y (50) + 2 + 368 + 12 = 432

    let left_w = ((inner_w - col_gap) * 0.614).round();
    let right_w = (inner_w - col_gap - left_w).max(160.0);

    let kpi_h = 82.0;
    let chart_h = total_h - kpi_h - row_gap;
    let chart_card = rect_f(inner_x, inner_y, left_w, chart_h);
    let plot_rect = rect_f(
        chart_card.left + 12.0,
        chart_card.top + 60.0,
        (chart_card.right - chart_card.left - 46.0).max(120.0),
        (chart_card.bottom - chart_card.top - 104.0).max(80.0),
    );

    let kpi_y = chart_card.bottom + row_gap;
    let kpi_w = (left_w - row_gap * 2.0) / 3.0;
    let kpi_cards = [
        rect_f(inner_x, kpi_y, kpi_w, kpi_h),
        rect_f(inner_x + (kpi_w + row_gap), kpi_y, kpi_w, kpi_h),
        rect_f(inner_x + (kpi_w + row_gap) * 2.0, kpi_y, kpi_w, kpi_h),
    ];

    let most_used_card = rect_f(chart_card.right + col_gap, inner_y, right_w, total_h);
    let mode_w = 96.0;
    let mode_h = 22.0;
    let mode_trough_r = rect_f(
        most_used_card.right - 10.0 - mode_w,
        most_used_card.top + 8.0,
        mode_w,
        mode_h,
    );
    let mpad = 2.0;
    let mgap = 2.0;
    let mseg_w = (mode_w - mpad * 2.0 - mgap) * 0.5;
    let mseg_h = mode_h - mpad * 2.0;
    let mode_segs = [
        rect_f(mode_trough_r.left + mpad, mode_trough_r.top + mpad, mseg_w, mseg_h),
        rect_f(
            mode_trough_r.left + mpad + mseg_w + mgap,
            mode_trough_r.top + mpad,
            mseg_w,
            mseg_h,
        ),
    ];

    let list_area = rect_f(
        most_used_card.left + 10.0,
        most_used_card.top + 40.0,
        (most_used_card.right - most_used_card.left - 20.0).max(80.0),
        (most_used_card.bottom - most_used_card.top - 50.0).max(120.0),
    );

    let resume_w = 132.0;
    let resume_h = 30.0;
    let resume_btn_r = rect_f(
        (plot_rect.left + plot_rect.right - resume_w) * 0.5,
        (plot_rect.top + plot_rect.bottom) * 0.5 + 14.0,
        resume_w,
        resume_h,
    );

    ScreenTimeBentoLayout {
        chart_card,
        plot_rect,
        kpi_cards,
        most_used_card,
        mode_trough_r,
        mode_segs,
        list_area,
        resume_btn_r,
    }
}

pub(super) fn hovered_bar_index(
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

pub(super) fn app_monogram(display_name: &str) -> String {
    let mut chars = display_name
        .chars()
        .filter(|c| c.is_alphanumeric());
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    match first {
        Some(ch) => ch.to_string(),
        None => "A".to_string(),
    }
}

impl DynamicIslandView {
    pub(super) fn draw_hourglass_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        // Top and bottom caps
        self.surface
            .draw_line(cx - 4.4 * s, cy - 5.4 * s, cx + 4.4 * s, cy - 5.4 * s, 1.4, col);
        self.surface
            .draw_line(cx - 4.4 * s, cy + 5.4 * s, cx + 4.4 * s, cy + 5.4 * s, 1.4, col);
        // X-shaped hourglass waist
        self.surface
            .draw_line(cx - 3.6 * s, cy - 5.2 * s, cx + 3.6 * s, cy + 5.2 * s, 1.35, col);
        self.surface
            .draw_line(cx + 3.6 * s, cy - 5.2 * s, cx - 3.6 * s, cy + 5.2 * s, 1.35, col);
        // Subtle sand dot at bottom
        self.surface
            .fill_ellipse(cx, cy + 3.2 * s, 1.3 * s, 1.0 * s, col);
    }

    pub(super) fn draw_screentime_header_right(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let ctrls = screentime_header_controls(x0, y0, w);
        let can_prev = self.screentime_data.can_go_prev;
        let can_next = self.screentime_data.can_go_next;
        let date_label = if self.screentime_data.date_label.is_empty() {
            "Today"
        } else {
            self.screentime_data.date_label.as_str()
        };

        // 1. Date pager pill: < [date_label] >
        self.draw_glass_plate(ctrls.pager_r, 13.0, a, 0.28);

        let prev_hov = can_prev
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, ctrls.prev_r));
        if prev_hov {
            self.surface.fill_rounded_rect(
                ctrls.prev_r,
                13.0,
                (1.0, 1.0, 1.0, 0.10 * a),
            );
        }
        let pcx = (ctrls.prev_r.left + ctrls.prev_r.right) * 0.5;
        let pcy = (ctrls.prev_r.top + ctrls.prev_r.bottom) * 0.5;
        let prev_col = (
            0.90,
            0.93,
            0.98,
            if can_prev {
                if prev_hov { 1.0 } else { 0.86 }
            } else {
                0.24
            } * a,
        );
        self.surface
            .draw_line(pcx + 1.8, pcy - 3.6, pcx - 2.0, pcy, 1.45, prev_col);
        self.surface
            .draw_line(pcx - 2.0, pcy, pcx + 1.8, pcy + 3.6, 1.45, prev_col);
        if can_prev {
            self.hits.push(HitBox {
                rect: ctrls.prev_r,
                target: HitTarget::ScreenTimeStepOffset(-1),
            });
        }

        let label_r = rect_f(
            ctrls.prev_r.right,
            ctrls.pager_r.top,
            (ctrls.next_r.left - ctrls.prev_r.right).max(40.0),
            ctrls.pager_r.bottom - ctrls.pager_r.top,
        );
        self.surface.draw_text_themed(
            cfg,
            date_label,
            &self.fmt_tiny_center,
            label_r,
            (0.95, 0.96, 0.99, 0.96 * a),
        );

        let next_hov = can_next
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, ctrls.next_r));
        if next_hov {
            self.surface.fill_rounded_rect(
                ctrls.next_r,
                13.0,
                (1.0, 1.0, 1.0, 0.10 * a),
            );
        }
        let ncx = (ctrls.next_r.left + ctrls.next_r.right) * 0.5;
        let ncy = (ctrls.next_r.top + ctrls.next_r.bottom) * 0.5;
        let next_col = (
            0.90,
            0.93,
            0.98,
            if can_next {
                if next_hov { 1.0 } else { 0.86 }
            } else {
                0.24
            } * a,
        );
        self.surface
            .draw_line(ncx - 1.8, ncy - 3.6, ncx + 2.0, ncy, 1.45, next_col);
        self.surface
            .draw_line(ncx + 2.0, ncy, ncx - 1.8, ncy + 3.6, 1.45, next_col);
        if can_next {
            self.hits.push(HitBox {
                rect: ctrls.next_r,
                target: HitTarget::ScreenTimeStepOffset(1),
            });
        }

        // 2. Day | Week | Month monochrome platinum segmented pill
        self.draw_glass_plate(ctrls.range_trough_r, 13.0, a, 0.28);
        for (idx, range) in ScreenTimeRange::ALL.into_iter().enumerate() {
            let sr = ctrls.range_segs[idx];
            let active = self.screentime_range == range;
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, sr));
            if active {
                self.surface.draw_glass_button_capsule(
                    cfg,
                    sr,
                    10.5,
                    GlassButtonStyle::LightGlass,
                    if hov { 0.5 } else { 0.0 },
                    0.0,
                    a,
                );
            } else if hov {
                self.surface
                    .fill_rounded_rect(sr, 10.5, (1.0, 1.0, 1.0, 0.09 * a));
            }
            let text_col = if active {
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a)
            } else {
                (0.84, 0.87, 0.93, if hov { 0.98 } else { 0.78 } * a)
            };
            self.surface
                .draw_text(range.label(), &self.fmt_tiny_center, sr, text_col);
            self.hits.push(HitBox {
                rect: sr,
                target: HitTarget::ScreenTimeSetRange(range),
            });
        }
    }

    pub(super) fn draw_expanded_screentime(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let layout = screentime_bento_layout(x0, content_y, w);
        let enabled = cfg.screen_time_enabled;

        // Left Column Top: Stacked Bar Chart Card
        self.draw_screentime_chart_card(cfg, &layout, enabled, a);

        // Left Column Bottom: 3 Mini KPI Cards (Unlocks, App switches, Longest focus)
        self.draw_screentime_kpis(cfg, &layout, a);

        // Right Column: Most Used (Apps | Types)
        self.draw_screentime_most_used_card(cfg, &layout, enabled, a);
    }

    fn draw_screentime_chart_card(
        &mut self,
        cfg: &AppConfig,
        layout: &ScreenTimeBentoLayout,
        enabled: bool,
        a: f32,
    ) {
        let card = layout.chart_card;
        let pr = layout.plot_rect;
        self.draw_glass_plate(card, 14.0, a, 0.36);

        let data = &self.screentime_data;
        let range = self.screentime_range;
        let hovered = if enabled {
            hovered_bar_index(pr, self.mouse_pos, data.buckets.len())
        } else {
            None
        };

        // Top-left header label + big 22pt duration readout
        let (hdr_label, readout_secs) = if let Some(idx) = hovered {
            let b = &data.buckets[idx];
            (format_bucket_header(range, idx, b), b.total_secs)
        } else {
            let period_lbl = if data.date_label.is_empty() {
                "Today".to_string()
            } else {
                data.date_label.clone()
            };
            (period_lbl, data.total_secs)
        };

        self.surface.draw_text_themed(
            cfg,
            &hdr_label,
            &self.fmt_tiny,
            rect_f(card.left + 12.0, card.top + 10.0, 220.0, 14.0),
            (0.66, 0.70, 0.78, 0.92 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            &format_duration_short(readout_secs),
            &self.fmt_kpi,
            rect_f(card.left + 12.0, card.top + 25.0, 180.0, 28.0),
            (0.97, 0.98, 1.0, 0.98 * a),
        );

        // Right-aligned status / hovered tag
        let right_note = if !enabled {
            "Paused".to_string()
        } else if hovered.is_some() {
            "Selected bucket".to_string()
        } else {
            format!("{} total", range.label())
        };
        self.surface.draw_text_themed(
            cfg,
            &right_note,
            &self.fmt_tiny_right,
            rect_f(card.right - 120.0, card.top + 10.0, 108.0, 14.0),
            (0.60, 0.65, 0.74, 0.84 * a),
        );

        // Plot Y-axis ceiling & horizontal hairlines
        let max_bucket = data
            .buckets
            .iter()
            .map(|b| b.total_secs)
            .max()
            .unwrap_or(0);
        let y_ceil = nice_y_ceiling_secs(range, max_bucket).max(1);
        let ph = (pr.bottom - pr.top).max(1.0);
        let pw = (pr.right - pr.left).max(1.0);

        for (step, frac) in [(0, 1.0_f32), (1, 0.5_f32), (2, 0.0_f32)] {
            let gy = pr.top + ph * frac;
            self.surface
                .draw_line(pr.left, gy, pr.right, gy, 0.75, (1.0, 1.0, 1.0, 0.06 * a));
            let val_secs = match step {
                0 => 0,
                1 => y_ceil / 2,
                _ => y_ceil,
            };
            self.surface.draw_text_themed(
                cfg,
                &format_axis_label(val_secs),
                &self.fmt_micro,
                rect_f(pr.right + 4.0, gy - 6.0, 28.0, 12.0),
                (0.58, 0.63, 0.72, 0.82 * a),
            );
        }

        if !enabled {
            // Paused empty state with quick Resume button
            self.surface.draw_text_themed(
                cfg,
                "Screen Time paused",
                &self.fmt_title,
                rect_f(pr.left, pr.top + ph * 0.5 - 24.0, pw, 20.0),
                (0.86, 0.89, 0.95, 0.92 * a),
            );
            let btn = layout.resume_btn_r;
            let btn_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, btn));
            self.surface.draw_glass_button_capsule(
                cfg,
                btn,
                15.0,
                GlassButtonStyle::LightGlass,
                if btn_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.draw_text(
                "Resume Tracking",
                &self.fmt_center,
                btn,
                (20.0 / 255.0, 22.0 / 255.0, 27.0 / 255.0, a),
            );
            self.hits.push(HitBox {
                rect: btn,
                target: HitTarget::External(IslandAction::EnableScreenTime),
            });
        } else if data.total_secs == 0 {
            let empty_msg = if self.screentime_offset < 0 {
                "No activity recorded for this period"
            } else {
                "Tracking active apps..."
            };
            self.surface.draw_text_themed(
                cfg,
                empty_msg,
                &self.fmt_sub_center,
                rect_f(pr.left, pr.top + ph * 0.5 - 10.0, pw, 20.0),
                (0.64, 0.68, 0.76, 0.84 * a),
            );
        } else if !data.buckets.is_empty() {
            let count = data.buckets.len();
            let slot_w = pw / count as f32;
            let bar_w = match count {
                1..=8 => (slot_w * 0.52).clamp(10.0, 26.0),
                9..=24 => (slot_w * 0.64).clamp(5.0, 10.0),
                _ => (slot_w * 0.66).clamp(4.0, 8.0),
            };
            let bar_r = (bar_w * 0.35).min(3.5);

            for (i, bucket) in data.buckets.iter().enumerate() {
                let slot_x = pr.left + i as f32 * slot_w;
                let bx = slot_x + (slot_w - bar_w) * 0.5;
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

                if bucket.total_secs == 0 {
                    // Subtle resting baseline tick
                    self.surface.fill_rounded_rect(
                        rect_f(bx, pr.bottom - 2.0, bar_w, 2.0),
                        1.0,
                        (1.0, 1.0, 1.0, 0.09 * dim * a),
                    );
                    continue;
                }

                let mut cur_bottom = pr.bottom;
                for cat in AppCategory::ALL {
                    let secs = bucket.by_category_secs[cat as usize];
                    if secs == 0 {
                        continue;
                    }
                    let seg_h = ((secs as f32 / y_ceil as f32) * ph)
                        .min(cur_bottom - pr.top)
                        .max(2.0);
                    let top = (cur_bottom - seg_h).max(pr.top);
                    let col = category_rgb(cat);
                    self.surface.fill_rounded_rect(
                        rect_f(bx, top, bar_w, (cur_bottom - top).max(1.5)),
                        bar_r,
                        (col.0, col.1, col.2, 0.94 * dim * a),
                    );
                    cur_bottom = top - 0.8;
                    if cur_bottom <= pr.top {
                        break;
                    }
                }
            }
        }

        // X-axis tick labels
        if !data.buckets.is_empty() {
            let count = data.buckets.len();
            let slot_w = pw / count as f32;
            let tick_y = pr.bottom + 4.0;
            match range {
                ScreenTimeRange::Day => {
                    for (idx, lbl) in [(0, "12a"), (6, "6a"), (12, "12p"), (18, "6p")] {
                        if idx < count {
                            let tx = pr.left + idx as f32 * slot_w;
                            self.surface.draw_text_themed(
                                cfg,
                                lbl,
                                &self.fmt_micro,
                                rect_f(tx - 6.0, tick_y, 28.0, 12.0),
                                (0.60, 0.65, 0.74, 0.84 * a),
                            );
                        }
                    }
                }
                ScreenTimeRange::Week => {
                    for (idx, bucket) in data.buckets.iter().enumerate() {
                        let tx = pr.left + idx as f32 * slot_w;
                        self.surface.draw_text_themed(
                            cfg,
                            &bucket.label,
                            &self.fmt_micro,
                            rect_f(tx, tick_y, slot_w, 12.0),
                            (0.60, 0.65, 0.74, 0.84 * a),
                        );
                    }
                }
                ScreenTimeRange::Month => {
                    for idx in (0..count).step_by(7) {
                        let tx = pr.left + idx as f32 * slot_w;
                        self.surface.draw_text_themed(
                            cfg,
                            &data.buckets[idx].label,
                            &self.fmt_micro,
                            rect_f(tx - 6.0, tick_y, 24.0, 12.0),
                            (0.60, 0.65, 0.74, 0.84 * a),
                        );
                    }
                }
            }
        }

        // Bottom 5-dot category legend row (proportional widths so full labels never truncate)
        let leg_y = card.bottom - 18.0;
        let avail_w = (card.right - card.left - 20.0).max(100.0);
        let weights = [84.0f32, 50.0, 66.0, 90.0, 46.0];
        let total_weight: f32 = weights.iter().sum();
        let mut lx = card.left + 10.0;
        for (idx, cat) in AppCategory::ALL.into_iter().enumerate() {
            let item_w = avail_w * (weights[idx] / total_weight);
            let col = category_rgb(cat);
            self.surface.fill_ellipse(
                lx + 3.0,
                leg_y + 6.0,
                2.5,
                2.5,
                (col.0, col.1, col.2, 0.95 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                cat.label(),
                &self.fmt_tiny,
                rect_f(lx + 8.0, leg_y, (item_w - 8.0).max(20.0), 13.0),
                (0.68, 0.72, 0.80, 0.86 * a),
            );
            lx += item_w;
        }
    }

    fn draw_screentime_kpis(
        &self,
        cfg: &AppConfig,
        layout: &ScreenTimeBentoLayout,
        a: f32,
    ) {
        let data = &self.screentime_data;
        let cards = layout.kpi_cards;

        // 1. Unlocks
        {
            let r = cards[0];
            self.draw_glass_plate(r, 13.0, a, 0.36);
            let ic = (0.70, 0.75, 0.84, 0.90 * a);
            self.draw_unlock_icon(r.left + 15.0, r.top + 15.0, ic);
            self.surface.draw_text_themed(
                cfg,
                "Unlocks",
                &self.fmt_tiny,
                rect_f(r.left + 25.0, r.top + 9.0, r.right - r.left - 32.0, 14.0),
                (0.66, 0.70, 0.78, 0.90 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &data.unlocks.to_string(),
                &self.fmt_kpi,
                rect_f(r.left + 11.0, r.top + 28.0, r.right - r.left - 22.0, 28.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
            let sub = if data.first_unlock_label.is_empty() {
                "No unlocks yet"
            } else {
                data.first_unlock_label.as_str()
            };
            self.surface.draw_text_themed(
                cfg,
                sub,
                &self.fmt_tiny,
                rect_f(r.left + 11.0, r.bottom - 20.0, r.right - r.left - 20.0, 14.0),
                (0.60, 0.65, 0.74, 0.85 * a),
            );
        }

        // 2. App switches
        {
            let r = cards[1];
            self.draw_glass_plate(r, 13.0, a, 0.36);
            let ic = (0.70, 0.75, 0.84, 0.90 * a);
            self.draw_switches_icon(r.left + 15.0, r.top + 15.0, ic);
            self.surface.draw_text_themed(
                cfg,
                "App switches",
                &self.fmt_tiny,
                rect_f(r.left + 25.0, r.top + 9.0, r.right - r.left - 32.0, 14.0),
                (0.66, 0.70, 0.78, 0.90 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &data.app_switches.to_string(),
                &self.fmt_kpi,
                rect_f(r.left + 11.0, r.top + 28.0, r.right - r.left - 22.0, 28.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
            let sub = if data.app_switches > 0 && data.switches_per_hour > 0.05 {
                format!("\u{2248} {:.0} per hour", data.switches_per_hour)
            } else {
                "\u{2014}".to_string()
            };
            self.surface.draw_text_themed(
                cfg,
                &sub,
                &self.fmt_tiny,
                rect_f(r.left + 11.0, r.bottom - 20.0, r.right - r.left - 20.0, 14.0),
                (0.60, 0.65, 0.74, 0.85 * a),
            );
        }

        // 3. Longest focus
        {
            let r = cards[2];
            self.draw_glass_plate(r, 13.0, a, 0.36);
            let ic = (0.70, 0.75, 0.84, 0.90 * a);
            self.draw_focus_ring_icon(r.left + 15.0, r.top + 15.0, ic);
            self.surface.draw_text_themed(
                cfg,
                "Longest focus",
                &self.fmt_tiny,
                rect_f(r.left + 25.0, r.top + 9.0, r.right - r.left - 32.0, 14.0),
                (0.66, 0.70, 0.78, 0.90 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &format_duration_short(data.longest_focus_secs),
                &self.fmt_kpi,
                rect_f(r.left + 11.0, r.top + 28.0, r.right - r.left - 22.0, 28.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
            let sub = if data.longest_focus_app.is_empty() {
                "\u{2014}"
            } else {
                data.longest_focus_app.as_str()
            };
            self.surface.draw_text_themed(
                cfg,
                sub,
                &self.fmt_tiny,
                rect_f(r.left + 11.0, r.bottom - 20.0, r.right - r.left - 20.0, 14.0),
                (0.60, 0.65, 0.74, 0.85 * a),
            );
        }
    }

    fn draw_screentime_most_used_card(
        &mut self,
        cfg: &AppConfig,
        layout: &ScreenTimeBentoLayout,
        enabled: bool,
        a: f32,
    ) {
        let card = layout.most_used_card;
        self.draw_glass_plate(card, 14.0, a, 0.36);

        self.surface.draw_text_themed(
            cfg,
            "MOST USED",
            &self.fmt_tiny,
            rect_f(card.left + 12.0, card.top + 12.0, 96.0, 14.0),
            (0.66, 0.70, 0.78, 0.92 * a),
        );

        // Apps | Types monochrome segmented pill
        self.draw_glass_plate(layout.mode_trough_r, 11.0, a, 0.28);
        for (idx, (mode, label)) in [
            (MostUsedMode::Apps, "Apps"),
            (MostUsedMode::Types, "Types"),
        ]
        .into_iter()
        .enumerate()
        {
            let sr = layout.mode_segs[idx];
            let active = self.screentime_most_used_mode == mode;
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
                label,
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
                target: HitTarget::ScreenTimeSetMostUsedMode(mode),
            });
        }

        let list_r = layout.list_area;
        let list_w = list_r.right - list_r.left;
        let list_h = list_r.bottom - list_r.top;

        if !enabled && self.screentime_data.total_secs == 0 {
            self.surface.draw_text_themed(
                cfg,
                "Tracking paused",
                &self.fmt_sub_center,
                rect_f(list_r.left, list_r.top + list_h * 0.45, list_w, 20.0),
                (0.62, 0.66, 0.74, 0.80 * a),
            );
            return;
        }

        match self.screentime_most_used_mode {
            MostUsedMode::Apps => {
                let apps = &self.screentime_data.top_apps;
                if apps.is_empty() {
                    self.surface.draw_text_themed(
                        cfg,
                        "No apps recorded yet",
                        &self.fmt_sub_center,
                        rect_f(list_r.left, list_r.top + list_h * 0.45, list_w, 20.0),
                        (0.62, 0.66, 0.74, 0.80 * a),
                    );
                    return;
                }
                let max_secs = apps[0].seconds.max(1);
                let max_scroll = apps.len().saturating_sub(SCREENTIME_VISIBLE_APPS);
                let start = self.screentime_scroll.min(max_scroll);
                let row_h = (list_h / SCREENTIME_VISIBLE_APPS as f32).min(52.0);

                for (vis_idx, row) in apps
                    .iter()
                    .skip(start)
                    .take(SCREENTIME_VISIBLE_APPS)
                    .enumerate()
                {
                    let ry = list_r.top + vis_idx as f32 * row_h;
                    let cat_col = category_rgb(row.category);

                    let label = if row.display_name.is_empty() {
                        row.exe_key.as_str()
                    } else {
                        row.display_name.as_str()
                    };

                    // 24x24 icon (cached off-thread bitmap or crisp vector squircle fallback)
                    let icon_r = rect_f(list_r.left, ry + 7.0, 24.0, 24.0);
                    if let Some(bmp) = self.screentime_icons.get(&row.exe_path) {
                        self.surface.draw_bitmap_rounded(bmp, icon_r, 6.0, a);
                    } else {
                        self.surface.fill_rounded_rect(
                            icon_r,
                            6.0,
                            (cat_col.0, cat_col.1, cat_col.2, 0.22 * a),
                        );
                        self.surface.stroke_rounded_rect(
                            icon_r,
                            6.0,
                            0.85,
                            (cat_col.0, cat_col.1, cat_col.2, 0.45 * a),
                        );
                        self.surface.draw_text(
                            &app_monogram(label),
                            &self.fmt_tiny_center,
                            icon_r,
                            (0.95, 0.96, 0.99, 0.94 * a),
                        );
                    }

                    let tx = icon_r.right + 8.0;
                    let avail_w = (list_r.right - tx - 4.0).max(60.0);
                    let dur_w = 48.0;
                    self.surface.draw_text_themed(
                        cfg,
                        label,
                        &self.fmt_sub,
                        rect_f(tx, ry + 5.0, (avail_w - dur_w - 4.0).max(36.0), 16.0),
                        (0.95, 0.96, 0.99, 0.96 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &format_duration_short(row.seconds),
                        &self.fmt_tiny_right,
                        rect_f(tx + avail_w - dur_w, ry + 6.0, dur_w, 15.0),
                        (0.72, 0.76, 0.84, 0.90 * a),
                    );

                    // Category-colored progress bar normalized to top app
                    let bar_y = ry + 26.0;
                    self.surface.fill_rounded_rect(
                        rect_f(tx, bar_y, avail_w, 4.0),
                        2.0,
                        (1.0, 1.0, 1.0, 0.10 * a),
                    );
                    let frac = (row.seconds as f32 / max_secs as f32).clamp(0.03, 1.0);
                    self.surface.fill_rounded_rect(
                        rect_f(tx, bar_y, (avail_w * frac).max(3.0), 4.0),
                        2.0,
                        (cat_col.0, cat_col.1, cat_col.2, 0.94 * a),
                    );
                }

                // Subtle scroll indicator thumb when > 6 apps
                if max_scroll > 0 {
                    let max_thumb = (list_h * 0.7).max(0.0).min(list_h);
                    let min_thumb = 24.0_f32.min(max_thumb);
                    let thumb_h = (list_h * (SCREENTIME_VISIBLE_APPS as f32 / apps.len() as f32))
                        .clamp(min_thumb, max_thumb);
                    let thumb_y = list_r.top
                        + (list_h - thumb_h) * (start as f32 / max_scroll as f32);
                    self.surface.fill_rounded_rect(
                        rect_f(card.right - 5.0, thumb_y, 2.2, thumb_h),
                        1.1,
                        (1.0, 1.0, 1.0, 0.24 * a),
                    );
                }
            }
            MostUsedMode::Types => {
                let cats = &self.screentime_data.by_category;
                let max_secs = cats.first().map_or(1, |c| c.seconds).max(1);
                let row_h = (list_h / 5.0).min(56.0);
                for (idx, row) in cats.iter().take(5).enumerate() {
                    let ry = list_r.top + idx as f32 * row_h;
                    let col = category_rgb(row.category);

                    let badge_r = rect_f(list_r.left, ry + 8.0, 22.0, 22.0);
                    self.surface.fill_rounded_rect(
                        badge_r,
                        7.0,
                        (col.0, col.1, col.2, 0.20 * a),
                    );
                    self.surface.fill_ellipse(
                        (badge_r.left + badge_r.right) * 0.5,
                        (badge_r.top + badge_r.bottom) * 0.5,
                        4.0,
                        4.0,
                        (col.0, col.1, col.2, 0.96 * a),
                    );

                    let tx = badge_r.right + 8.0;
                    let avail_w = (list_r.right - tx - 4.0).max(60.0);
                    let dur_w = 50.0;
                    self.surface.draw_text_themed(
                        cfg,
                        row.category.label(),
                        &self.fmt_sub,
                        rect_f(tx, ry + 5.0, (avail_w - dur_w - 4.0).max(40.0), 16.0),
                        (0.95, 0.96, 0.99, 0.96 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &format_duration_short(row.seconds),
                        &self.fmt_tiny_right,
                        rect_f(tx + avail_w - dur_w, ry + 6.0, dur_w, 15.0),
                        (0.72, 0.76, 0.84, 0.90 * a),
                    );

                    let bar_y = ry + 26.0;
                    self.surface.fill_rounded_rect(
                        rect_f(tx, bar_y, avail_w, 4.0),
                        2.0,
                        (1.0, 1.0, 1.0, 0.10 * a),
                    );
                    if row.seconds > 0 {
                        let frac = (row.seconds as f32 / max_secs as f32).clamp(0.03, 1.0);
                        self.surface.fill_rounded_rect(
                            rect_f(tx, bar_y, (avail_w * frac).max(3.0), 4.0),
                            2.0,
                            (col.0, col.1, col.2, 0.94 * a),
                        );
                    }
                }
            }
        }
    }

    fn draw_unlock_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .stroke_rounded_rect(rect_f(cx - 3.6, cy - 0.5, 7.2, 5.4), 1.4, 1.2, col);
        self.surface
            .draw_arc(cx, cy - 0.8, 2.4, 180.0, 150.0, 1.2, col);
    }

    fn draw_switches_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 4.0, cy - 1.8, cx + 4.0, cy - 1.8, 1.2, col);
        self.surface
            .draw_line(cx + 1.8, cy - 3.8, cx + 4.0, cy - 1.8, 1.2, col);
        self.surface
            .draw_line(cx + 4.0, cy + 2.0, cx - 4.0, cy + 2.0, 1.2, col);
        self.surface
            .draw_line(cx - 1.8, cy + 4.0, cx - 4.0, cy + 2.0, 1.2, col);
    }

    fn draw_focus_ring_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface.stroke_ellipse(cx, cy, 4.2, 4.2, 1.2, col);
        self.surface.fill_ellipse(cx, cy, 1.5, 1.5, col);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::{
        detail_header_back_rect, resolve_island_click, CONTENT_TOP_OFFSET, DETAIL_W,
        ISLAND_HOST_H, ISLAND_HOST_W, TOP_MARGIN,
    };

    #[test]
    fn screentime_layout_bounds_and_header_controls_fit_without_overlap() {
        assert!(DETAIL_W <= ISLAND_HOST_W as f32);
        assert!(TOP_MARGIN + SCREENTIME_EXPANDED_H <= ISLAND_HOST_H as f32);

        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let pill = rect_f(x0, y0, DETAIL_W, SCREENTIME_EXPANDED_H);

        // Header controls sit strictly between back/title and settings gear
        let back_r = detail_header_back_rect(x0, y0);
        let hdr = screentime_header_controls(x0, y0, DETAIL_W);
        assert!(back_r.right + 120.0 < hdr.pager_r.left);
        assert!(hdr.pager_r.right < hdr.range_trough_r.left);
        assert!(hdr.range_trough_r.right < hdr.settings_r.left);
        assert!(hdr.prev_r.right < hdr.next_r.left);
        for i in 0..2 {
            assert!(hdr.range_segs[i].right < hdr.range_segs[i + 1].left);
        }

        // Bento cards sit inside pill with zero overlap
        let layout = screentime_bento_layout(x0, content_y, DETAIL_W);
        assert!(layout.chart_card.left >= x0 + 12.0);
        assert!(layout.chart_card.top >= content_y);
        assert!(layout.chart_card.right < layout.most_used_card.left);
        assert!(layout.most_used_card.right <= x0 + DETAIL_W - 12.0);
        assert!(layout.most_used_card.bottom <= pill.bottom - 8.0);
        assert!(layout.chart_card.bottom < layout.kpi_cards[0].top);
        for i in 0..3 {
            let k = layout.kpi_cards[i];
            assert!(k.bottom <= pill.bottom - 8.0);
            assert!(k.right <= layout.chart_card.right + 0.5);
            if i < 2 {
                assert!(k.right < layout.kpi_cards[i + 1].left);
            }
        }
        assert!(layout.mode_segs[0].right < layout.mode_segs[1].left);
        assert!(layout.mode_trough_r.right <= layout.most_used_card.right - 8.0);
        assert!(layout.list_area.top >= layout.mode_trough_r.bottom + 4.0);
        assert!(layout.list_area.bottom <= layout.most_used_card.bottom - 6.0);

        // Hit testing: Day/Week/Month, Apps/Types, and < / > date pager
        let mut hits = vec![
            HitBox {
                rect: hdr.prev_r,
                target: HitTarget::ScreenTimeStepOffset(-1),
            },
            HitBox {
                rect: hdr.next_r,
                target: HitTarget::ScreenTimeStepOffset(1),
            },
            HitBox {
                rect: layout.mode_segs[0],
                target: HitTarget::ScreenTimeSetMostUsedMode(MostUsedMode::Apps),
            },
            HitBox {
                rect: layout.mode_segs[1],
                target: HitTarget::ScreenTimeSetMostUsedMode(MostUsedMode::Types),
            },
        ];
        for (i, range) in ScreenTimeRange::ALL.into_iter().enumerate() {
            hits.push(HitBox {
                rect: hdr.range_segs[i],
                target: HitTarget::ScreenTimeSetRange(range),
            });
        }

        assert!(matches!(
            resolve_island_click(
                (hdr.prev_r.left + hdr.prev_r.right) * 0.5,
                (hdr.prev_r.top + hdr.prev_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::ScreenTimeStepOffset(-1))
        ));
        assert!(matches!(
            resolve_island_click(
                (hdr.next_r.left + hdr.next_r.right) * 0.5,
                (hdr.next_r.top + hdr.next_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::ScreenTimeStepOffset(1))
        ));
        for (i, expected) in ScreenTimeRange::ALL.into_iter().enumerate() {
            let sr = hdr.range_segs[i];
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
                Some(HitTarget::ScreenTimeSetRange(r)) if r == expected
            ));
        }
        assert!(matches!(
            resolve_island_click(
                (layout.mode_segs[1].left + layout.mode_segs[1].right) * 0.5,
                (layout.mode_segs[1].top + layout.mode_segs[1].bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::ScreenTimeSetMostUsedMode(MostUsedMode::Types))
        ));
    }

    #[test]
    fn screentime_duration_formatting_and_empty_paused_helpers() {
        assert_eq!(format_duration_short(0), "0m");
        assert_eq!(format_duration_short(45), "<1m");
        assert_eq!(format_duration_short(60), "1m");
        assert_eq!(format_duration_short(960), "16m");
        assert_eq!(format_duration_short(3600), "1h");
        assert_eq!(format_duration_short(5160), "1h 26m");
        assert_eq!(format_duration_short(9660), "2h 41m");

        assert_eq!(format_hub_screentime_subtitle(false, 5000), "Paused");
        assert_eq!(format_hub_screentime_subtitle(true, 0), "0m today");
        assert_eq!(format_hub_screentime_subtitle(true, 8040), "2h 14m today");

        assert_eq!(format_hour_window(0), "12 AM \u{2013} 1 AM");
        assert_eq!(format_hour_window(3), "3 AM \u{2013} 4 AM");
        assert_eq!(format_hour_window(12), "12 PM \u{2013} 1 PM");
        assert_eq!(format_hour_window(23), "11 PM \u{2013} 12 AM");

        assert_eq!(nice_y_ceiling_secs(ScreenTimeRange::Day, 900), 1800);
        assert_eq!(nice_y_ceiling_secs(ScreenTimeRange::Day, 2400), 3600);
        assert_eq!(nice_y_ceiling_secs(ScreenTimeRange::Week, 10000), 14400);
        assert_eq!(format_axis_label(0), "0");
        assert_eq!(format_axis_label(1800), "30m");
        assert_eq!(format_axis_label(3600), "1h");

        // Bar hover mapping
        let pr = rect_f(0.0, 0.0, 240.0, 120.0);
        assert_eq!(hovered_bar_index(pr, Some((5.0, 60.0)), 24), Some(0));
        assert_eq!(hovered_bar_index(pr, Some((235.0, 60.0)), 24), Some(23));
        assert_eq!(hovered_bar_index(pr, Some((-5.0, 60.0)), 24), None);
        assert_eq!(hovered_bar_index(pr, Some((5.0, 60.0)), 0), None);
    }

    #[test]
    fn icon_path_validator_rejects_network_unc_device_and_relative_paths() {
        assert!(!is_local_icon_path(""));
        assert!(!is_local_icon_path(r"\\server\share\app.exe"));
        assert!(!is_local_icon_path(r"\\?\UNC\server\share\app.exe"));
        assert!(!is_local_icon_path("//host/share/app.exe"));
        assert!(!is_local_icon_path(r"\\.\C:\Windows\notepad.exe"));
        assert!(!is_local_icon_path(r"\\?\C:\Windows\notepad.exe"));
        assert!(!is_local_icon_path(r"relative\app.exe"));
        assert!(!is_local_icon_path("app.exe"));
        assert!(!is_local_icon_path("C:"));
        assert!(!is_local_icon_path(r"C:\"));

        let sys_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let local_exe = format!(r"{sys_drive}\Windows\System32\notepad.exe");
        assert!(
            is_local_icon_path(&local_exe),
            "expected local drive path {local_exe} to pass"
        );
    }

    #[test]
    fn reparse_point_and_canonical_local_checks_fail_closed() {
        assert!(!is_ordinary_file_attrs(FILE_ATTRIBUTE_REPARSE_POINT.0));
        assert!(!is_ordinary_file_attrs(FILE_ATTRIBUTE_REPARSE_POINT.0 | 0x10));
        assert!(is_ordinary_file_attrs(0x20));

        assert!(!canonical_path_stays_local(Path::new(
            r"\\?\UNC\server\share\app.exe"
        )));
        assert!(!canonical_path_stays_local(Path::new(
            r"\\server\share\app.exe"
        )));
        let sys_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let local_exe = format!(r"{sys_drive}\Windows\System32\notepad.exe");
        let verbatim_local = format!(r"\\?\{local_exe}");
        assert!(canonical_path_stays_local(Path::new(&verbatim_local)));

        // Nonexistent path fails closed; real local executable passes when present
        assert!(!is_safe_local_icon_target(&format!(
            r"{sys_drive}\ChalzDock_NonExistent_9f8a7b\missing.exe"
        )));
        if Path::new(&local_exe).exists() {
            assert!(is_safe_local_icon_target(&local_exe));
        }
    }

    #[test]
    fn screentime_layout_survives_narrow_widths_without_panic() {
        for w in [0.0_f32, 78.0, 180.0, 308.0, 660.0] {
            let x0 = (ISLAND_HOST_W as f32 - w) * 0.5;
            let _ = screentime_header_controls(x0, TOP_MARGIN, w);
            let _ = screentime_bento_layout(x0, TOP_MARGIN + CONTENT_TOP_OFFSET, w);
        }
    }
}
