use super::{
    DynamicIslandView, HitBox, HitTarget, IslandAction, DETAIL_HEADER_H, DETAIL_HEADER_TOP,
};
use crate::config::AppConfig;
use crate::gfx::dcomp::{point_in_rect, rect_f, GlassButtonStyle};
use crate::sys::converter::{
    is_convertible_file, probe_local_source_file_size, ConvertBatchRequest, ConvertBatchSnapshot,
    ConvertFormat, ConvertItemResult, ConvertSizePreset, FileConverter, MAX_BATCH_FILES,
};
use crate::sys::qr_transfer::MAX_QR_SEND_FILES;
use crate::sys::shelf::{ShelfKind, ShelfStore};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

pub(super) const CONVERTER_EXPANDED_H: f32 = 380.0;
pub(super) const DRAG_OVERLAY_W: f32 = 540.0;
pub(super) const DRAG_OVERLAY_H: f32 = 176.0;

const QUEUE_ROW_H: f32 = 40.0;
const QUEUE_ROW_GAP: f32 = 4.0;
const QUEUE_INNER_PAD: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropZone {
    #[default]
    Shelf,
    Convert,
    QrDrop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropRoute {
    Shelf,
    Convert(Vec<PathBuf>),
    QrDrop(Vec<PathBuf>),
}

/// Exact card-rectangle hit-test rejecting outer margins and inter-card gaps
/// along both X and Y axes.
pub fn hit_drop_zone_card(
    pill_rect: D2D_RECT_F,
    cursor_dip: Option<(f32, f32)>,
    allow_convert: bool,
) -> Option<DropZone> {
    let (x, y) = cursor_dip?;
    let (shelf_rect, convert_opt, qr_rect) = split_drop_zone_rects(
        pill_rect.left,
        pill_rect.top,
        pill_rect.right - pill_rect.left,
        pill_rect.bottom - pill_rect.top,
        allow_convert,
    )?;
    if point_in_rect(x, y, shelf_rect) {
        Some(DropZone::Shelf)
    } else if convert_opt.is_some_and(|r| point_in_rect(x, y, r)) {
        Some(DropZone::Convert)
    } else if point_in_rect(x, y, qr_rect) {
        Some(DropZone::QrDrop)
    } else {
        None
    }
}

pub fn drop_zone_for_cursor(
    pill_rect: D2D_RECT_F,
    cursor_dip: Option<(f32, f32)>,
    allow_convert: bool,
) -> DropZone {
    hit_drop_zone_card(pill_rect, cursor_dip, allow_convert).unwrap_or(DropZone::Shelf)
}

pub fn route_dropped_files(paths: &[PathBuf], zone: DropZone) -> DropRoute {
    match zone {
        DropZone::Convert => {
            let convertible: Vec<PathBuf> = paths
                .iter()
                .filter(|p| is_convertible_file(p))
                .take(MAX_BATCH_FILES)
                .cloned()
                .collect();
            if !convertible.is_empty() {
                return DropRoute::Convert(convertible);
            }
            DropRoute::Shelf
        }
        DropZone::QrDrop => {
            let files: Vec<PathBuf> = paths.iter().take(MAX_QR_SEND_FILES).cloned().collect();
            if !files.is_empty() {
                return DropRoute::QrDrop(files);
            }
            DropRoute::Shelf
        }
        DropZone::Shelf => DropRoute::Shelf,
    }
}

pub fn resolve_drop_route_at_point(
    pill_rect: D2D_RECT_F,
    paths: &[PathBuf],
    has_convertible: bool,
    drop_dip: Option<(f32, f32)>,
) -> DropRoute {
    let actual_convertible = has_convertible && paths.iter().any(|p| is_convertible_file(p));
    let zone = drop_zone_for_cursor(pill_rect, drop_dip, actual_convertible);
    route_dropped_files(paths, zone)
}

fn normalized_path_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

pub struct ConverterUiState {
    pub queue: Vec<PathBuf>,
    pub file_sizes: HashMap<PathBuf, u64>,
    size_rxs: Vec<mpsc::Receiver<(PathBuf, Option<u64>)>>,
    pub format: ConvertFormat,
    pub quality_pct: u8,
    pub size: ConvertSizePreset,
    pub strip_metadata: bool,
    pub output_dir: Option<PathBuf>,
    default_output_dir: PathBuf,
    pub batch: ConvertBatchSnapshot,
    pub queue_scroll: f32,
    pub queue_max_scroll: f32,
    pub dragging_quality: bool,
    pub suppress_next_click: bool,
    pub last_quality_rail: Option<D2D_RECT_F>,
    pub prism_phase: f32,
    pub heic_available: bool,
}

impl ConverterUiState {
    pub fn new(heic_available: bool) -> Self {
        Self {
            queue: Vec::new(),
            file_sizes: HashMap::new(),
            size_rxs: Vec::new(),
            format: ConvertFormat::Jpg,
            quality_pct: 80,
            size: ConvertSizePreset::Original,
            strip_metadata: true,
            output_dir: None,
            default_output_dir: FileConverter::default_output_dir(),
            batch: ConvertBatchSnapshot::default(),
            queue_scroll: 0.0,
            queue_max_scroll: 0.0,
            dragging_quality: false,
            suppress_next_click: false,
            last_quality_rail: None,
            prism_phase: 0.0,
            heic_available,
        }
    }

    pub fn set_output_dir(&mut self, dir: Option<PathBuf>) {
        self.output_dir = dir;
    }

    pub fn output_folder_label(&self) -> String {
        let path = self
            .output_dir
            .as_deref()
            .unwrap_or(self.default_output_dir.as_path());
        path.file_name()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let raw = path.to_string_lossy();
                let trimmed = raw.trim().trim_end_matches(['\\', '/']);
                if trimmed.is_empty() {
                    "Downloads".to_string()
                } else {
                    trimmed.to_string()
                }
            })
    }

    /// Appends convertible files (deduplicated case-insensitively, capped at `MAX_BATCH_FILES`).
    /// Spawns a single background thread to read file sizes without blocking the UI thread.
    pub fn add_files(&mut self, paths: &[PathBuf]) -> usize {
        if self.batch.working {
            return 0;
        }
        let mut to_probe = Vec::new();
        let mut added = 0usize;
        for path in paths {
            if self.queue.len() >= MAX_BATCH_FILES {
                break;
            }
            if !is_convertible_file(path) {
                continue;
            }
            let key = normalized_path_key(path);
            if self.queue.iter().any(|p| normalized_path_key(p) == key) {
                continue;
            }
            self.queue.push(path.clone());
            if !self.file_sizes.contains_key(path) {
                to_probe.push(path.clone());
            }
            added += 1;
        }
        if added > 0 {
            if self.all_queued_are_pdf() && self.format == ConvertFormat::Pdf {
                self.format = ConvertFormat::Png;
            }
            if !to_probe.is_empty() {
                let (tx, rx) = mpsc::channel();
                if std::thread::Builder::new()
                    .name("converter-file-meta".into())
                    .spawn(move || {
                        for path in to_probe {
                            let len = probe_local_source_file_size(&path);
                            if tx.send((path, len)).is_err() {
                                break;
                            }
                        }
                    })
                    .is_ok()
                {
                    self.size_rxs.push(rx);
                }
            }
            if !self.batch.working {
                self.batch = ConvertBatchSnapshot::default();
            }
        }
        added
    }

    pub fn remove_at(&mut self, idx: usize) -> bool {
        if self.batch.working || idx >= self.queue.len() {
            return false;
        }
        let removed = self.queue.remove(idx);
        let key = normalized_path_key(&removed);
        self.batch
            .items
            .retain(|item| normalized_path_key(&item.source_path) != key);
        if self.queue.is_empty() || self.batch.items.is_empty() {
            self.batch = ConvertBatchSnapshot::default();
            if self.queue.is_empty() {
                self.queue_scroll = 0.0;
            }
        } else {
            let mut total_in = 0u64;
            let mut total_out = 0u64;
            let mut saved_count = 0usize;
            for item in &self.batch.items {
                if item.error.is_none() {
                    total_in = total_in.saturating_add(item.input_bytes);
                    total_out = total_out.saturating_add(item.output_bytes);
                    saved_count += 1;
                }
            }
            self.batch.total_input_bytes = total_in;
            self.batch.total_output_bytes = total_out;
            self.batch.total = self.batch.items.len();
            self.batch.current_index = self.batch.items.len();
            self.batch.summary = Some(format!(
                "Converted {saved_count} of {} files",
                self.batch.total
            ));
            self.batch.error = if saved_count == 0 {
                self.batch.items.first().and_then(|i| i.error.clone())
            } else {
                None
            };
        }
        true
    }

    pub fn clear_all(&mut self) {
        self.queue.clear();
        self.batch = ConvertBatchSnapshot::default();
        self.queue_scroll = 0.0;
        self.queue_max_scroll = 0.0;
        self.cancel_slider_drag();
    }

    pub fn cancel_slider_drag(&mut self) -> bool {
        if self.dragging_quality {
            self.dragging_quality = false;
            self.suppress_next_click = true;
            true
        } else {
            false
        }
    }

    pub fn finish_or_consume_slider_up(&mut self, x: f32) -> bool {
        if self.dragging_quality {
            if let Some(rail) = self.last_quality_rail {
                self.set_quality_pct(quality_pct_from_x(x, rail));
            }
            self.dragging_quality = false;
            self.suppress_next_click = false;
            return true;
        }
        std::mem::take(&mut self.suppress_next_click)
    }

    pub fn set_quality_pct(&mut self, pct: u8) -> bool {
        let clamped = pct.clamp(10, 100);
        if self.quality_pct != clamped {
            self.quality_pct = clamped;
            true
        } else {
            false
        }
    }

    pub fn poll_metadata(&mut self) -> bool {
        if self.size_rxs.is_empty() {
            return false;
        }
        let mut updated = false;
        let mut idx = 0;
        while idx < self.size_rxs.len() {
            let mut disconnected = false;
            loop {
                match self.size_rxs[idx].try_recv() {
                    Ok((path, size_opt)) => {
                        if let Some(sz) = size_opt {
                            self.file_sizes.insert(path, sz);
                            updated = true;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                self.size_rxs.remove(idx);
            } else {
                idx += 1;
            }
        }
        updated
    }

    pub fn scroll_queue(&mut self, delta_steps: isize) -> bool {
        if self.queue_max_scroll <= 0.5 {
            return false;
        }
        let next = (self.queue_scroll + delta_steps as f32 * 36.0).clamp(0.0, self.queue_max_scroll);
        if (next - self.queue_scroll).abs() > 0.1 {
            self.queue_scroll = next;
            true
        } else {
            false
        }
    }

    pub fn all_queued_are_pdf(&self) -> bool {
        !self.queue.is_empty() && self.queue.iter().all(|p| is_pdf_path(p))
    }

    pub fn any_queued_is_pdf(&self) -> bool {
        self.queue.iter().any(|p| is_pdf_path(p))
    }

    pub fn can_convert(&self) -> bool {
        if self.queue.is_empty() || self.batch.working {
            return false;
        }
        if self.format == ConvertFormat::Heic && !self.heic_available {
            return false;
        }
        if self.all_queued_are_pdf() && self.format == ConvertFormat::Pdf {
            return false;
        }
        true
    }

    pub fn build_batch_request(&self) -> Option<ConvertBatchRequest> {
        if !self.can_convert() {
            return None;
        }
        Some(ConvertBatchRequest {
            items: self.queue.iter().take(MAX_BATCH_FILES).cloned().collect(),
            format: self.format,
            quality_pct: self.quality_pct.clamp(10, 100),
            size: self.size,
            strip_metadata: self.strip_metadata,
            output_dir: self.output_dir.clone(),
        })
    }

    fn result_for(&self, path: &Path) -> Option<&ConvertItemResult> {
        let key = normalized_path_key(path);
        self.batch
            .items
            .iter()
            .find(|item| normalized_path_key(&item.source_path) == key)
    }

    pub fn has_clearable_state(&self) -> bool {
        !self.queue.is_empty()
            || self.batch.working
            || !self.batch.items.is_empty()
            || self.batch.summary.is_some()
            || self.batch.error.is_some()
    }
}

pub fn quality_pct_from_x(x: f32, rail: D2D_RECT_F) -> u8 {
    let span = (rail.right - rail.left).max(1.0);
    let t = ((x - rail.left) / span).clamp(0.0, 1.0);
    (10.0 + t * 90.0).round().clamp(10.0, 100.0) as u8
}

pub(super) fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

pub(super) fn source_ext_badge(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .map(|s| if s == "JPEG" { "JPG".to_string() } else { s })
        .unwrap_or_else(|| "FILE".to_string())
}

pub(super) fn format_file_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PrismStudioLayout {
    pub chamber_r: D2D_RECT_F,
    pub chamber_drop_r: D2D_RECT_F,
    pub prism_center: (f32, f32),
    pub chamber_status_r: D2D_RECT_F,
    pub chamber_sub_r: D2D_RECT_F,
    pub chamber_warn_r: D2D_RECT_F,
    pub format_btns: [D2D_RECT_F; 4],
    pub quality_lbl_r: D2D_RECT_F,
    pub quality_rail_r: D2D_RECT_F,
    pub quality_hit_r: D2D_RECT_F,
    pub quality_val_r: D2D_RECT_F,
    pub size_lbl_r: D2D_RECT_F,
    pub size_btns: [D2D_RECT_F; 4],
    pub strip_exif_r: D2D_RECT_F,
    pub queue_r: D2D_RECT_F,
    pub folder_btn_r: D2D_RECT_F,
    pub add_btn_r: D2D_RECT_F,
    pub convert_btn_r: D2D_RECT_F,
}

pub(super) fn converter_header_right_rects(
    x0: f32,
    y0: f32,
    w: f32,
    saved_label: Option<&str>,
) -> (Option<D2D_RECT_F>, D2D_RECT_F) {
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    let settings_left = x0 + w - 14.0 - btn_sz;
    let clear_r = rect_f(settings_left - 6.0 - btn_sz, cy, btn_sz, btn_sz);
    let saved_r = saved_label.map(|lbl| {
        let pill_w = (lbl.len() as f32 * 6.5 + 22.0).clamp(84.0, 148.0);
        rect_f(clear_r.left - 8.0 - pill_w, cy + 2.0, pill_w, 24.0)
    });
    (saved_r, clear_r)
}

pub(super) fn prism_studio_layout(x0: f32, content_y: f32, w: f32) -> PrismStudioLayout {
    let pad = 14.0;
    let col_gap = 12.0;
    let inner_x = x0 + pad;
    let inner_w = (w - pad * 2.0).max(260.0);
    let top_y = content_y + 4.0;
    let total_h = 314.0;

    let left_w = (inner_w * 0.358).clamp(136.0, 226.0);
    let right_x = inner_x + left_w + col_gap;
    let right_w = (inner_w - left_w - col_gap).max(112.0);

    // Left Column — Refractive Prism Drop Chamber
    let chamber_r = rect_f(inner_x, top_y, left_w, total_h);
    let fmt_pad = 8.0;
    let fmt_gap = 4.0;
    let fmt_h = 28.0;
    let fmt_y = chamber_r.bottom - fmt_pad - fmt_h;
    let fmt_w = ((left_w - fmt_pad * 2.0 - fmt_gap * 3.0) / 4.0).max(24.0);
    let format_btns = std::array::from_fn(|i| {
        rect_f(
            chamber_r.left + fmt_pad + i as f32 * (fmt_w + fmt_gap),
            fmt_y,
            fmt_w,
            fmt_h,
        )
    });
    let chamber_warn_r = rect_f(
        chamber_r.left + 8.0,
        fmt_y - 20.0,
        (left_w - 16.0).max(40.0),
        16.0,
    );
    let chamber_drop_r = rect_f(
        chamber_r.left,
        chamber_r.top,
        left_w,
        (fmt_y - 4.0 - chamber_r.top).max(40.0),
    );
    let prism_center = (chamber_r.left + left_w * 0.5, chamber_r.top + 104.0);
    let chamber_status_r = rect_f(
        chamber_r.left + 10.0,
        chamber_r.top + 172.0,
        (left_w - 20.0).max(40.0),
        20.0,
    );
    let chamber_sub_r = rect_f(
        chamber_r.left + 10.0,
        chamber_r.top + 193.0,
        (left_w - 20.0).max(40.0),
        16.0,
    );

    // Right Column — Row 1: Quality Slider
    let q_row_y = top_y;
    let q_row_h = 28.0;
    let q_lbl_w = 48.0f32.min(right_w * 0.25);
    let q_val_w = 48.0f32.min(right_w * 0.25);
    let quality_lbl_r = rect_f(right_x, q_row_y, q_lbl_w, q_row_h);
    let quality_val_r = rect_f(
        right_x + right_w - q_val_w,
        q_row_y + 2.0,
        q_val_w,
        q_row_h - 4.0,
    );
    let rail_left = quality_lbl_r.right + 10.0;
    let rail_right = (quality_val_r.left - 12.0).max(rail_left + 12.0);
    let rail_w = rail_right - rail_left;
    let rail_cy = q_row_y + q_row_h * 0.5;
    let quality_rail_r = rect_f(rail_left, rail_cy - 2.0, rail_w, 4.0);
    let quality_hit_r = rect_f(rail_left - 8.0, q_row_y, rail_w + 16.0, q_row_h);

    // Row 2: Size + Strip EXIF
    let s_row_y = q_row_y + q_row_h + 8.0;
    let s_row_h = 28.0;
    let s_lbl_w = 32.0f32.min(right_w * 0.16);
    let strip_w = 96.0f32.min(right_w * 0.30);
    let size_lbl_r = rect_f(right_x, s_row_y, s_lbl_w, s_row_h);
    let strip_exif_r = rect_f(right_x + right_w - strip_w, s_row_y, strip_w, s_row_h);
    let seg_x = size_lbl_r.right + 6.0;
    let seg_gap = if right_w >= 240.0 { 4.0 } else { 2.0 };
    let seg_total_w = (strip_exif_r.left - 8.0 - seg_x).max(24.0);
    let seg_w = ((seg_total_w - seg_gap * 3.0) / 4.0).max(4.0);
    let size_btns = std::array::from_fn(|i| {
        rect_f(
            seg_x + i as f32 * (seg_w + seg_gap),
            s_row_y,
            seg_w,
            s_row_h,
        )
    });

    // Footer Bar
    let footer_h = 34.0;
    let footer_y = top_y + total_h - footer_h;
    let footer_gap = if right_w >= 240.0 { 8.0 } else { 4.0 };
    let add_sz = if right_w >= 240.0 {
        34.0
    } else {
        (right_w * 0.20).clamp(22.0, 34.0)
    };
    let convert_w = (right_w * 0.36)
        .clamp(42.0, 146.0)
        .min((right_w - add_sz - footer_gap * 2.0 - 28.0).max(40.0));
    let convert_btn_r = rect_f(right_x + right_w - convert_w, footer_y, convert_w, footer_h);
    let add_btn_r = rect_f(
        convert_btn_r.left - footer_gap - add_sz,
        footer_y,
        add_sz,
        footer_h,
    );
    let folder_w = (add_btn_r.left - footer_gap - right_x).max(20.0);
    let folder_btn_r = rect_f(right_x, footer_y, folder_w, footer_h);

    // Middle — Scrollable Batch Queue
    let queue_top = s_row_y + s_row_h + 10.0;
    let queue_h = (footer_y - 10.0 - queue_top).max(80.0);
    let queue_r = rect_f(right_x, queue_top, right_w, queue_h);

    PrismStudioLayout {
        chamber_r,
        chamber_drop_r,
        prism_center,
        chamber_status_r,
        chamber_sub_r,
        chamber_warn_r,
        format_btns,
        quality_lbl_r,
        quality_rail_r,
        quality_hit_r,
        quality_val_r,
        size_lbl_r,
        size_btns,
        strip_exif_r,
        queue_r,
        folder_btn_r,
        add_btn_r,
        convert_btn_r,
    }
}

pub(super) fn split_drop_zone_rects(
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    allow_convert: bool,
) -> Option<(D2D_RECT_F, Option<D2D_RECT_F>, D2D_RECT_F)> {
    if !w.is_finite() || !h.is_finite() || w < 96.0 || h < 64.0 {
        return None;
    }
    let pad = 14.0f32.min(w * 0.08).min(h * 0.14).max(0.0);
    let inner_x = x0 + pad;
    let inner_y = y0 + pad;
    let inner_w = (w - pad * 2.0).max(0.0);
    let inner_h = (h - pad * 2.0).max(0.0);
    let gap = 10.0f32.min(inner_w * 0.08).max(0.0);
    if !allow_convert {
        let card_w = ((inner_w - gap) * 0.5).max(0.0);
        if card_w < 12.0 {
            return None;
        }
        return Some((
            rect_f(inner_x, inner_y, card_w, inner_h),
            None,
            rect_f(inner_x + card_w + gap, inner_y, card_w, inner_h),
        ));
    }
    let card_w = ((inner_w - gap * 2.0) / 3.0).max(0.0);
    if card_w < 12.0 {
        return None;
    }
    Some((
        rect_f(inner_x, inner_y, card_w, inner_h),
        Some(rect_f(inner_x + card_w + gap, inner_y, card_w, inner_h)),
        rect_f(inner_x + (card_w + gap) * 2.0, inner_y, card_w, inner_h),
    ))
}

impl DynamicIslandView {
    pub(super) fn draw_convert_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        // Original ChalzDock faceted crystal prism icon
        let s = scale;
        let top = (cx, cy - 6.0 * s);
        let right = (cx + 5.2 * s, cy);
        let bottom = (cx, cy + 6.0 * s);
        let left = (cx - 5.2 * s, cy);
        self.surface
            .fill_triangle(top, right, (cx, cy), (col.0, col.1, col.2, col.3 * 0.28));
        self.surface
            .fill_triangle(top, (cx, cy), left, (col.0, col.1, col.2, col.3 * 0.44));
        self.surface
            .draw_line(top.0, top.1, right.0, right.1, 1.35, col);
        self.surface
            .draw_line(right.0, right.1, bottom.0, bottom.1, 1.35, col);
        self.surface
            .draw_line(bottom.0, bottom.1, left.0, left.1, 1.35, col);
        self.surface
            .draw_line(left.0, left.1, top.0, top.1, 1.35, col);
        self.surface.draw_line(
            left.0 + 1.0 * s,
            cy,
            right.0 - 1.0 * s,
            cy,
            1.0,
            (col.0, col.1, col.2, col.3 * 0.72),
        );
    }

    pub(super) fn draw_folder_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        self.surface.fill_rounded_rect(
            rect_f(cx - 5.5 * s, cy - 4.4 * s, 5.2 * s, 2.6 * s),
            1.0,
            col,
        );
        self.surface.stroke_rounded_rect(
            rect_f(cx - 5.5 * s, cy - 2.4 * s, 11.0 * s, 7.2 * s),
            1.8,
            1.35,
            col,
        );
    }

    pub(super) fn draw_plus_icon(&self, cx: f32, cy: f32, half: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - half, cy, cx + half, cy, 1.5, col);
        self.surface
            .draw_line(cx, cy - half, cx, cy + half, 1.5, col);
    }

    pub(super) fn draw_converter_header_right(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let saved_bytes = self.converter_ui.batch.total_saved_bytes();
        let saved_lbl = (saved_bytes > 0)
            .then(|| format!("Saved {}", format_file_size(saved_bytes as u64)));
        let (saved_r_opt, clear_r) =
            converter_header_right_rects(x0, y0, w, saved_lbl.as_deref());

        // Live monochrome brushed-platinum Saved pill when total_saved_bytes() > 0
        if let (Some(saved_r), Some(lbl)) = (saved_r_opt, saved_lbl.as_deref()) {
            self.surface
                .fill_rounded_rect(saved_r, 12.0, (0.894, 0.894, 0.906, 0.14 * a));
            self.surface
                .stroke_rounded_rect(saved_r, 12.0, 0.85, (0.894, 0.894, 0.906, 0.30 * a));
            self.surface.draw_text_themed(
                cfg,
                lbl,
                &self.fmt_tiny_center,
                saved_r,
                (0.94, 0.95, 0.98, 0.96 * a),
            );
        }

        // Icon-only Clear queue button (trash glyph)
        let has_clearable = self.converter_ui.has_clearable_state();
        let clear_hov = has_clearable
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, clear_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            clear_r,
            14.0,
            GlassButtonStyle::DarkGlass,
            if clear_hov { 1.0 } else { 0.0 },
            0.0,
            if has_clearable { a } else { 0.42 * a },
        );
        self.draw_trash_icon(
            (clear_r.left + clear_r.right) * 0.5,
            (clear_r.top + clear_r.bottom) * 0.5,
            (
                0.88,
                0.90,
                0.94,
                if clear_hov {
                    1.0
                } else if has_clearable {
                    0.86
                } else {
                    0.40
                } * a,
            ),
        );
        if has_clearable {
            self.hits.push(HitBox {
                rect: clear_r,
                target: HitTarget::ConverterClear,
            });
        }
    }

    pub(super) fn draw_drag_drop_overlay(
        &self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let allow_convert = self.drag_allows_convert();
        let Some((shelf_r, convert_opt, qr_r)) =
            split_drop_zone_rects(x0, y0, w, h, allow_convert)
        else {
            return;
        };

        let shelf_active = self.drag_drop_zone == DropZone::Shelf;
        self.draw_drop_zone_panel(
            cfg,
            shelf_r,
            shelf_active,
            DropZone::Shelf,
            "Quick Shelf",
            "Pin for drag & copy",
            a,
        );

        if let Some(conv_r) = convert_opt {
            let conv_active = self.drag_drop_zone == DropZone::Convert;
            self.draw_drop_zone_panel(
                cfg,
                conv_r,
                conv_active,
                DropZone::Convert,
                "Convert",
                "JPG · PNG · PDF",
                a,
            );
        }

        let qr_active = self.drag_drop_zone == DropZone::QrDrop;
        self.draw_drop_zone_panel(
            cfg,
            qr_r,
            qr_active,
            DropZone::QrDrop,
            "QR Drop",
            "Send to phone over Wi-Fi",
            a,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_drop_zone_panel(
        &self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        active: bool,
        zone: DropZone,
        title: &str,
        subtitle: &str,
        a: f32,
    ) {
        let fill = if active {
            match zone {
                DropZone::Convert | DropZone::QrDrop => (0.20, 0.22, 0.28, 0.62 * a),
                DropZone::Shelf => (0.18, 0.20, 0.26, 0.56 * a),
            }
        } else {
            (0.08, 0.09, 0.12, 0.34 * a)
        };
        let rim = if active {
            match zone {
                DropZone::Convert | DropZone::QrDrop => (0.92, 0.94, 0.99, 0.68 * a),
                DropZone::Shelf => (0.92, 0.94, 0.98, 0.46 * a),
            }
        } else {
            (1.0, 1.0, 1.0, 0.12 * a)
        };
        self.surface.fill_rounded_rect(rect, 16.0, fill);
        self.surface
            .stroke_rounded_rect(rect, 16.0, if active { 1.4 } else { 0.9 }, rim);

        let cx = (rect.left + rect.right) * 0.5;
        let cy = (rect.top + rect.bottom) * 0.5 - 14.0;
        let icon_bg = if active {
            (1.0, 1.0, 1.0, 0.16 * a)
        } else {
            (1.0, 1.0, 1.0, 0.08 * a)
        };
        self.surface.fill_ellipse(cx, cy, 20.0, 20.0, icon_bg);
        let icon_col = if active {
            (0.98, 0.99, 1.0, 0.98 * a)
        } else {
            (0.78, 0.82, 0.88, 0.86 * a)
        };
        match zone {
            DropZone::Convert => self.draw_convert_icon(cx, cy, 1.35, icon_col),
            DropZone::QrDrop => self.draw_qr_icon(cx, cy, 1.25, icon_col),
            DropZone::Shelf => self.draw_shelf_tray_icon(cx, cy, 1.25, icon_col),
        }

        let rw = (rect.right - rect.left - 16.0).max(40.0);
        self.surface.draw_text_themed(
            cfg,
            title,
            &self.fmt_center,
            rect_f(rect.left + 8.0, cy + 25.0, rw, 20.0),
            if active {
                (0.98, 0.99, 1.0, 0.98 * a)
            } else {
                (0.84, 0.87, 0.92, 0.88 * a)
            },
        );
        self.surface.draw_text_themed(
            cfg,
            subtitle,
            &self.fmt_tiny_center,
            rect_f(rect.left + 8.0, cy + 46.0, rw, 16.0),
            (0.66, 0.72, 0.80, 0.84 * a),
        );
    }

    pub(super) fn draw_expanded_converter(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        shelf: &ShelfStore,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let layout = prism_studio_layout(x0, content_y, w);
        self.converter_ui.last_quality_rail = Some(layout.quality_rail_r);

        // 1. Left Column — Original ChalzDock Refractive Prism Drop Chamber
        self.draw_prism_chamber(cfg, &layout, a);

        // 2. Right Column — Quality Slider (click + drag)
        self.draw_quality_slider(cfg, &layout, a);

        // 3. Right Column — Size Preset + Strip EXIF toggle
        self.draw_size_and_exif_row(cfg, &layout, a);

        // 4. Right Column — Scrollable Batch Queue
        self.draw_batch_queue(cfg, &layout, shelf, a);

        // 5. Right Column — Footer Bar (Save Folder + icon-only '+' + primary Convert)
        self.draw_converter_footer(cfg, &layout, a);
    }

    fn draw_prism_chamber(&mut self, cfg: &AppConfig, layout: &PrismStudioLayout, a: f32) {
        let working = self.converter_ui.batch.working;
        let chamber_hov = !working
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.chamber_drop_r));
        let pulse = if working {
            (self.converter_ui.prism_phase.sin() * 0.5 + 0.5) * 0.14
        } else if chamber_hov {
            0.08
        } else {
            0.0
        };

        // Smoked obsidian / Liquid Glass recessed chamber well
        self.draw_glass_plate(
            layout.chamber_r,
            16.0,
            a,
            if chamber_hov { 0.36 } else { 0.28 },
        );
        if working || chamber_hov {
            self.surface.stroke_rounded_rect(
                layout.chamber_r,
                16.0,
                1.15,
                (0.90, 0.93, 0.98, (0.16 + pulse) * a),
            );
        }

        // Concentric refraction rings + faceted crystal prism
        let (cx, cy) = layout.prism_center;
        let ring_boost = if working {
            pulse * 0.9
        } else if chamber_hov {
            0.05
        } else {
            0.0
        };
        for &(r, base_a) in &[(54.0f32, 0.055f32), (41.0, 0.085), (29.0, 0.12)] {
            self.surface.stroke_ellipse(
                cx,
                cy,
                r,
                r,
                0.9,
                (0.90, 0.93, 0.98, (base_a + ring_boost) * a),
            );
        }

        // Subtle refractive outer arcs
        let arc_rot = if working {
            self.converter_ui.prism_phase * 48.0
        } else {
            0.0
        };
        self.surface.draw_arc(
            cx,
            cy,
            54.0,
            -55.0 + arc_rot,
            58.0,
            1.1,
            (0.92, 0.95, 1.0, (0.18 + ring_boost) * a),
        );
        self.surface.draw_arc(
            cx,
            cy,
            54.0,
            125.0 + arc_rot,
            58.0,
            1.1,
            (0.84, 0.88, 0.96, (0.14 + ring_boost) * a),
        );

        // Live progress arc while converting
        if working {
            let total = self.converter_ui.batch.total.max(1) as f32;
            let done = self.converter_ui.batch.current_index.min(self.converter_ui.batch.total) as f32;
            let frac = ((done + 0.15) / total).clamp(0.08, 1.0);
            self.surface.draw_arc(
                cx,
                cy,
                46.5,
                -90.0,
                frac * 360.0,
                2.2,
                (0.94, 0.96, 1.0, 0.88 * a),
            );
        }

        // Original geometric faceted crystal prism (4 translucent polygons + specular ridge)
        let top = (cx, cy - 30.0);
        let right = (cx + 23.0, cy - 2.0);
        let bottom = (cx, cy + 30.0);
        let left = (cx - 23.0, cy - 2.0);
        let mid = (cx, cy - 2.0);
        let core_top = (cx, cy - 13.0);

        // Subtle inner ambient luminance behind prism
        self.surface.fill_ellipse(
            cx,
            cy - 2.0,
            26.0,
            26.0,
            (0.88, 0.92, 1.0, (0.06 + pulse * 0.45) * a),
        );

        // 4 diamond facets
        self.surface.fill_triangle(
            top,
            mid,
            left,
            (0.95, 0.97, 1.0, (0.28 + pulse * 0.5) * a),
        );
        self.surface.fill_triangle(
            top,
            right,
            mid,
            (0.78, 0.82, 0.90, (0.19 + pulse * 0.35) * a),
        );
        self.surface.fill_triangle(
            left,
            mid,
            bottom,
            (0.46, 0.50, 0.58, (0.18 + pulse * 0.2) * a),
        );
        self.surface.fill_triangle(
            mid,
            right,
            bottom,
            (0.24, 0.27, 0.34, (0.26 + pulse * 0.2) * a),
        );
        // Inner refractive crown highlight
        self.surface.fill_triangle(
            top,
            (cx + 9.0, cy - 2.0),
            core_top,
            (1.0, 1.0, 1.0, (0.18 + pulse * 0.4) * a),
        );

        // Crisp platinum prism wireframe & specular horizon line
        let edge_col = (0.94, 0.96, 1.0, (0.48 + pulse) * a);
        let inner_edge = (0.94, 0.96, 1.0, (0.26 + pulse * 0.6) * a);
        self.surface
            .draw_line(top.0, top.1, right.0, right.1, 1.15, edge_col);
        self.surface
            .draw_line(right.0, right.1, bottom.0, bottom.1, 1.15, edge_col);
        self.surface
            .draw_line(bottom.0, bottom.1, left.0, left.1, 1.15, edge_col);
        self.surface
            .draw_line(left.0, left.1, top.0, top.1, 1.15, edge_col);
        self.surface
            .draw_line(left.0 + 1.5, mid.1, right.0 - 1.5, mid.1, 1.0, inner_edge);
        self.surface
            .draw_line(top.0, top.1 + 1.5, bottom.0, bottom.1 - 1.5, 0.9, inner_edge);

        // Center status readout
        let (status_title, status_sub) = if working {
            let idx = (self.converter_ui.batch.current_index + 1)
                .min(self.converter_ui.batch.total.max(1));
            let total = self.converter_ui.batch.total.max(1);
            let cur_name = self
                .converter_ui
                .queue
                .get(self.converter_ui.batch.current_index)
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Exporting...".to_string());
            (format!("Converting {idx}/{total}..."), cur_name)
        } else if let Some(ref summary) = self.converter_ui.batch.summary {
            let sub = if self.converter_ui.batch.error.is_some() {
                "Check errors in queue".to_string()
            } else {
                format!("Exported to {}", self.converter_ui.output_folder_label())
            };
            (summary.clone(), sub)
        } else if let Some(ref err) = self.converter_ui.batch.error {
            ("Export failed".to_string(), err.clone())
        } else if self.converter_ui.queue.is_empty() {
            ("Drop files here".to_string(), "Click to browse".to_string())
        } else {
            let n = self.converter_ui.queue.len();
            let q_lbl = if n == 1 {
                "1 queued".to_string()
            } else {
                format!("{n} queued")
            };
            (
                q_lbl,
                format!("Ready → {}", self.converter_ui.format.label()),
            )
        };

        self.surface.draw_text_themed(
            cfg,
            &status_title,
            &self.fmt_center,
            layout.chamber_status_r,
            (0.96, 0.97, 0.99, 0.96 * a),
        );
        self.surface.draw_text_themed(
            cfg,
            &status_sub,
            &self.fmt_tiny_center,
            layout.chamber_sub_r,
            (0.64, 0.68, 0.76, 0.88 * a),
        );

        // Clicking chamber drop well adds files (unless currently working or full)
        if !working && self.converter_ui.queue.len() < MAX_BATCH_FILES {
            self.hits.push(HitBox {
                rect: layout.chamber_drop_r,
                target: HitTarget::External(IslandAction::BrowseConvertFiles),
            });
        }

        // Inline HEIC / PDF notice right above format chips (brushed platinum per DESIGN.md)
        if self.converter_ui.format == ConvertFormat::Heic && !self.converter_ui.heic_available {
            self.surface.draw_text_themed(
                cfg,
                "Install HEIF Extension",
                &self.fmt_tiny_center,
                layout.chamber_warn_r,
                (0.84, 0.86, 0.91, 0.92 * a),
            );
        } else if self.converter_ui.all_queued_are_pdf()
            && self.converter_ui.format == ConvertFormat::Pdf
        {
            self.surface.draw_text_themed(
                cfg,
                "Pick image format for PDF",
                &self.fmt_tiny_center,
                layout.chamber_warn_r,
                (0.84, 0.86, 0.91, 0.92 * a),
            );
        } else if self.converter_ui.any_queued_is_pdf()
            && self.converter_ui.format == ConvertFormat::Pdf
        {
            self.surface.draw_text_themed(
                cfg,
                "PDFs require image output",
                &self.fmt_tiny_center,
                layout.chamber_warn_r,
                (0.84, 0.86, 0.91, 0.88 * a),
            );
        }

        // Bottom 4 monochrome format chips (JPG | PNG | HEIC | PDF)
        let all_pdfs = self.converter_ui.all_queued_are_pdf();
        for (i, &fmt) in ConvertFormat::ALL.iter().enumerate() {
            let r = layout.format_btns[i];
            let active = self.converter_ui.format == fmt;
            let enabled = !working && !(all_pdfs && fmt == ConvertFormat::Pdf);
            self.draw_converter_segment_btn(
                cfg,
                r,
                fmt.label(),
                active,
                enabled,
                a,
                HitTarget::ConverterSetFormat(fmt),
            );
        }
    }

    fn draw_quality_slider(&mut self, cfg: &AppConfig, layout: &PrismStudioLayout, a: f32) {
        let enabled =
            self.converter_ui.format != ConvertFormat::Png && !self.converter_ui.batch.working;
        let eff_a = if enabled { a } else { 0.40 * a };

        self.surface.draw_text_themed(
            cfg,
            "Quality",
            &self.fmt_sub,
            layout.quality_lbl_r,
            (0.76, 0.80, 0.86, 0.92 * eff_a),
        );

        let rail = layout.quality_rail_r;
        let frac = ((self.converter_ui.quality_pct.clamp(10, 100) as f32 - 10.0) / 90.0)
            .clamp(0.0, 1.0);
        let fill_w = (rail.right - rail.left) * frac;

        // Slim 4px recessed slider rail
        self.surface.fill_rounded_rect(
            rail,
            2.0,
            (24.0 / 255.0, 26.0 / 255.0, 32.0 / 255.0, 0.88 * eff_a),
        );
        self.surface
            .stroke_rounded_rect(rail, 2.0, 0.75, (1.0, 1.0, 1.0, 0.10 * eff_a));

        // Brushed-platinum active fill
        if fill_w > 1.5 {
            self.surface.fill_rounded_rect(
                rect_f(rail.left, rail.top, fill_w, rail.bottom - rail.top),
                2.0,
                (0.894, 0.894, 0.906, 0.94 * eff_a),
            );
        }

        // Tactile 14px circular thumb
        let thumb_cx = rail.left + fill_w;
        let thumb_cy = (rail.top + rail.bottom) * 0.5;
        let slider_hov = enabled
            && (self.converter_ui.dragging_quality
                || self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.quality_hit_r)));
        let thumb_r = if self.converter_ui.dragging_quality {
            7.4
        } else if slider_hov {
            7.2
        } else {
            7.0
        };
        if slider_hov {
            self.surface.fill_ellipse(
                thumb_cx,
                thumb_cy,
                thumb_r + 3.2,
                thumb_r + 3.2,
                (0.92, 0.94, 0.98, 0.14 * eff_a),
            );
        }
        self.surface.fill_ellipse(
            thumb_cx,
            thumb_cy,
            thumb_r,
            thumb_r,
            (0.95, 0.96, 0.98, 0.98 * eff_a),
        );
        self.surface.stroke_ellipse(
            thumb_cx,
            thumb_cy,
            thumb_r,
            thumb_r,
            0.9,
            (0.10, 0.11, 0.14, 0.55 * eff_a),
        );

        // Tabular % value pill
        let val_r = layout.quality_val_r;
        self.surface.fill_rounded_rect(
            val_r,
            8.0,
            (22.0 / 255.0, 24.0 / 255.0, 30.0 / 255.0, 0.65 * eff_a),
        );
        self.surface
            .stroke_rounded_rect(val_r, 8.0, 0.8, (1.0, 1.0, 1.0, 0.09 * eff_a));
        let val_lbl = if self.converter_ui.format == ConvertFormat::Png {
            "PNG".to_string()
        } else {
            format!("{}%", self.converter_ui.quality_pct)
        };
        self.surface.draw_text_themed(
            cfg,
            &val_lbl,
            &self.fmt_tiny_center,
            val_r,
            (0.94, 0.95, 0.98, 0.96 * eff_a),
        );

        if enabled {
            self.hits.push(HitBox {
                rect: layout.quality_hit_r,
                target: HitTarget::ConverterQualityRail(rail),
            });
        }
    }

    fn draw_size_and_exif_row(&mut self, cfg: &AppConfig, layout: &PrismStudioLayout, a: f32) {
        let enabled = !self.converter_ui.batch.working;
        self.surface.draw_text_themed(
            cfg,
            "Size",
            &self.fmt_sub,
            layout.size_lbl_r,
            (0.76, 0.80, 0.86, if enabled { 0.92 } else { 0.45 } * a),
        );

        for (i, &preset) in ConvertSizePreset::ALL.iter().enumerate() {
            let r = layout.size_btns[i];
            let active = self.converter_ui.size == preset;
            self.draw_converter_segment_btn(
                cfg,
                r,
                preset.label(),
                active,
                enabled,
                a,
                HitTarget::ConverterSetSize(preset),
            );
        }

        // Right-aligned Strip EXIF toggle pill (monochrome brushed platinum active state)
        let ex_r = layout.strip_exif_r;
        let strip_on = self.converter_ui.strip_metadata;
        let ex_hov = enabled
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, ex_r));
        let eff_a = if enabled { a } else { 0.45 * a };
        if strip_on {
            self.surface.fill_rounded_rect(
                ex_r,
                9.0,
                (36.0 / 255.0, 36.0 / 255.0, 41.0 / 255.0, if ex_hov { 0.96 } else { 0.86 } * eff_a),
            );
            self.surface.stroke_rounded_rect(
                ex_r,
                9.0,
                0.95,
                (0.894, 0.894, 0.906, if ex_hov { 0.44 } else { 0.30 } * eff_a),
            );
            self.surface.draw_line(
                ex_r.left + 8.0,
                ex_r.top + 0.9,
                ex_r.right - 8.0,
                ex_r.top + 0.9,
                0.85,
                (1.0, 1.0, 1.0, 0.24 * eff_a),
            );
        } else {
            self.surface.fill_rounded_rect(
                ex_r,
                9.0,
                (22.0 / 255.0, 24.0 / 255.0, 30.0 / 255.0, if ex_hov { 0.56 } else { 0.38 } * eff_a),
            );
            self.surface.stroke_rounded_rect(
                ex_r,
                9.0,
                0.85,
                (1.0, 1.0, 1.0, if ex_hov { 0.20 } else { 0.09 } * eff_a),
            );
        }

        // Compact monochrome check indicator on left of "Strip EXIF"
        let dcx = ex_r.left + 12.0;
        let dcy = (ex_r.top + ex_r.bottom) * 0.5;
        if strip_on {
            self.surface
                .fill_ellipse(dcx, dcy, 3.2, 3.2, (0.94, 0.95, 0.98, 0.96 * eff_a));
        } else {
            self.surface
                .stroke_ellipse(dcx, dcy, 3.2, 3.2, 1.0, (0.62, 0.66, 0.74, 0.78 * eff_a));
        }
        self.surface.draw_text_themed(
            cfg,
            "Strip EXIF",
            &self.fmt_tiny,
            rect_f(
                ex_r.left + 21.0,
                ex_r.top,
                (ex_r.right - ex_r.left - 25.0).max(20.0),
                ex_r.bottom - ex_r.top,
            ),
            if strip_on {
                (0.96, 0.97, 0.99, 0.98 * eff_a)
            } else {
                (0.72, 0.76, 0.84, 0.86 * eff_a)
            },
        );
        if enabled {
            self.hits.push(HitBox {
                rect: ex_r,
                target: HitTarget::ConverterToggleStripMetadata,
            });
        }
    }

    fn draw_batch_queue(
        &mut self,
        cfg: &AppConfig,
        layout: &PrismStudioLayout,
        shelf: &ShelfStore,
        a: f32,
    ) {
        let qr = layout.queue_r;
        self.draw_glass_plate(qr, 12.0, a, 0.26);

        if self.converter_ui.queue.is_empty() {
            self.converter_ui.queue_scroll = 0.0;
            self.converter_ui.queue_max_scroll = 0.0;
            let shelf_candidates: Vec<(String, PathBuf)> = shelf
                .items()
                .iter()
                .filter_map(|item| match &item.kind {
                    ShelfKind::File {
                        path,
                        name,
                        is_dir: false,
                        ..
                    } => {
                        let pb = PathBuf::from(path);
                        is_convertible_file(&pb).then_some((name.clone(), pb))
                    }
                    _ => None,
                })
                .take(3)
                .collect();

            let prompt_y = if shelf_candidates.is_empty() {
                (qr.top + qr.bottom) * 0.5 - 10.0
            } else {
                qr.top + 54.0
            };
            self.surface.draw_text_themed(
                cfg,
                "Add or drop up to 12 images / PDFs",
                &self.fmt_sub_center,
                rect_f(
                    qr.left + 14.0,
                    prompt_y,
                    (qr.right - qr.left - 28.0).max(60.0),
                    20.0,
                ),
                (0.68, 0.72, 0.80, 0.86 * a),
            );

            if !shelf_candidates.is_empty() {
                let chip_y = prompt_y + 34.0;
                let chip_h = 24.0;
                let mut cx = qr.left + 12.0;
                let max_r = qr.right - 12.0;
                self.surface.draw_text_themed(
                    cfg,
                    "Shelf:",
                    &self.fmt_tiny,
                    rect_f(cx, chip_y + 4.0, 36.0, 16.0),
                    (0.60, 0.64, 0.72, 0.84 * a),
                );
                cx += 38.0;
                for (name, pb) in shelf_candidates {
                    let chip_w = (name.chars().count() as f32 * 5.8 + 20.0).clamp(58.0, 114.0);
                    if cx + chip_w > max_r {
                        break;
                    }
                    let chip_r = rect_f(cx, chip_y, chip_w, chip_h);
                    let hov = self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, chip_r));
                    self.surface.fill_rounded_rect(
                        chip_r,
                        12.0,
                        (1.0, 1.0, 1.0, if hov { 0.18 } else { 0.09 } * a),
                    );
                    self.surface.stroke_rounded_rect(
                        chip_r,
                        12.0,
                        0.8,
                        (1.0, 1.0, 1.0, if hov { 0.24 } else { 0.12 } * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &name,
                        &self.fmt_tiny_center,
                        rect_f(chip_r.left + 7.0, chip_r.top + 3.0, chip_w - 14.0, 18.0),
                        (0.92, 0.95, 1.0, 0.94 * a),
                    );
                    self.hits.push(HitBox {
                        rect: chip_r,
                        target: HitTarget::ConverterAddFile(pb),
                    });
                    cx += chip_w + 6.0;
                }
            }
            return;
        }

        // Scrollable batch rows clipped strictly inside queue_r
        let count = self.converter_ui.queue.len();
        let vp_h = (qr.bottom - qr.top - QUEUE_INNER_PAD * 2.0).max(20.0);
        let content_h = count as f32 * QUEUE_ROW_H
            + count.saturating_sub(1) as f32 * QUEUE_ROW_GAP;
        self.converter_ui.queue_max_scroll = (content_h - vp_h).max(0.0);
        self.converter_ui.queue_scroll = self
            .converter_ui
            .queue_scroll
            .clamp(0.0, self.converter_ui.queue_max_scroll);

        let clip_r = rect_f(
            qr.left + 3.0,
            qr.top + 3.0,
            (qr.right - qr.left - 6.0).max(20.0),
            (qr.bottom - qr.top - 6.0).max(20.0),
        );
        let clipped = self.surface.push_rounded_clip(clip_r, 9.0);

        let working = self.converter_ui.batch.working;
        let current_idx = self.converter_ui.batch.current_index;
        let out_fmt_lbl = self.converter_ui.format.label();
        let has_scrollbar = self.converter_ui.queue_max_scroll > 0.5;
        let row_w = (qr.right - qr.left - QUEUE_INNER_PAD * 2.0 - if has_scrollbar { 6.0 } else { 0.0 }).max(80.0);
        let queue_snapshot = self.converter_ui.queue.clone();

        for (idx, path) in queue_snapshot.iter().enumerate() {
            let row_y = qr.top + QUEUE_INNER_PAD + idx as f32 * (QUEUE_ROW_H + QUEUE_ROW_GAP)
                - self.converter_ui.queue_scroll;
            if row_y + QUEUE_ROW_H < clip_r.top - 2.0 || row_y > clip_r.bottom + 2.0 {
                continue;
            }
            let row_r = rect_f(qr.left + QUEUE_INNER_PAD, row_y, row_w, QUEUE_ROW_H);
            let row_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, row_r) && point_in_rect(mx, my, clip_r));
            let is_active_job = working && idx == current_idx;

            self.surface.fill_rounded_rect(
                row_r,
                9.0,
                if is_active_job {
                    (0.24, 0.26, 0.32, 0.62 * a)
                } else if row_hov {
                    (1.0, 1.0, 1.0, 0.08 * a)
                } else {
                    (1.0, 1.0, 1.0, 0.035 * a)
                },
            );
            if is_active_job {
                self.surface.stroke_rounded_rect(
                    row_r,
                    9.0,
                    0.85,
                    (0.90, 0.93, 0.98, 0.30 * a),
                );
            }

            // Extension badge
            let ext = source_ext_badge(path);
            let badge_r = rect_f(row_r.left + 7.0, row_r.top + 9.0, 38.0, 22.0);
            self.surface.fill_rounded_rect(
                badge_r,
                6.0,
                (36.0 / 255.0, 38.0 / 255.0, 46.0 / 255.0, 0.84 * a),
            );
            self.surface
                .stroke_rounded_rect(badge_r, 6.0, 0.75, (1.0, 1.0, 1.0, 0.14 * a));
            self.surface.draw_text_themed(
                cfg,
                &ext,
                &self.fmt_micro,
                badge_r,
                (0.90, 0.92, 0.96, 0.96 * a),
            );

            // Right-side controls (Remove 'x', optional Reveal, optional emerald '-XX%' pill)
            let mut right_edge = row_r.right - 6.0;
            let remove_r = rect_f(right_edge - 22.0, row_r.top + 9.0, 22.0, 22.0);
            let rem_hov = !working
                && self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, remove_r) && point_in_rect(mx, my, clip_r));
            let rcx = (remove_r.left + remove_r.right) * 0.5;
            let rcy = (remove_r.top + remove_r.bottom) * 0.5;
            if rem_hov {
                self.surface
                    .fill_ellipse(rcx, rcy, 10.0, 10.0, (1.0, 1.0, 1.0, 0.14 * a));
            }
            self.draw_close_x_icon(
                rcx,
                rcy,
                3.2,
                (
                    0.88,
                    0.90,
                    0.95,
                    if working {
                        0.28
                    } else if rem_hov {
                        1.0
                    } else {
                        0.68
                    } * a,
                ),
            );
            if !working {
                if let Some(hit_r) = super::clip_hit_rect(remove_r, clip_r) {
                    self.hits.push(HitBox {
                        rect: hit_r,
                        target: HitTarget::ConverterRemoveAt(idx),
                    });
                }
            }
            right_edge = remove_r.left - 4.0;

            let result_opt = self.converter_ui.result_for(path).cloned();
            if let Some(ref res) = result_opt {
                if let Some(first_out) = res.output_paths.first() {
                    let rev_r = rect_f(right_edge - 22.0, row_r.top + 9.0, 22.0, 22.0);
                    let rev_hov = self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, rev_r) && point_in_rect(mx, my, clip_r));
                    let fcx = (rev_r.left + rev_r.right) * 0.5;
                    let fcy = (rev_r.top + rev_r.bottom) * 0.5;
                    if rev_hov {
                        self.surface
                            .fill_ellipse(fcx, fcy, 10.0, 10.0, (1.0, 1.0, 1.0, 0.14 * a));
                    }
                    self.draw_folder_icon(
                        fcx,
                        fcy,
                        0.76,
                        (0.90, 0.93, 0.98, if rev_hov { 1.0 } else { 0.80 } * a),
                    );
                    if let Some(hit_r) = super::clip_hit_rect(rev_r, clip_r) {
                        self.hits.push(HitBox {
                            rect: hit_r,
                            target: HitTarget::External(IslandAction::RevealConvertedFile(
                                first_out.clone(),
                            )),
                        });
                    }
                    right_edge = rev_r.left - 5.0;
                }

                if res.error.is_none() && res.saved_pct > 0 {
                    let pct_lbl = format!("-{}%", res.saved_pct);
                    let pill_w = 40.0;
                    let pill_r = rect_f(right_edge - pill_w, row_r.top + 10.0, pill_w, 20.0);
                    self.surface
                        .fill_rounded_rect(pill_r, 8.0, (0.14, 0.72, 0.44, 0.18 * a));
                    self.surface
                        .stroke_rounded_rect(pill_r, 8.0, 0.75, (0.28, 0.86, 0.56, 0.42 * a));
                    self.surface.draw_text_themed(
                        cfg,
                        &pct_lbl,
                        &self.fmt_micro,
                        pill_r,
                        (0.54, 0.96, 0.72, 0.98 * a),
                    );
                    right_edge = pill_r.left - 6.0;
                }
            }

            // Filename + sub-line
            let text_x = badge_r.right + 9.0;
            let text_w = (right_edge - text_x).max(36.0);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            self.surface.draw_text_themed(
                cfg,
                &name,
                &self.fmt_sub,
                rect_f(text_x, row_r.top + 4.0, text_w, 16.0),
                (0.95, 0.96, 0.99, 0.96 * a),
            );

            let (sub_lbl, sub_col) = if let Some(ref res) = result_opt {
                if let Some(ref err) = res.error {
                    (err.clone(), (0.86, 0.88, 0.92, 0.92 * a))
                } else {
                    (
                        format!(
                            "{} → {} · {}",
                            format_file_size(res.input_bytes),
                            format_file_size(res.output_bytes),
                            out_fmt_lbl
                        ),
                        (0.68, 0.74, 0.82, 0.88 * a),
                    )
                }
            } else if is_active_job {
                ("Converting...".to_string(), (0.90, 0.94, 1.0, 0.92 * a))
            } else if let Some(&sz) = self.converter_ui.file_sizes.get(path) {
                (
                    format!("{} · Ready", format_file_size(sz)),
                    (0.62, 0.66, 0.74, 0.84 * a),
                )
            } else {
                ("Ready".to_string(), (0.62, 0.66, 0.74, 0.80 * a))
            };
            self.surface.draw_text_themed(
                cfg,
                &sub_lbl,
                &self.fmt_tiny,
                rect_f(text_x, row_r.top + 21.0, text_w, 14.0),
                sub_col,
            );
        }

        if clipped {
            self.surface.pop_rounded_clip();
        }

        // Subtle brushed-platinum scrollbar thumb when scrollable
        if has_scrollbar {
            let track_top = qr.top + 8.0;
            let track_h = (qr.bottom - qr.top - 16.0).max(20.0);
            let thumb_h = (track_h * (vp_h / content_h.max(1.0))).clamp(22.0, track_h);
            let scroll_frac = (self.converter_ui.queue_scroll / self.converter_ui.queue_max_scroll)
                .clamp(0.0, 1.0);
            let thumb_y = track_top + (track_h - thumb_h) * scroll_frac;
            self.surface.fill_rounded_rect(
                rect_f(qr.right - 5.5, thumb_y, 2.5, thumb_h),
                1.25,
                (0.86, 0.88, 0.94, 0.32 * a),
            );
        }
    }

    fn draw_converter_footer(&mut self, cfg: &AppConfig, layout: &PrismStudioLayout, a: f32) {
        let working = self.converter_ui.batch.working;

        // Left: Save Folder picker pill (folder icon + basename)
        let fr = layout.folder_btn_r;
        let f_hov = !working
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, fr));
        self.surface.draw_glass_button_capsule(
            cfg,
            fr,
            11.0,
            GlassButtonStyle::DarkGlass,
            if f_hov { 1.0 } else { 0.0 },
            0.0,
            if working { 0.45 * a } else { a },
        );
        let f_cy = (fr.top + fr.bottom) * 0.5;
        self.draw_folder_icon(
            fr.left + 16.0,
            f_cy,
            0.85,
            (0.88, 0.91, 0.96, if f_hov { 1.0 } else { 0.86 } * a),
        );
        let folder_lbl = self.converter_ui.output_folder_label();
        self.surface.draw_text_themed(
            cfg,
            &folder_lbl,
            &self.fmt_sub,
            rect_f(
                fr.left + 29.0,
                fr.top,
                (fr.right - fr.left - 37.0).max(24.0),
                fr.bottom - fr.top,
            ),
            (0.90, 0.92, 0.96, if f_hov { 1.0 } else { 0.88 } * a),
        );
        if !working {
            self.hits.push(HitBox {
                rect: fr,
                target: HitTarget::External(IslandAction::PickConvertOutputDir),
            });
        }

        // Right: icon-only '+' Add Files button
        let add_enabled = !working && self.converter_ui.queue.len() < MAX_BATCH_FILES;
        let ar = layout.add_btn_r;
        let a_hov = add_enabled
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, ar));
        self.surface.draw_glass_button_capsule(
            cfg,
            ar,
            11.0,
            GlassButtonStyle::DarkGlass,
            if a_hov { 1.0 } else { 0.0 },
            0.0,
            if add_enabled { a } else { 0.42 * a },
        );
        self.draw_plus_icon(
            (ar.left + ar.right) * 0.5,
            (ar.top + ar.bottom) * 0.5,
            5.2,
            (
                0.94,
                0.96,
                1.0,
                if a_hov {
                    1.0
                } else if add_enabled {
                    0.90
                } else {
                    0.42
                } * a,
            ),
        );
        if add_enabled {
            self.hits.push(HitBox {
                rect: ar,
                target: HitTarget::External(IslandAction::BrowseConvertFiles),
            });
        }

        // Rightmost: primary platinum Convert button
        let can_convert = self.converter_ui.can_convert();
        let cr = layout.convert_btn_r;
        let c_hov = can_convert
            && self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, cr));
        self.surface.draw_glass_button_capsule(
            cfg,
            cr,
            11.0,
            if can_convert {
                GlassButtonStyle::LightGlass
            } else {
                GlassButtonStyle::DarkGlass
            },
            if c_hov { 1.0 } else { 0.0 },
            0.0,
            if can_convert { a } else { 0.45 * a },
        );
        let btn_lbl = if working {
            "Converting..."
        } else {
            "Convert"
        };
        let btn_ink = if can_convert {
            (0.08, 0.09, 0.12, 0.98 * a)
        } else {
            (0.76, 0.80, 0.86, 0.62 * a)
        };
        self.surface.draw_text(btn_lbl, &self.fmt_center, cr, btn_ink);
        if let Some(req) = self.converter_ui.build_batch_request() {
            self.hits.push(HitBox {
                rect: cr,
                target: HitTarget::External(IslandAction::SubmitConvertBatch(req)),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_converter_segment_btn(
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
    fn prism_converter_state_guards_pdf_heic_working_and_12_file_cap() {
        let mut st = ConverterUiState::new(false);
        assert!(!st.can_convert());

        // Adding a PDF while target is PDF auto-switches to PNG
        st.format = ConvertFormat::Pdf;
        assert_eq!(st.add_files(&[PathBuf::from(r"C:\tmp\report.pdf")]), 1);
        assert_eq!(st.format, ConvertFormat::Png);
        assert!(st.can_convert());

        // Deduplication ignores same path regardless of ASCII case
        assert_eq!(st.add_files(&[PathBuf::from(r"c:\TMP\REPORT.PDF")]), 0);
        assert_eq!(st.queue.len(), 1);

        // Non-convertible files ignored, cap strictly enforces MAX_BATCH_FILES (12)
        let mut many = vec![PathBuf::from(r"C:\tmp\readme.txt")];
        for i in 0..16 {
            many.push(PathBuf::from(format!(r"C:\tmp\photo_{i}.png")));
        }
        let added = st.add_files(&many);
        assert_eq!(added, MAX_BATCH_FILES - 1);
        assert_eq!(st.queue.len(), MAX_BATCH_FILES);

        // HEIC blocked when codec unavailable
        st.format = ConvertFormat::Heic;
        assert!(!st.can_convert());
        assert!(st.build_batch_request().is_none());

        // JPG enabled; working blocks double submit and edits
        st.format = ConvertFormat::Jpg;
        let req = st.build_batch_request().expect("batch request ready");
        assert_eq!(req.items.len(), MAX_BATCH_FILES);
        assert_eq!(req.quality_pct, 80);
        assert!(req.strip_metadata);

        st.batch.working = true;
        assert!(!st.can_convert());
        assert!(!st.remove_at(0));
    }

    #[test]
    fn quality_slider_drag_value_mapping_covers_10_to_100() {
        let rail = rect_f(300.0, 80.0, 200.0, 4.0);
        assert_eq!(quality_pct_from_x(250.0, rail), 10);
        assert_eq!(quality_pct_from_x(300.0, rail), 10);
        assert_eq!(quality_pct_from_x(400.0, rail), 55);
        assert_eq!(quality_pct_from_x(500.0, rail), 100);
        assert_eq!(quality_pct_from_x(620.0, rail), 100);
    }

    #[test]
    fn prism_converter_layout_bounds_and_hit_testing_clean_at_full_and_narrow_widths() {
        for width in [300.0f32, 460.0, DETAIL_W] {
            let x0 = (ISLAND_HOST_W as f32 - width) * 0.5;
            let y0 = TOP_MARGIN;
            let content_y = y0 + CONTENT_TOP_OFFSET;
            let pill_bottom = y0 + CONVERTER_EXPANDED_H;
            assert!(pill_bottom <= ISLAND_HOST_H as f32);

            let layout = prism_studio_layout(x0, content_y, width);
            assert!(layout.chamber_r.left < layout.chamber_r.right);
            assert!(layout.chamber_r.right < layout.queue_r.left);
            assert!(layout.queue_r.left < layout.queue_r.right);
            assert!(layout.queue_r.bottom < layout.convert_btn_r.top);
            assert!(layout.convert_btn_r.bottom <= pill_bottom - 6.0);
            assert!(layout.folder_btn_r.right < layout.add_btn_r.left);
            assert!(layout.add_btn_r.right < layout.convert_btn_r.left);
            assert!(layout.quality_rail_r.left < layout.quality_rail_r.right);
            assert!(layout.size_btns[3].right < layout.strip_exif_r.left);
            for btn in layout.format_btns {
                assert!(btn.left >= layout.chamber_r.left && btn.right <= layout.chamber_r.right);
            }
        }

        // Hit-testing Size presets, Strip EXIF, and Format buttons at DETAIL_W
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let content_y = y0 + CONTENT_TOP_OFFSET;
        let layout = prism_studio_layout(x0, content_y, DETAIL_W);
        let pill = rect_f(x0, y0, DETAIL_W, CONVERTER_EXPANDED_H);
        let mut hits = Vec::new();
        for (i, &fmt) in ConvertFormat::ALL.iter().enumerate() {
            hits.push(HitBox {
                rect: layout.format_btns[i],
                target: HitTarget::ConverterSetFormat(fmt),
            });
        }
        for (i, &sz) in ConvertSizePreset::ALL.iter().enumerate() {
            hits.push(HitBox {
                rect: layout.size_btns[i],
                target: HitTarget::ConverterSetSize(sz),
            });
        }
        hits.push(HitBox {
            rect: layout.strip_exif_r,
            target: HitTarget::ConverterToggleStripMetadata,
        });

        let k2_r = layout.size_btns[2];
        assert!(matches!(
            resolve_island_click(
                (k2_r.left + k2_r.right) * 0.5,
                (k2_r.top + k2_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::ConverterSetSize(ConvertSizePreset::Max2K))
        ));

        let ex = layout.strip_exif_r;
        assert!(matches!(
            resolve_island_click(
                (ex.left + ex.right) * 0.5,
                (ex.top + ex.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::ConverterToggleStripMetadata)
        ));
    }

    #[test]
    fn two_and_three_zone_drop_routing_enforces_exact_card_bounds_and_rejects_padding_and_gaps() {
        let x0 = (ISLAND_HOST_W as f32 - DRAG_OVERLAY_W) * 0.5;
        let pill = rect_f(x0, TOP_MARGIN, DRAG_OVERLAY_W, DRAG_OVERLAY_H);
        assert!(pill.left >= 0.0 && pill.right <= ISLAND_HOST_W as f32);

        // 3-zone convertible layout: Quick Shelf | Convert | QR Drop
        let (shelf_r, convert_r_opt, qr_r) =
            split_drop_zone_rects(pill.left, pill.top, DRAG_OVERLAY_W, DRAG_OVERLAY_H, true)
                .expect("3-zone layout fits inside DRAG_OVERLAY_W x DRAG_OVERLAY_H");
        let convert_r = convert_r_opt.expect("3-zone layout returns convert card rect");
        assert!(shelf_r.right < convert_r.left);
        assert!(convert_r.right < qr_r.left);
        let w1 = shelf_r.right - shelf_r.left;
        let w2 = convert_r.right - convert_r.left;
        let w3 = qr_r.right - qr_r.left;
        assert!((w1 - w2).abs() < 0.01 && (w2 - w3).abs() < 0.01);

        let shelf_c = ((shelf_r.left + shelf_r.right) * 0.5, (shelf_r.top + shelf_r.bottom) * 0.5);
        let conv_c = ((convert_r.left + convert_r.right) * 0.5, (convert_r.top + convert_r.bottom) * 0.5);
        let qr_c = ((qr_r.left + qr_r.right) * 0.5, (qr_r.top + qr_r.bottom) * 0.5);

        assert_eq!(hit_drop_zone_card(pill, Some(shelf_c), true), Some(DropZone::Shelf));
        assert_eq!(hit_drop_zone_card(pill, Some(conv_c), true), Some(DropZone::Convert));
        assert_eq!(hit_drop_zone_card(pill, Some(qr_c), true), Some(DropZone::QrDrop));

        // Reject outer margins (X and Y) and inter-card gaps
        let gap_1_x = (shelf_r.right + convert_r.left) * 0.5;
        let gap_2_x = (convert_r.right + qr_r.left) * 0.5;
        assert_eq!(hit_drop_zone_card(pill, Some((gap_1_x, shelf_c.1)), true), None);
        assert_eq!(hit_drop_zone_card(pill, Some((gap_2_x, shelf_c.1)), true), None);
        assert_eq!(hit_drop_zone_card(pill, Some((pill.left + 4.0, shelf_c.1)), true), None);
        assert_eq!(hit_drop_zone_card(pill, Some((pill.right - 4.0, shelf_c.1)), true), None);
        assert_eq!(hit_drop_zone_card(pill, Some((conv_c.0, pill.top + 4.0)), true), None);
        assert_eq!(hit_drop_zone_card(pill, Some((qr_c.0, pill.bottom - 4.0)), true), None);

        // 2-zone non-convertible layout: Quick Shelf | QR Drop
        let (s2, c2_opt, q2) =
            split_drop_zone_rects(pill.left, pill.top, DRAG_OVERLAY_W, DRAG_OVERLAY_H, false)
                .expect("2-zone layout fits inside DRAG_OVERLAY_W x DRAG_OVERLAY_H");
        assert!(c2_opt.is_none());
        assert!(s2.right < q2.left);
        assert!(((s2.right - s2.left) - (q2.right - q2.left)).abs() < 0.01);
        let s2_c = ((s2.left + s2.right) * 0.5, (s2.top + s2.bottom) * 0.5);
        let q2_c = ((q2.left + q2.right) * 0.5, (q2.top + q2.bottom) * 0.5);
        let gap2 = (s2.right + q2.left) * 0.5;

        assert_eq!(hit_drop_zone_card(pill, Some(s2_c), false), Some(DropZone::Shelf));
        assert_eq!(hit_drop_zone_card(pill, Some(q2_c), false), Some(DropZone::QrDrop));
        assert_eq!(hit_drop_zone_card(pill, Some((gap2, s2_c.1)), false), None);
        assert_eq!(hit_drop_zone_card(pill, Some((q2_c.0, pill.top + 3.0)), false), None);

        // Routing checks
        let img1 = PathBuf::from(r"C:\tmp\photo1.png");
        let img2 = PathBuf::from(r"C:\tmp\photo2.jpg");
        let zip = PathBuf::from(r"C:\tmp\archive.zip");
        assert_eq!(
            route_dropped_files(&[zip.clone(), img1.clone(), img2.clone()], DropZone::Convert),
            DropRoute::Convert(vec![img1.clone(), img2.clone()])
        );
        assert_eq!(
            route_dropped_files(&[zip.clone(), img1.clone()], DropZone::QrDrop),
            DropRoute::QrDrop(vec![zip.clone(), img1.clone()])
        );
        assert_eq!(
            route_dropped_files(&[zip.clone(), img1.clone()], DropZone::Shelf),
            DropRoute::Shelf
        );

        // Non-convertible files dropped on right half route to QrDrop
        assert_eq!(
            resolve_drop_route_at_point(pill, std::slice::from_ref(&zip), false, Some(q2_c)),
            DropRoute::QrDrop(vec![zip.clone()])
        );

        // Multi-file cap at MAX_BATCH_FILES / MAX_QR_SEND_FILES (12)
        let batch_15: Vec<PathBuf> = (0..15)
            .map(|i| PathBuf::from(format!(r"C:\tmp\img_{i}.jpg")))
            .collect();
        match resolve_drop_route_at_point(pill, &batch_15, true, Some(conv_c)) {
            DropRoute::Convert(paths) => assert_eq!(paths.len(), MAX_BATCH_FILES),
            other => panic!("expected Convert batch, got {other:?}"),
        }
        match resolve_drop_route_at_point(pill, &batch_15, true, Some(qr_c)) {
            DropRoute::QrDrop(paths) => assert_eq!(paths.len(), MAX_QR_SEND_FILES),
            other => panic!("expected QrDrop batch, got {other:?}"),
        }

        // Left card routes to Shelf
        assert_eq!(
            resolve_drop_route_at_point(pill, &[zip, img1], true, Some(shelf_c)),
            DropRoute::Shelf
        );
    }

    #[test]
    fn drop_overlay_cards_stay_strictly_contained_across_narrow_and_full_widths() {
        for allow_convert in [false, true] {
            for w in [0.0f32, 78.0, 148.0, 308.0, DRAG_OVERLAY_W, DETAIL_W] {
                for h in [0.0f32, 40.0, 64.0, DRAG_OVERLAY_H] {
                    let x0 = 10.0;
                    let y0 = TOP_MARGIN;
                    let res = split_drop_zone_rects(x0, y0, w, h, allow_convert);
                    if w < 96.0 || h < 64.0 {
                        assert!(
                            res.is_none(),
                            "narrow overlay ({w}x{h}) must omit cards instead of overflowing"
                        );
                        continue;
                    }
                    let (shelf_r, conv_opt, qr_r) = res.expect("valid drop cards");
                    let mut cards = vec![shelf_r];
                    if let Some(c) = conv_opt {
                        cards.push(c);
                    }
                    cards.push(qr_r);
                    for r in &cards {
                        assert!(
                            r.left >= x0 && r.right <= x0 + w + 0.001,
                            "X overflow at {w}x{h}: {r:?} vs [{x0}..{}]",
                            x0 + w
                        );
                        assert!(
                            r.top >= y0 && r.bottom <= y0 + h + 0.001,
                            "Y overflow at {w}x{h}: {r:?} vs [{y0}..{}]",
                            y0 + h
                        );
                        assert!(r.left < r.right && r.top < r.bottom);
                    }
                    for pair in cards.windows(2) {
                        assert!(
                            pair[0].right <= pair[1].left + 0.001,
                            "overlapping cards at {w}x{h}: {:?} vs {:?}",
                            pair[0],
                            pair[1]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn removing_batch_item_recomputes_total_saved_bytes_immediately() {
        let mut st = ConverterUiState::new(true);
        let p1 = PathBuf::from(r"C:\tmp\a.png");
        let p2 = PathBuf::from(r"C:\tmp\b.png");
        st.add_files(&[p1.clone(), p2.clone()]);
        st.batch = ConvertBatchSnapshot {
            working: false,
            current_index: 2,
            total: 2,
            items: vec![
                ConvertItemResult {
                    source_path: p1.clone(),
                    file_name: "a.png".into(),
                    input_bytes: 2_000_000,
                    output_paths: vec![PathBuf::from(r"C:\out\a-converted.jpg")],
                    output_bytes: 500_000,
                    saved_pct: 75,
                    error: None,
                },
                ConvertItemResult {
                    source_path: p2.clone(),
                    file_name: "b.png".into(),
                    input_bytes: 1_000_000,
                    output_paths: vec![PathBuf::from(r"C:\out\b-converted.jpg")],
                    output_bytes: 400_000,
                    saved_pct: 60,
                    error: None,
                },
            ],
            total_input_bytes: 3_000_000,
            total_output_bytes: 900_000,
            summary: Some("Converted 2 of 2 files".into()),
            error: None,
        };
        assert_eq!(st.batch.total_saved_bytes(), 2_100_000);

        assert!(st.remove_at(0));
        assert_eq!(st.batch.items.len(), 1);
        assert_eq!(st.batch.total_input_bytes, 1_000_000);
        assert_eq!(st.batch.total_output_bytes, 400_000);
        assert_eq!(st.batch.total_saved_bytes(), 600_000);

        assert!(st.remove_at(0));
        assert_eq!(st.batch.total_saved_bytes(), 0);
        assert!(st.batch.items.is_empty());
    }

    #[test]
    fn cancelling_slider_drag_mid_gesture_consumes_pending_mouse_up_once() {
        let mut st = ConverterUiState::new(true);
        let rail = rect_f(300.0, 80.0, 200.0, 4.0);
        st.last_quality_rail = Some(rail);
        st.dragging_quality = true;

        // Mid-drag cancellation (e.g. toast / page switch / Escape / WM_CAPTURECHANGED)
        assert!(st.cancel_slider_drag());
        assert!(!st.dragging_quality);
        assert!(st.suppress_next_click);

        // Pending WM_LBUTTONUP is consumed so no stray IslandClick fires
        assert!(st.finish_or_consume_slider_up(400.0));
        assert!(!st.suppress_next_click);
        // Subsequent normal click up is NOT consumed
        assert!(!st.finish_or_consume_slider_up(400.0));
    }
}
