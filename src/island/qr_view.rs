use super::{
    clip_hit_rect, detail_header_settings_rect_opt, island_shelf_visible_items, DynamicIslandView,
    HitBox, HitTarget, IslandAction, DETAIL_HEADER_H, DETAIL_HEADER_TOP,
};
use crate::config::AppConfig;
use crate::gfx::dcomp::{point_in_rect, rect_f, GlassButtonStyle};
use crate::island::converter_view::{format_file_size, source_ext_badge};
use crate::sys::converter::probe_local_source_file_size;
use crate::sys::qr_transfer::{
    QrMatrix, QrMode, QrSessionState, QrSnapshot, MAX_QR_SEND_FILES,
};
use crate::sys::shelf::{ShelfKind, ShelfStore};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

pub(super) const QR_EXPANDED_H: f32 = 388.0;

const LIST_ROW_H: f32 = 40.0;
const LIST_ROW_GAP: f32 = 4.0;
const LIST_INNER_PAD: f32 = 6.0;
const QR_CARD_SIDE: f32 = 188.0;
const QR_QUIET_MODULES: usize = 4;
const MAX_QR_MODULES: usize = 177;

fn normalized_path_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

pub fn format_qr_countdown(remaining_secs: u64) -> String {
    let mins = remaining_secs / 60;
    let secs = remaining_secs % 60;
    format!("{mins}:{secs:02}")
}

pub fn folder_leaf_label(dir: &Path) -> String {
    dir.file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let raw = dir.to_string_lossy();
            let trimmed = raw.trim().trim_end_matches(['\\', '/']);
            if trimmed.is_empty() {
                "Downloads".to_string()
            } else {
                trimmed.to_string()
            }
        })
}

pub fn transfer_progress_pct(bytes: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    ((bytes.min(total) as f64 / total as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QrModuleLayout {
    pub origin_x: f32,
    pub origin_y: f32,
    pub cell_size: f32,
    pub quiet_zone_dip: f32,
}

/// Computes crisp integer-snapped module placement inside `card` while guaranteeing
/// a quiet zone of at least 4 modules on every side of the QR matrix.
/// Returns `None` if matrix dimensions are invalid, `modules.len()` mismatches `size * size`,
/// or `card` is too small for integer `>= 1.0` DIP modules with a 4-module quiet zone.
pub fn qr_module_layout(card: D2D_RECT_F, qr: &QrMatrix) -> Option<QrModuleLayout> {
    if qr.size == 0 || qr.size > MAX_QR_MODULES {
        return None;
    }
    let expected_modules = qr.size.checked_mul(qr.size)?;
    if qr.modules.len() != expected_modules {
        return None;
    }
    let card_w = card.right - card.left;
    let card_h = card.bottom - card.top;
    let card_side = card_w.min(card_h);
    if !card_side.is_finite() || card_side <= 0.0 {
        return None;
    }
    let total_units = (qr.size + QR_QUIET_MODULES * 2) as f32;
    let cell_size = (card_side / total_units).floor();
    if !cell_size.is_finite() || cell_size < 1.0 {
        return None;
    }
    let grid_side = cell_size * qr.size as f32;
    let min_quiet = QR_QUIET_MODULES as f32 * cell_size;

    let mut origin_x = (card.left + (card_w - grid_side) * 0.5).floor();
    if origin_x < card.left + min_quiet {
        origin_x = (card.left + min_quiet).ceil();
    }
    if origin_x + grid_side > card.right - min_quiet {
        return None;
    }

    let mut origin_y = (card.top + (card_h - grid_side) * 0.5).floor();
    if origin_y < card.top + min_quiet {
        origin_y = (card.top + min_quiet).ceil();
    }
    if origin_y + grid_side > card.bottom - min_quiet {
        return None;
    }

    let quiet_left = origin_x - card.left;
    let quiet_right = card.right - (origin_x + grid_side);
    let quiet_top = origin_y - card.top;
    let quiet_bottom = card.bottom - (origin_y + grid_side);
    let quiet_zone_dip = quiet_left
        .min(quiet_right)
        .min(quiet_top)
        .min(quiet_bottom)
        .max(0.0);
    if quiet_zone_dip < min_quiet {
        return None;
    }
    Some(QrModuleLayout {
        origin_x,
        origin_y,
        cell_size,
        quiet_zone_dip,
    })
}

pub struct QrUiState {
    pub selected_mode: QrMode,
    pub snapshot: QrSnapshot,
    pub staged_paths: Vec<PathBuf>,
    pub file_sizes: HashMap<PathBuf, u64>,
    size_rxs: Vec<mpsc::Receiver<(PathBuf, Option<u64>)>>,
    pub added_to_shelf: HashSet<String>,
    pub list_scroll: f32,
    pub list_max_scroll: f32,
}

impl QrUiState {
    pub fn new(initial_snapshot: QrSnapshot) -> Self {
        Self {
            selected_mode: initial_snapshot.mode,
            snapshot: initial_snapshot,
            staged_paths: Vec::new(),
            file_sizes: HashMap::new(),
            size_rxs: Vec::new(),
            added_to_shelf: HashSet::new(),
            list_scroll: 0.0,
            list_max_scroll: 0.0,
        }
    }

    pub fn set_snapshot(&mut self, snap: QrSnapshot) {
        let was_active_send =
            self.snapshot.state == QrSessionState::Active && self.snapshot.mode == QrMode::Send;
        let is_active_send =
            snap.state == QrSessionState::Active && snap.mode == QrMode::Send;

        if is_active_send {
            self.selected_mode = QrMode::Send;
            self.staged_paths = snap.send_files.iter().map(|f| f.path.clone()).collect();
            for f in &snap.send_files {
                self.file_sizes.insert(f.path.clone(), f.size_bytes);
            }
        } else if snap.state == QrSessionState::Active && snap.mode == QrMode::Receive {
            self.selected_mode = QrMode::Receive;
        } else if was_active_send && snap.state == QrSessionState::Idle {
            // QrTransferService is the single source of truth: once an active Send session
            // ends (removing the last file, clearing, stopping, or expiring), never retain
            // ghost files in staged_paths that could be silently reshared on the next drop.
            self.staged_paths.clear();
            self.list_scroll = 0.0;
            self.list_max_scroll = 0.0;
        }
        self.snapshot = snap;
    }

    pub fn is_active(&self) -> bool {
        self.snapshot.state == QrSessionState::Active
    }

    pub fn is_active_send(&self) -> bool {
        self.snapshot.state == QrSessionState::Active && self.snapshot.mode == QrMode::Send
    }

    pub fn set_mode(&mut self, mode: QrMode) {
        if self.selected_mode != mode {
            self.selected_mode = mode;
            self.list_scroll = 0.0;
            self.list_max_scroll = 0.0;
        }
    }

    /// Stages local files for Send mode (deduplicated case-insensitively, capped at `MAX_QR_SEND_FILES`).
    /// Probes file sizes on a background thread so the UI thread never blocks on disk I/O.
    pub fn add_staged_files(&mut self, paths: &[PathBuf]) -> usize {
        let mut to_probe = Vec::new();
        let mut added = 0usize;
        for path in paths {
            if self.staged_paths.len() >= MAX_QR_SEND_FILES {
                break;
            }
            let key = normalized_path_key(path);
            if self
                .staged_paths
                .iter()
                .any(|p| normalized_path_key(p) == key)
            {
                continue;
            }
            self.staged_paths.push(path.clone());
            if !self.file_sizes.contains_key(path) {
                to_probe.push(path.clone());
            }
            added += 1;
        }
        if !to_probe.is_empty() {
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("qr-file-meta".into())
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
        added
    }

    pub fn replace_staged_files(&mut self, paths: &[PathBuf]) {
        self.staged_paths.clear();
        self.list_scroll = 0.0;
        self.list_max_scroll = 0.0;
        self.add_staged_files(paths);
    }

    pub fn remove_staged_at(&mut self, idx: usize) -> bool {
        if idx >= self.staged_paths.len() {
            return false;
        }
        self.staged_paths.remove(idx);
        if self.staged_paths.is_empty() {
            self.list_scroll = 0.0;
        }
        true
    }

    pub fn clear_staged(&mut self) {
        self.staged_paths.clear();
        self.list_scroll = 0.0;
        self.list_max_scroll = 0.0;
    }

    pub fn mark_added_to_shelf(&mut self, path: &Path) {
        self.added_to_shelf.insert(normalized_path_key(path));
    }

    pub fn is_added_to_shelf(&self, path: &Path) -> bool {
        self.added_to_shelf.contains(&normalized_path_key(path))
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

    pub fn scroll_list(&mut self, delta_steps: isize) -> bool {
        if self.list_max_scroll <= 0.5 {
            return false;
        }
        let next = (self.list_scroll + delta_steps as f32 * 36.0).clamp(0.0, self.list_max_scroll);
        if (next - self.list_scroll).abs() > 0.1 {
            self.list_scroll = next;
            true
        } else {
            false
        }
    }

    pub fn send_file_count(&self) -> usize {
        if self.is_active_send() {
            self.snapshot.send_files.len()
        } else {
            self.staged_paths.len()
        }
    }

    pub fn is_path_already_staged(&self, path: &Path) -> bool {
        let key = normalized_path_key(path);
        if self.is_active_send() {
            self.snapshot
                .send_files
                .iter()
                .any(|f| normalized_path_key(&f.path) == key)
        } else {
            self.staged_paths
                .iter()
                .any(|p| normalized_path_key(p) == key)
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct QrHeaderRightLayout {
    pub mode_switch_r: Option<D2D_RECT_F>,
    pub send_seg_r: Option<D2D_RECT_F>,
    pub recv_seg_r: Option<D2D_RECT_F>,
    pub countdown_r: Option<D2D_RECT_F>,
    pub stop_r: Option<D2D_RECT_F>,
}

pub(super) fn qr_header_right_rects(
    x0: f32,
    y0: f32,
    w: f32,
    is_active: bool,
) -> QrHeaderRightLayout {
    let btn_sz = 28.0;
    let cy = y0 + DETAIL_HEADER_TOP + (DETAIL_HEADER_H - btn_sz) * 0.5;
    let Some(settings_r) = detail_header_settings_rect_opt(x0, y0, w) else {
        return QrHeaderRightLayout {
            mode_switch_r: None,
            send_seg_r: None,
            recv_seg_r: None,
            countdown_r: None,
            stop_r: None,
        };
    };
    let min_left = x0 + 156.0;
    let mut cursor_right = settings_r.left - 8.0;

    if !w.is_finite() || cursor_right <= min_left + 12.0 {
        return QrHeaderRightLayout {
            mode_switch_r: None,
            send_seg_r: None,
            recv_seg_r: None,
            countdown_r: None,
            stop_r: None,
        };
    }

    let stop_r = if is_active && cursor_right - btn_sz >= min_left {
        let r = rect_f(cursor_right - btn_sz, cy, btn_sz, btn_sz);
        cursor_right = r.left - 6.0;
        Some(r)
    } else {
        None
    };

    let countdown_w = 58.0;
    let countdown_r = if is_active && cursor_right - countdown_w >= min_left {
        let r = rect_f(cursor_right - countdown_w, cy + 2.0, countdown_w, 24.0);
        cursor_right = r.left - 8.0;
        Some(r)
    } else {
        None
    };

    let avail_for_switch = cursor_right - min_left;
    let (mode_switch_r, send_seg_r, recv_seg_r) = if avail_for_switch >= 84.0 {
        let sw_w = avail_for_switch.min(126.0);
        let sw_r = rect_f(cursor_right - sw_w, cy + 1.0, sw_w, 26.0);
        let seg_w = ((sw_w - 6.0) * 0.5).max(0.0);
        let send_r = rect_f(sw_r.left + 2.0, sw_r.top + 2.0, seg_w, 22.0);
        let recv_r = rect_f(send_r.right + 2.0, sw_r.top + 2.0, seg_w, 22.0);
        (Some(sw_r), Some(send_r), Some(recv_r))
    } else {
        (None, None, None)
    };

    QrHeaderRightLayout {
        mode_switch_r,
        send_seg_r,
        recv_seg_r,
        countdown_r,
        stop_r,
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct QrViewLayout {
    pub left_r: D2D_RECT_F,
    pub qr_card_r: D2D_RECT_F,
    pub host_r: D2D_RECT_F,
    pub status_r: D2D_RECT_F,
    pub sub_status_r: D2D_RECT_F,
    pub progress_track_r: D2D_RECT_F,
    pub left_alt_btn_r: D2D_RECT_F,
    pub left_drop_hit_r: D2D_RECT_F,
    // Send column rects
    pub send_hdr_r: D2D_RECT_F,
    pub send_add_r: D2D_RECT_F,
    pub send_shelf_chips_r: Option<D2D_RECT_F>,
    pub send_list_r: D2D_RECT_F,
    pub send_primary_r: D2D_RECT_F,
    pub send_clear_r: D2D_RECT_F,
    // Receive column rects
    pub recv_folder_r: D2D_RECT_F,
    pub recv_open_dir_r: D2D_RECT_F,
    pub recv_progress_r: Option<D2D_RECT_F>,
    pub recv_list_r: D2D_RECT_F,
}

pub(super) fn qr_view_layout(
    x0: f32,
    content_y: f32,
    w: f32,
    show_shelf_chips: bool,
    show_recv_progress: bool,
) -> QrViewLayout {
    let safe_w = if w.is_finite() && w > 0.0 { w } else { 0.0 };
    let pad = if safe_w >= 120.0 {
        14.0
    } else {
        (safe_w * 0.08).max(0.0)
    };
    let inner_x = x0 + pad;
    let inner_w = (safe_w - pad * 2.0).max(0.0);
    let col_gap = if inner_w >= 48.0 {
        12.0
    } else {
        (inner_w * 0.10).max(0.0)
    };
    let avail = (inner_w - col_gap).max(0.0);
    let left_w = (avail * 0.42).clamp(0.0, 242.0);
    let right_w = (avail - left_w).max(0.0);
    let right_x = inner_x + left_w + col_gap;

    let top_y = content_y + 4.0;
    let total_h = 320.0;

    // Left column — QR Stage (242 DIP at full DETAIL_W = 660)
    let left_r = rect_f(inner_x, top_y, left_w, total_h);
    let card_inset = if left_w >= 40.0 { 16.0 } else { 0.0 };
    let card_side = QR_CARD_SIDE
        .min((left_w - card_inset).max(0.0))
        .floor()
        .max(0.0);
    let card_x = (left_r.left + (left_w - card_side) * 0.5)
        .round()
        .clamp(left_r.left, (left_r.right - card_side).max(left_r.left));
    let card_y = (left_r.top + 18.0)
        .floor()
        .clamp(left_r.top, (left_r.bottom - card_side).max(left_r.top));
    let qr_card_r = rect_f(card_x, card_y, card_side, card_side);

    let text_inset = (10.0f32).min(left_w * 0.15);
    let text_w = (left_w - text_inset * 2.0).max(0.0);
    let host_r = rect_f(left_r.left + text_inset, qr_card_r.bottom + 14.0, text_w, 20.0);
    let status_r = rect_f(left_r.left + text_inset, host_r.bottom + 6.0, text_w, 18.0);
    let sub_status_r = rect_f(left_r.left + text_inset, status_r.bottom + 2.0, text_w, 16.0);

    let prog_inset = (20.0f32).min(left_w * 0.18);
    let prog_w = (left_w - prog_inset * 2.0).max(0.0);
    let progress_track_r = rect_f(left_r.left + prog_inset, status_r.bottom + 8.0, prog_w, 4.0);

    let alt_inset = (14.0f32).min(left_w * 0.12);
    let alt_w = (left_w - alt_inset * 2.0).max(0.0);
    let alt_h = 28.0;
    let left_alt_btn_r = rect_f(
        left_r.left + alt_inset,
        left_r.bottom - 14.0 - alt_h,
        alt_w,
        alt_h,
    );
    let left_drop_hit_r = rect_f(
        left_r.left,
        left_r.top,
        left_w,
        (left_alt_btn_r.top - 8.0 - left_r.top).max(0.0),
    );

    // Right column — Staged Queue (Send) or Incoming Files (Receive)
    // Send layout
    let hdr_h = 28.0;
    let add_sz = 26.0f32.min(right_w);
    let send_add_r = rect_f(right_x + right_w - add_sz, top_y + 1.0, add_sz, add_sz);
    let hdr_gap = if right_w >= 40.0 { 8.0 } else { 0.0 };
    let send_hdr_r = rect_f(
        right_x,
        top_y,
        (send_add_r.left - hdr_gap - right_x).max(0.0),
        hdr_h,
    );

    let send_shelf_chips_r = show_shelf_chips.then(|| rect_f(right_x, top_y + hdr_h + 6.0, right_w, 26.0));

    let footer_h = 34.0;
    let footer_y = top_y + total_h - footer_h;
    let clear_sz = 34.0f32.min(right_w * 0.35);
    let foot_gap = if right_w >= 56.0 {
        8.0
    } else {
        (right_w * 0.10).max(0.0)
    };
    let send_clear_r = rect_f(right_x + right_w - clear_sz, footer_y, clear_sz, footer_h);
    let send_primary_r = rect_f(
        right_x,
        footer_y,
        (send_clear_r.left - foot_gap - right_x).max(0.0),
        footer_h,
    );

    let send_list_top = match send_shelf_chips_r {
        Some(chips) => chips.bottom + 8.0,
        None => top_y + hdr_h + 8.0,
    };
    let send_list_h = (footer_y - 10.0 - send_list_top).max(0.0);
    let send_list_r = rect_f(right_x, send_list_top, right_w, send_list_h);

    // Receive layout
    let folder_h = 32.0;
    let open_sz = 32.0f32.min(right_w * 0.35);
    let recv_gap = if right_w >= 56.0 {
        8.0
    } else {
        (right_w * 0.10).max(0.0)
    };
    let recv_open_dir_r = rect_f(right_x + right_w - open_sz, top_y, open_sz, folder_h);
    let recv_folder_r = rect_f(
        right_x,
        top_y,
        (recv_open_dir_r.left - recv_gap - right_x).max(0.0),
        folder_h,
    );
    let recv_progress_r =
        show_recv_progress.then(|| rect_f(right_x, top_y + folder_h + 8.0, right_w, 46.0));
    let recv_list_top = match recv_progress_r {
        Some(pr) => pr.bottom + 8.0,
        None => top_y + folder_h + 10.0,
    };
    let recv_list_h = (top_y + total_h - recv_list_top).max(0.0);
    let recv_list_r = rect_f(right_x, recv_list_top, right_w, recv_list_h);

    QrViewLayout {
        left_r,
        qr_card_r,
        host_r,
        status_r,
        sub_status_r,
        progress_track_r,
        left_alt_btn_r,
        left_drop_hit_r,
        send_hdr_r,
        send_add_r,
        send_shelf_chips_r,
        send_list_r,
        send_primary_r,
        send_clear_r,
        recv_folder_r,
        recv_open_dir_r,
        recv_progress_r,
        recv_list_r,
    }
}

impl DynamicIslandView {
    /// Crisp Direct2D geometric QR finder icon (3 corner finder squares + data modules).
    pub(super) fn draw_qr_icon(
        &self,
        cx: f32,
        cy: f32,
        scale: f32,
        col: (f32, f32, f32, f32),
    ) {
        let s = scale;
        let box_sz = 4.6 * s;
        let stroke = (1.25 * s).max(1.0);
        let off = 5.4 * s;

        // Top-left finder
        self.surface.stroke_rounded_rect(
            rect_f(cx - off, cy - off, box_sz, box_sz),
            0.8 * s,
            stroke,
            col,
        );
        self.surface.fill_rounded_rect(
            rect_f(cx - off + 1.5 * s, cy - off + 1.5 * s, 1.6 * s, 1.6 * s),
            0.3 * s,
            col,
        );

        // Top-right finder
        self.surface.stroke_rounded_rect(
            rect_f(cx + off - box_sz, cy - off, box_sz, box_sz),
            0.8 * s,
            stroke,
            col,
        );
        self.surface.fill_rounded_rect(
            rect_f(
                cx + off - box_sz + 1.5 * s,
                cy - off + 1.5 * s,
                1.6 * s,
                1.6 * s,
            ),
            0.3 * s,
            col,
        );

        // Bottom-left finder
        self.surface.stroke_rounded_rect(
            rect_f(cx - off, cy + off - box_sz, box_sz, box_sz),
            0.8 * s,
            stroke,
            col,
        );
        self.surface.fill_rounded_rect(
            rect_f(
                cx - off + 1.5 * s,
                cy + off - box_sz + 1.5 * s,
                1.6 * s,
                1.6 * s,
            ),
            0.3 * s,
            col,
        );

        // Bottom-right data dots
        let dot = 1.65 * s;
        self.surface
            .fill_rounded_rect(rect_f(cx + 0.9 * s, cy + 0.9 * s, dot, dot), 0.3 * s, col);
        self.surface.fill_rounded_rect(
            rect_f(cx + 3.7 * s, cy + 0.9 * s, dot, dot),
            0.3 * s,
            col,
        );
        self.surface.fill_rounded_rect(
            rect_f(cx + 3.7 * s, cy + 3.7 * s, dot, dot),
            0.3 * s,
            col,
        );
        self.surface.fill_rounded_rect(
            rect_f(cx + 0.9 * s, cy + 3.7 * s, dot, dot),
            0.3 * s,
            col,
        );
    }

    fn draw_qr_arrow_icon(
        &self,
        cx: f32,
        cy: f32,
        up: bool,
        col: (f32, f32, f32, f32),
    ) {
        // Larger geometric QR frame with subtle center transfer arrow
        self.draw_qr_icon(cx, cy - 6.0, 1.55, (col.0, col.1, col.2, col.3 * 0.86));
        let ay = cy + 16.0;
        let dir = if up { -1.0 } else { 1.0 };
        self.surface
            .draw_line(cx, ay - 5.5, cx, ay + 5.5, 1.6, col);
        self.surface
            .draw_line(cx - 4.0, ay + dir * 1.2, cx, ay + dir * 5.5, 1.6, col);
        self.surface
            .draw_line(cx + 4.0, ay + dir * 1.2, cx, ay + dir * 5.5, 1.6, col);
    }

    fn draw_wifi_alert_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        // Geometric Wi-Fi arcs + crisp slash / alert dot
        self.surface
            .draw_arc(cx, cy + 6.0, 14.0, -140.0, 100.0, 1.7, (col.0, col.1, col.2, col.3 * 0.45));
        self.surface
            .draw_arc(cx, cy + 6.0, 9.5, -138.0, 96.0, 1.7, (col.0, col.1, col.2, col.3 * 0.65));
        self.surface
            .draw_arc(cx, cy + 6.0, 5.2, -134.0, 88.0, 1.7, col);
        self.surface.fill_ellipse(cx, cy + 6.2, 2.0, 2.0, col);
        self.surface.draw_line(
            cx - 11.0,
            cy - 7.0,
            cx + 11.0,
            cy + 9.0,
            1.6,
            (0.96, 0.46, 0.46, col.3),
        );
    }

    fn draw_open_external_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        // Minimal open-folder / arrow-out-of-box glyph
        self.surface.stroke_rounded_rect(
            rect_f(cx - 5.2, cy - 3.6, 10.4, 8.4),
            1.8,
            1.3,
            col,
        );
        self.surface
            .draw_line(cx - 0.8, cy + 1.0, cx + 4.8, cy - 4.6, 1.35, col);
        self.surface
            .draw_line(cx + 1.2, cy - 4.6, cx + 4.8, cy - 4.6, 1.35, col);
        self.surface
            .draw_line(cx + 4.8, cy - 4.6, cx + 4.8, cy - 1.0, 1.35, col);
    }

    fn draw_check_icon(&self, cx: f32, cy: f32, col: (f32, f32, f32, f32)) {
        self.surface
            .draw_line(cx - 3.8, cy + 0.4, cx - 1.0, cy + 3.2, 1.5, col);
        self.surface
            .draw_line(cx - 1.0, cy + 3.2, cx + 4.2, cy - 3.0, 1.5, col);
    }

    /// Renders dark modules of `qr` using integer-snapped Direct2D `FillRectangle`
    /// onto a pure `#FFFFFF` white card with `#090A0D` high-contrast ink.
    fn draw_qr_matrix_card(&self, card_r: D2D_RECT_F, qr: &QrMatrix, alpha: f32) {
        let a = alpha.clamp(0.0, 1.0);
        if card_r.right - card_r.left < 24.0 || card_r.bottom - card_r.top < 24.0 {
            return;
        }
        // Bright crisp white rounded card — ZERO blur or tint for instant camera lock
        self.surface
            .fill_rounded_rect(card_r, 14.0, (1.0, 1.0, 1.0, a));
        self.surface
            .stroke_rounded_rect(card_r, 14.0, 1.0, (1.0, 1.0, 1.0, 0.92 * a));

        let Some(layout) = qr_module_layout(card_r, qr) else {
            return;
        };
        let Some(dark_brush) = self
            .surface
            .brush(9.0 / 255.0, 10.0 / 255.0, 13.0 / 255.0, a)
        else {
            return;
        };

        let n = qr.size;
        let cell = layout.cell_size;
        for row in 0..n {
            let row_start = row * n;
            let top = layout.origin_y + row as f32 * cell;
            let bottom = top + cell;
            let mut col = 0usize;
            while col < n {
                if qr.modules.get(row_start + col) == Some(&true) {
                    let run_start = col;
                    while col < n && qr.modules.get(row_start + col) == Some(&true) {
                        col += 1;
                    }
                    let left = layout.origin_x + run_start as f32 * cell;
                    let right = layout.origin_x + col as f32 * cell;
                    let r = D2D_RECT_F {
                        left,
                        top,
                        right,
                        bottom,
                    };
                    unsafe {
                        self.surface.dc.FillRectangle(&r, &dark_brush);
                    }
                } else {
                    col += 1;
                }
            }
        }
    }

    pub(super) fn draw_qr_header_right(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let is_active = self.qr_ui.is_active();
        let hdr = qr_header_right_rects(x0, y0, w, is_active);

        // Monochrome segmented Send | Receive pill
        if let (Some(sw_r), Some(send_r), Some(recv_r)) =
            (hdr.mode_switch_r, hdr.send_seg_r, hdr.recv_seg_r)
        {
            self.surface.fill_rounded_rect(
                sw_r,
                13.0,
                (18.0 / 255.0, 19.0 / 255.0, 23.0 / 255.0, 0.78 * a),
            );
            self.surface
                .stroke_rounded_rect(sw_r, 13.0, 0.85, (1.0, 1.0, 1.0, 0.10 * a));

            for (mode, seg_r, label) in [
                (QrMode::Send, send_r, "Send"),
                (QrMode::Receive, recv_r, "Receive"),
            ] {
                let selected = self.qr_ui.selected_mode == mode;
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, seg_r));
                if selected {
                    self.surface.fill_rounded_rect(
                        seg_r,
                        11.0,
                        (36.0 / 255.0, 36.0 / 255.0, 41.0 / 255.0, 0.96 * a),
                    );
                    self.surface.stroke_rounded_rect(
                        seg_r,
                        11.0,
                        0.85,
                        (0.894, 0.894, 0.906, 0.28 * a),
                    );
                    self.surface.draw_line(
                        seg_r.left + 8.0,
                        seg_r.top + 0.8,
                        seg_r.right - 8.0,
                        seg_r.top + 0.8,
                        0.8,
                        (1.0, 1.0, 1.0, 0.26 * a),
                    );
                } else if hov {
                    self.surface
                        .fill_rounded_rect(seg_r, 11.0, (1.0, 1.0, 1.0, 0.08 * a));
                }
                self.surface.draw_text_themed(
                    cfg,
                    label,
                    &self.fmt_tiny_center,
                    seg_r,
                    if selected {
                        (0.97, 0.98, 1.0, 0.98 * a)
                    } else if hov {
                        (0.88, 0.90, 0.95, 0.92 * a)
                    } else {
                        (0.64, 0.68, 0.76, 0.86 * a)
                    },
                );
                self.hits.push(HitBox {
                    rect: seg_r,
                    target: HitTarget::QrSelectMode(mode),
                });
            }
        }

        // Live countdown pill with lit emerald dot when active
        if let Some(cd_r) = hdr.countdown_r {
            self.surface.fill_rounded_rect(
                cd_r,
                12.0,
                (18.0 / 255.0, 24.0 / 255.0, 22.0 / 255.0, 0.72 * a),
            );
            self.surface
                .stroke_rounded_rect(cd_r, 12.0, 0.85, (0.20, 0.82, 0.50, 0.34 * a));
            let dcx = cd_r.left + 11.0;
            let dcy = (cd_r.top + cd_r.bottom) * 0.5;
            self.surface
                .fill_ellipse(dcx, dcy, 4.6, 4.6, (0.20, 0.86, 0.52, 0.22 * a));
            self.surface
                .fill_ellipse(dcx, dcy, 2.8, 2.8, (0.24, 0.88, 0.54, 0.98 * a));
            let cd_lbl = format_qr_countdown(self.qr_ui.snapshot.remaining_secs);
            self.surface.draw_text_themed(
                cfg,
                &cd_lbl,
                &self.fmt_tiny_center,
                rect_f(
                    cd_r.left + 16.0,
                    cd_r.top,
                    (cd_r.right - cd_r.left - 20.0).max(0.0),
                    cd_r.bottom - cd_r.top,
                ),
                (0.92, 0.98, 0.95, 0.98 * a),
            );
        }

        // Icon-only Stop button when active
        if let Some(stop_r) = hdr.stop_r {
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, stop_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                stop_r,
                14.0,
                GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.draw_stop_square_icon(
                (stop_r.left + stop_r.right) * 0.5,
                (stop_r.top + stop_r.bottom) * 0.5,
                4.0,
                if hov {
                    (0.98, 0.99, 1.0, a)
                } else {
                    (0.88, 0.90, 0.95, 0.90 * a)
                },
            );
            self.hits.push(HitBox {
                rect: stop_r,
                target: HitTarget::External(IslandAction::QrStop),
            });
        }
    }

    pub(super) fn draw_expanded_qr(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
        shelf: &ShelfStore,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let shelf_candidates: Vec<(String, PathBuf)> = if self.qr_ui.selected_mode == QrMode::Send
            && self.qr_ui.send_file_count() < MAX_QR_SEND_FILES
        {
            island_shelf_visible_items(shelf.items())
                .iter()
                .filter_map(|item| match &item.kind {
                    ShelfKind::File {
                        path,
                        name,
                        is_dir: false,
                        ..
                    } => {
                        let pb = PathBuf::from(path);
                        (!self.qr_ui.is_path_already_staged(&pb)).then_some((name.clone(), pb))
                    }
                    _ => None,
                })
                .take(3)
                .collect()
        } else {
            Vec::new()
        };

        let show_shelf_chips =
            self.qr_ui.selected_mode == QrMode::Send && !shelf_candidates.is_empty();
        let show_recv_progress = self.qr_ui.selected_mode == QrMode::Receive
            && self.qr_ui.snapshot.active_transfer_name.is_some();

        let layout = qr_view_layout(x0, content_y, w, show_shelf_chips, show_recv_progress);

        self.draw_qr_left_stage(cfg, &layout, a);
        match self.qr_ui.selected_mode {
            QrMode::Send => self.draw_qr_send_column(cfg, &layout, &shelf_candidates, a),
            QrMode::Receive => self.draw_qr_receive_column(cfg, &layout, a),
        }
    }

    fn draw_qr_left_stage(&mut self, cfg: &AppConfig, layout: &QrViewLayout, a: f32) {
        let lr = layout.left_r;
        let is_drag_target = self.drag_in_progress && self.drag_onto_qr_page;
        let state = self.qr_ui.snapshot.state.clone();
        let mode_matches = self.qr_ui.snapshot.mode == self.qr_ui.selected_mode;

        self.draw_glass_plate(lr, 16.0, a, if is_drag_target { 0.42 } else { 0.28 });
        if is_drag_target {
            self.surface
                .stroke_rounded_rect(lr, 16.0, 1.5, (0.94, 0.96, 1.0, 0.72 * a));
        }

        match (&state, mode_matches) {
            (QrSessionState::Active, true) => {
                if let Some(qr) = self.qr_ui.snapshot.qr.clone() {
                    self.draw_qr_matrix_card(layout.qr_card_r, &qr, a);
                }

                // Tabular display_host ONLY (never expose secret bearer token URL on screen)
                if let Some(host) = self.qr_ui.snapshot.display_host.as_deref() {
                    self.surface.draw_text_themed(
                        cfg,
                        host,
                        &self.fmt_center,
                        layout.host_r,
                        (0.96, 0.97, 0.99, 0.98 * a),
                    );
                }

                if let Some(name) = self.qr_ui.snapshot.active_transfer_name.as_deref() {
                    let pct = transfer_progress_pct(
                        self.qr_ui.snapshot.active_transfer_bytes,
                        self.qr_ui.snapshot.active_transfer_total,
                    );
                    let verb = match self.qr_ui.snapshot.mode {
                        QrMode::Send => "Sending",
                        QrMode::Receive => "Receiving",
                    };
                    let lbl = format!("{verb} {name} \u{00B7} {pct}%");
                    self.surface.draw_text_themed(
                        cfg,
                        &lbl,
                        &self.fmt_tiny_center,
                        layout.status_r,
                        (0.90, 0.93, 0.98, 0.96 * a),
                    );
                    let tr = layout.progress_track_r;
                    let tw = (tr.right - tr.left).max(0.0);
                    self.surface
                        .fill_rounded_rect(tr, 2.0, (1.0, 1.0, 1.0, 0.10 * a));
                    let fill_w = (tw * (pct as f32 / 100.0)).clamp(0.0, tw);
                    if fill_w > 1.0 {
                        self.surface.fill_rounded_rect(
                            rect_f(tr.left, tr.top, fill_w, tr.bottom - tr.top),
                            2.0,
                            (0.894, 0.894, 0.906, 0.96 * a),
                        );
                    }
                } else {
                    self.surface.draw_text_themed(
                        cfg,
                        "Scan with phone camera",
                        &self.fmt_tiny_center,
                        layout.status_r,
                        (0.76, 0.80, 0.88, 0.92 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        "Same Wi-Fi \u{00B7} No app needed",
                        &self.fmt_tiny_center,
                        layout.sub_status_r,
                        (0.58, 0.62, 0.70, 0.86 * a),
                    );
                }
            }
            (QrSessionState::Error(msg), _) => {
                let cx = (lr.left + lr.right) * 0.5;
                let cy = lr.top + 96.0;
                self.surface
                    .fill_ellipse(cx, cy, 28.0, 28.0, (1.0, 1.0, 1.0, 0.06 * a));
                self.surface
                    .stroke_ellipse(cx, cy, 28.0, 28.0, 0.9, (1.0, 1.0, 1.0, 0.12 * a));
                self.draw_wifi_alert_icon(cx, cy, (0.94, 0.95, 0.98, 0.92 * a));

                let inset = (14.0f32).min((lr.right - lr.left) * 0.12);
                let tw = (lr.right - lr.left - inset * 2.0).max(0.0);
                self.surface.draw_text_themed(
                    cfg,
                    "QR Drop Unavailable",
                    &self.fmt_center,
                    rect_f(lr.left + inset, cy + 40.0, tw, 20.0),
                    (0.96, 0.97, 0.99, 0.96 * a),
                );
                self.surface.draw_text_themed(
                    cfg,
                    msg,
                    &self.fmt_tiny_center,
                    rect_f(lr.left + inset, cy + 64.0, tw, 36.0),
                    (0.74, 0.78, 0.86, 0.90 * a),
                );

                let retry_r = layout.left_alt_btn_r;
                if retry_r.right - retry_r.left >= 24.0 {
                    let hov = self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, retry_r));
                    self.surface.draw_glass_button_capsule(
                        cfg,
                        retry_r,
                        10.0,
                        GlassButtonStyle::LightGlass,
                        if hov { 0.8 } else { 0.0 },
                        0.0,
                        a,
                    );
                    self.surface.draw_text(
                        "Retry",
                        &self.fmt_center,
                        retry_r,
                        (0.08, 0.09, 0.12, 0.98 * a),
                    );
                    self.hits.push(HitBox {
                        rect: retry_r,
                        target: HitTarget::QrRetry,
                    });
                }
            }
            _ => {
                // Idle state (Send drop chamber or paused Receive)
                let chamber_hov = self.qr_ui.selected_mode == QrMode::Send
                    && self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, layout.left_drop_hit_r));
                let inner_pad = 12.0f32.min((lr.right - lr.left) * 0.15);
                let frame_w = (lr.right - lr.left - inner_pad * 2.0).max(0.0);
                let frame_h = (layout.left_alt_btn_r.top - 12.0 - (lr.top + inner_pad)).max(0.0);
                if frame_w >= 24.0 && frame_h >= 24.0 {
                    let frame_r = rect_f(lr.left + inner_pad, lr.top + inner_pad, frame_w, frame_h);
                    self.surface.fill_rounded_rect(
                        frame_r,
                        14.0,
                        (
                            1.0,
                            1.0,
                            1.0,
                            if chamber_hov { 0.065 } else { 0.025 } * a,
                        ),
                    );
                    // Crisp dashed-style corner brackets around the drop chamber
                    self.draw_dashed_chamber_corners(
                        frame_r,
                        (
                            0.90,
                            0.92,
                            0.96,
                            if chamber_hov { 0.44 } else { 0.22 } * a,
                        ),
                    );

                    let cx = (frame_r.left + frame_r.right) * 0.5;
                    let cy = frame_r.top + frame_h * 0.40;
                    self.draw_qr_arrow_icon(
                        cx,
                        cy,
                        self.qr_ui.selected_mode == QrMode::Send,
                        (0.92, 0.94, 0.98, 0.92 * a),
                    );

                    let (title, sub) = if self.qr_ui.selected_mode == QrMode::Receive {
                        (
                            "Receive paused".to_string(),
                            "Click below for a fresh QR".to_string(),
                        )
                    } else if self.qr_ui.staged_paths.is_empty() {
                        (
                            "Drop files or click + Add".to_string(),
                            "Share over local Wi-Fi".to_string(),
                        )
                    } else {
                        let n = self.qr_ui.staged_paths.len();
                        let noun = if n == 1 { "file" } else { "files" };
                        (
                            format!("{n} {noun} staged"),
                            "Click Start QR to share".to_string(),
                        )
                    };
                    let tw = (frame_w - 16.0).max(0.0);
                    self.surface.draw_text_themed(
                        cfg,
                        &title,
                        &self.fmt_center,
                        rect_f(frame_r.left + 8.0, cy + 36.0, tw, 20.0),
                        (0.95, 0.96, 0.99, 0.96 * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        &sub,
                        &self.fmt_tiny_center,
                        rect_f(frame_r.left + 8.0, cy + 58.0, tw, 18.0),
                        (0.64, 0.68, 0.76, 0.88 * a),
                    );

                    if self.qr_ui.selected_mode == QrMode::Send
                        && self.qr_ui.send_file_count() < MAX_QR_SEND_FILES
                    {
                        self.hits.push(HitBox {
                            rect: layout.left_drop_hit_r,
                            target: HitTarget::External(IslandAction::QrAddFiles),
                        });
                    }
                }

                // Bottom secondary/primary action pill inside left column
                let alt_r = layout.left_alt_btn_r;
                if alt_r.right - alt_r.left >= 24.0 {
                    let hov = self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, alt_r));
                    if self.qr_ui.selected_mode == QrMode::Send {
                        self.surface.draw_glass_button_capsule(
                            cfg,
                            alt_r,
                            10.0,
                            GlassButtonStyle::DarkGlass,
                            if hov { 1.0 } else { 0.0 },
                            0.0,
                            a,
                        );
                        self.surface.draw_text_themed(
                            cfg,
                            "Start Receive Instead",
                            &self.fmt_tiny_center,
                            alt_r,
                            (0.88, 0.91, 0.96, if hov { 1.0 } else { 0.88 } * a),
                        );
                        self.hits.push(HitBox {
                            rect: alt_r,
                            target: HitTarget::QrSelectMode(QrMode::Receive),
                        });
                    } else {
                        self.surface.draw_glass_button_capsule(
                            cfg,
                            alt_r,
                            10.0,
                            GlassButtonStyle::LightGlass,
                            if hov { 0.8 } else { 0.0 },
                            0.0,
                            a,
                        );
                        self.surface.draw_text(
                            "Start Receive",
                            &self.fmt_center,
                            alt_r,
                            (0.08, 0.09, 0.12, 0.98 * a),
                        );
                        self.hits.push(HitBox {
                            rect: alt_r,
                            target: HitTarget::External(IslandAction::QrStartReceive),
                        });
                    }
                }
            }
        }
    }

    fn draw_dashed_chamber_corners(&self, r: D2D_RECT_F, col: (f32, f32, f32, f32)) {
        let len = 14.0f32.min((r.right - r.left) * 0.25).min((r.bottom - r.top) * 0.25);
        if len < 4.0 {
            return;
        }
        // Top-left
        self.surface.draw_line(r.left, r.top + len, r.left, r.top, 1.25, col);
        self.surface.draw_line(r.left, r.top, r.left + len, r.top, 1.25, col);
        // Top-right
        self.surface.draw_line(r.right - len, r.top, r.right, r.top, 1.25, col);
        self.surface.draw_line(r.right, r.top, r.right, r.top + len, 1.25, col);
        // Bottom-left
        self.surface.draw_line(r.left, r.bottom - len, r.left, r.bottom, 1.25, col);
        self.surface.draw_line(r.left, r.bottom, r.left + len, r.bottom, 1.25, col);
        // Bottom-right
        self.surface.draw_line(r.right - len, r.bottom, r.right, r.bottom, 1.25, col);
        self.surface.draw_line(r.right, r.bottom - len, r.right, r.bottom, 1.25, col);
    }

    fn draw_qr_send_column(
        &mut self,
        cfg: &AppConfig,
        layout: &QrViewLayout,
        shelf_candidates: &[(String, PathBuf)],
        a: f32,
    ) {
        let count = self.qr_ui.send_file_count();
        let hdr_lbl = format!("FILES TO SEND ({count}/{MAX_QR_SEND_FILES})");
        self.surface.draw_text_themed(
            cfg,
            &hdr_lbl,
            &self.fmt_tiny,
            layout.send_hdr_r,
            (0.70, 0.74, 0.82, 0.90 * a),
        );

        // Icon-only '+' Add Files button
        let add_enabled = count < MAX_QR_SEND_FILES;
        let ar = layout.send_add_r;
        if ar.right - ar.left >= 12.0 {
            let hov = add_enabled
                && self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, ar));
            self.surface.draw_glass_button_capsule(
                cfg,
                ar,
                13.0,
                GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                if add_enabled { a } else { 0.40 * a },
            );
            self.draw_plus_icon(
                (ar.left + ar.right) * 0.5,
                (ar.top + ar.bottom) * 0.5,
                4.6,
                (
                    0.94,
                    0.96,
                    1.0,
                    if hov {
                        1.0
                    } else if add_enabled {
                        0.90
                    } else {
                        0.40
                    } * a,
                ),
            );
            if add_enabled {
                self.hits.push(HitBox {
                    rect: ar,
                    target: HitTarget::External(IslandAction::QrAddFiles),
                });
            }
        }

        // Quick-pick Shelf chips when available
        if let Some(chips_r) = layout.send_shelf_chips_r {
            let mut cx = chips_r.left;
            let max_r = chips_r.right;
            if max_r - cx >= 60.0 {
                self.surface.draw_text_themed(
                    cfg,
                    "Shelf:",
                    &self.fmt_tiny,
                    rect_f(cx, chips_r.top + 4.0, 36.0, 18.0),
                    (0.60, 0.64, 0.72, 0.86 * a),
                );
                cx += 38.0;
                for (name, pb) in shelf_candidates {
                    let chip_w =
                        (name.chars().count() as f32 * 5.8 + 20.0).clamp(54.0, 108.0);
                    if cx + chip_w > max_r {
                        break;
                    }
                    let chip_r = rect_f(cx, chips_r.top + 1.0, chip_w, 24.0);
                    let hov = self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, chip_r));
                    self.surface.fill_rounded_rect(
                        chip_r,
                        12.0,
                        (1.0, 1.0, 1.0, if hov { 0.16 } else { 0.08 } * a),
                    );
                    self.surface.stroke_rounded_rect(
                        chip_r,
                        12.0,
                        0.8,
                        (1.0, 1.0, 1.0, if hov { 0.24 } else { 0.12 } * a),
                    );
                    self.surface.draw_text_themed(
                        cfg,
                        name,
                        &self.fmt_tiny_center,
                        rect_f(chip_r.left + 7.0, chip_r.top + 3.0, chip_w - 14.0, 18.0),
                        (0.92, 0.95, 1.0, 0.94 * a),
                    );
                    self.hits.push(HitBox {
                        rect: chip_r,
                        target: HitTarget::QrAddShelfFile(pb.clone()),
                    });
                    cx += chip_w + 6.0;
                }
            }
        }

        // Scrollable Send file list
        let lr = layout.send_list_r;
        self.draw_glass_plate(lr, 12.0, a, 0.26);

        let is_active_send = self.qr_ui.is_active_send();
        let rows: Vec<(PathBuf, String, Option<u64>, u32)> = if is_active_send {
            self.qr_ui
                .snapshot
                .send_files
                .iter()
                .map(|f| (f.path.clone(), f.name.clone(), Some(f.size_bytes), f.download_count))
                .collect()
        } else {
            self.qr_ui
                .staged_paths
                .iter()
                .map(|p| {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.to_string_lossy().into_owned());
                    let sz = self.qr_ui.file_sizes.get(p).copied();
                    (p.clone(), name, sz, 0)
                })
                .collect()
        };

        if rows.is_empty() {
            self.qr_ui.list_scroll = 0.0;
            self.qr_ui.list_max_scroll = 0.0;
            let mid_y = (lr.top + lr.bottom) * 0.5 - 16.0;
            let tw = (lr.right - lr.left - 24.0).max(0.0);
            self.surface.draw_text_themed(
                cfg,
                "Drop any files here or click +",
                &self.fmt_sub_center,
                rect_f(lr.left + 12.0, mid_y, tw, 18.0),
                (0.72, 0.76, 0.84, 0.90 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                "Up to 12 files \u{00B7} Photos, videos, ZIPs, docs",
                &self.fmt_tiny_center,
                rect_f(lr.left + 12.0, mid_y + 20.0, tw, 16.0),
                (0.56, 0.60, 0.68, 0.84 * a),
            );
        } else {
            let vp_h = (lr.bottom - lr.top - LIST_INNER_PAD * 2.0).max(20.0);
            let content_h = rows.len() as f32 * LIST_ROW_H
                + rows.len().saturating_sub(1) as f32 * LIST_ROW_GAP;
            self.qr_ui.list_max_scroll = (content_h - vp_h).max(0.0);
            self.qr_ui.list_scroll = self.qr_ui.list_scroll.clamp(0.0, self.qr_ui.list_max_scroll);

            let clip_r = rect_f(
                lr.left + 3.0,
                lr.top + 3.0,
                (lr.right - lr.left - 6.0).max(0.0),
                (lr.bottom - lr.top - 6.0).max(0.0),
            );
            let clipped = clip_r.right > clip_r.left && clip_r.bottom > clip_r.top
                && self.surface.push_rounded_clip(clip_r, 9.0);
            let has_sb = self.qr_ui.list_max_scroll > 0.5;
            let row_w = (lr.right - lr.left - LIST_INNER_PAD * 2.0 - if has_sb { 6.0 } else { 0.0 })
                .max(0.0);

            for (idx, (path, name, size_opt, dl_count)) in rows.iter().enumerate() {
                let row_y = lr.top + LIST_INNER_PAD + idx as f32 * (LIST_ROW_H + LIST_ROW_GAP)
                    - self.qr_ui.list_scroll;
                if row_y + LIST_ROW_H < clip_r.top - 2.0 || row_y > clip_r.bottom + 2.0 {
                    continue;
                }
                let row_r = rect_f(lr.left + LIST_INNER_PAD, row_y, row_w, LIST_ROW_H);
                let row_hov = self.mouse_pos.is_some_and(|(mx, my)| {
                    point_in_rect(mx, my, row_r) && point_in_rect(mx, my, clip_r)
                });
                self.surface.fill_rounded_rect(
                    row_r,
                    9.0,
                    (1.0, 1.0, 1.0, if row_hov { 0.08 } else { 0.035 } * a),
                );

                // Extension badge
                let ext = source_ext_badge(path);
                let badge_w = 38.0f32.min(row_w * 0.30);
                let badge_r = rect_f(row_r.left + 7.0, row_r.top + 9.0, badge_w, 22.0);
                if badge_w >= 18.0 {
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
                }

                // Right-side Remove 'x' button + optional emerald download badge
                let mut right_edge = row_r.right - 6.0;
                let rem_r = rect_f(right_edge - 22.0, row_r.top + 9.0, 22.0, 22.0);
                if rem_r.left > badge_r.right + 4.0 {
                    let rem_hov = self.mouse_pos.is_some_and(|(mx, my)| {
                        point_in_rect(mx, my, rem_r) && point_in_rect(mx, my, clip_r)
                    });
                    let rcx = (rem_r.left + rem_r.right) * 0.5;
                    let rcy = (rem_r.top + rem_r.bottom) * 0.5;
                    if rem_hov {
                        self.surface
                            .fill_ellipse(rcx, rcy, 10.0, 10.0, (1.0, 1.0, 1.0, 0.14 * a));
                    }
                    self.draw_close_x_icon(
                        rcx,
                        rcy,
                        3.2,
                        (0.88, 0.90, 0.95, if rem_hov { 1.0 } else { 0.68 } * a),
                    );
                    if let Some(hit_r) = clip_hit_rect(rem_r, clip_r) {
                        self.hits.push(HitBox {
                            rect: hit_r,
                            target: if is_active_send {
                                HitTarget::External(IslandAction::QrRemoveSendFile(idx))
                            } else {
                                HitTarget::QrRemoveStaged(idx)
                            },
                        });
                    }
                    right_edge = rem_r.left - 5.0;
                }

                if *dl_count > 0 {
                    let pill_w = 30.0;
                    let pill_r = rect_f(right_edge - pill_w, row_r.top + 10.0, pill_w, 20.0);
                    if pill_r.left > badge_r.right + 24.0 {
                        self.surface
                            .fill_rounded_rect(pill_r, 8.0, (0.14, 0.72, 0.44, 0.20 * a));
                        self.surface
                            .stroke_rounded_rect(pill_r, 8.0, 0.75, (0.28, 0.86, 0.56, 0.45 * a));
                        self.surface.draw_text_themed(
                            cfg,
                            &format!("{dl_count}\u{00D7}"),
                            &self.fmt_micro,
                            pill_r,
                            (0.56, 0.96, 0.74, 0.98 * a),
                        );
                        right_edge = pill_r.left - 6.0;
                    }
                }

                let text_x = badge_r.right + 9.0;
                let text_w = (right_edge - text_x).max(0.0);
                if text_w > 12.0 {
                    self.surface.draw_text_themed(
                        cfg,
                        name,
                        &self.fmt_sub,
                        rect_f(text_x, row_r.top + 4.0, text_w, 16.0),
                        (0.95, 0.96, 0.99, 0.96 * a),
                    );
                    let sub = match size_opt {
                        Some(sz) if is_active_send => format!("{} \u{00B7} Live", format_file_size(*sz)),
                        Some(sz) => format!("{} \u{00B7} Staged", format_file_size(*sz)),
                        None => "Staged".to_string(),
                    };
                    self.surface.draw_text_themed(
                        cfg,
                        &sub,
                        &self.fmt_tiny,
                        rect_f(text_x, row_r.top + 21.0, text_w, 14.0),
                        (0.62, 0.66, 0.74, 0.84 * a),
                    );
                }
            }

            if clipped {
                self.surface.pop_rounded_clip();
            }
            if has_sb {
                self.draw_qr_scrollbar(lr, vp_h, content_h, a);
            }
        }

        // Bottom action bar: Start QR / Stop Session + icon-only Clear trash button
        let pr = layout.send_primary_r;
        if pr.right - pr.left >= 24.0 {
            if is_active_send {
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, pr));
                self.surface.draw_glass_button_capsule(
                    cfg,
                    pr,
                    11.0,
                    GlassButtonStyle::DarkGlass,
                    if hov { 1.0 } else { 0.0 },
                    0.0,
                    a,
                );
                self.surface.draw_text_themed(
                    cfg,
                    "Stop Session",
                    &self.fmt_center,
                    pr,
                    (0.94, 0.96, 0.99, if hov { 1.0 } else { 0.92 } * a),
                );
                self.hits.push(HitBox {
                    rect: pr,
                    target: HitTarget::External(IslandAction::QrStop),
                });
            } else {
                let can_start = !self.qr_ui.staged_paths.is_empty();
                let hov = can_start
                    && self
                        .mouse_pos
                        .is_some_and(|(mx, my)| point_in_rect(mx, my, pr));
                self.surface.draw_glass_button_capsule(
                    cfg,
                    pr,
                    11.0,
                    if can_start {
                        GlassButtonStyle::LightGlass
                    } else {
                        GlassButtonStyle::DarkGlass
                    },
                    if hov { 0.8 } else { 0.0 },
                    0.0,
                    if can_start { a } else { 0.45 * a },
                );
                self.surface.draw_text(
                    "Start QR",
                    &self.fmt_center,
                    pr,
                    if can_start {
                        (0.08, 0.09, 0.12, 0.98 * a)
                    } else {
                        (0.76, 0.80, 0.86, 0.62 * a)
                    },
                );
                if can_start {
                    self.hits.push(HitBox {
                        rect: pr,
                        target: HitTarget::External(IslandAction::QrStartSend(
                            self.qr_ui.staged_paths.clone(),
                        )),
                    });
                }
            }
        }

        let cr = layout.send_clear_r;
        if cr.right - cr.left >= 16.0 {
            let can_clear = is_active_send || !self.qr_ui.staged_paths.is_empty();
            let hov = can_clear
                && self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, cr));
            self.surface.draw_glass_button_capsule(
                cfg,
                cr,
                11.0,
                GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                if can_clear { a } else { 0.42 * a },
            );
            self.draw_trash_icon(
                (cr.left + cr.right) * 0.5,
                (cr.top + cr.bottom) * 0.5,
                (
                    0.90,
                    0.92,
                    0.96,
                    if hov {
                        1.0
                    } else if can_clear {
                        0.88
                    } else {
                        0.40
                    } * a,
                ),
            );
            if can_clear {
                self.hits.push(HitBox {
                    rect: cr,
                    target: HitTarget::QrClearSend,
                });
            }
        }
    }

    fn draw_qr_receive_column(&mut self, cfg: &AppConfig, layout: &QrViewLayout, a: f32) {
        // Top save-folder bar
        let fr = layout.recv_folder_r;
        if fr.right - fr.left >= 24.0 {
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, fr));
            self.surface.draw_glass_button_capsule(
                cfg,
                fr,
                11.0,
                GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            let fcy = (fr.top + fr.bottom) * 0.5;
            self.draw_folder_icon(
                fr.left + 15.0,
                fcy,
                0.84,
                (0.88, 0.91, 0.96, if hov { 1.0 } else { 0.86 } * a),
            );
            let leaf = folder_leaf_label(&self.qr_ui.snapshot.output_dir);
            let lbl = format!("Save to: {leaf}");
            self.surface.draw_text_themed(
                cfg,
                &lbl,
                &self.fmt_sub,
                rect_f(
                    fr.left + 28.0,
                    fr.top,
                    (fr.right - fr.left - 36.0).max(0.0),
                    fr.bottom - fr.top,
                ),
                (0.92, 0.94, 0.98, if hov { 1.0 } else { 0.90 } * a),
            );
            self.hits.push(HitBox {
                rect: fr,
                target: HitTarget::External(IslandAction::QrPickOutputDir),
            });
        }

        // Icon-only Open Folder button
        let or = layout.recv_open_dir_r;
        if or.right - or.left >= 16.0 {
            let hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, or));
            self.surface.draw_glass_button_capsule(
                cfg,
                or,
                11.0,
                GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.draw_open_external_icon(
                (or.left + or.right) * 0.5,
                (or.top + or.bottom) * 0.5,
                (0.90, 0.93, 0.98, if hov { 1.0 } else { 0.86 } * a),
            );
            self.hits.push(HitBox {
                rect: or,
                target: HitTarget::External(IslandAction::QrOpenOutputDir),
            });
        }

        // Live transfer progress card when receiving
        if let (Some(pr), Some(name)) = (
            layout.recv_progress_r,
            self.qr_ui.snapshot.active_transfer_name.as_deref(),
        ) {
            self.draw_glass_plate(pr, 11.0, a, 0.34);
            let pct = transfer_progress_pct(
                self.qr_ui.snapshot.active_transfer_bytes,
                self.qr_ui.snapshot.active_transfer_total,
            );
            let pw = (pr.right - pr.left - 20.0).max(0.0);
            self.surface.draw_text_themed(
                cfg,
                &format!("Receiving {name}"),
                &self.fmt_sub,
                rect_f(pr.left + 10.0, pr.top + 6.0, (pw - 54.0).max(0.0), 16.0),
                (0.96, 0.97, 0.99, 0.98 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                &format!("{pct}%"),
                &self.fmt_tiny_right,
                rect_f(pr.right - 56.0, pr.top + 7.0, 46.0, 15.0),
                (0.88, 0.91, 0.96, 0.96 * a),
            );
            let track_r = rect_f(pr.left + 10.0, pr.top + 29.0, pw, 4.0);
            self.surface
                .fill_rounded_rect(track_r, 2.0, (1.0, 1.0, 1.0, 0.10 * a));
            let fill_w = (pw * (pct as f32 / 100.0)).clamp(0.0, pw);
            if fill_w > 1.0 {
                self.surface.fill_rounded_rect(
                    rect_f(track_r.left, track_r.top, fill_w, 4.0),
                    2.0,
                    (0.894, 0.894, 0.906, 0.96 * a),
                );
            }
        }

        // Scrollable received files list
        let lr = layout.recv_list_r;
        self.draw_glass_plate(lr, 12.0, a, 0.26);

        let received = self.qr_ui.snapshot.received_files.clone();
        if received.is_empty() {
            self.qr_ui.list_scroll = 0.0;
            self.qr_ui.list_max_scroll = 0.0;
            let mid_y = (lr.top + lr.bottom) * 0.5 - 18.0;
            let tw = (lr.right - lr.left - 24.0).max(0.0);
            self.surface.draw_text_themed(
                cfg,
                "Waiting for files from your phone\u{2026}",
                &self.fmt_sub_center,
                rect_f(lr.left + 12.0, mid_y, tw, 18.0),
                (0.76, 0.80, 0.88, 0.92 * a),
            );
            self.surface.draw_text_themed(
                cfg,
                "No app or cables needed \u{2014} scan the QR code.",
                &self.fmt_tiny_center,
                rect_f(lr.left + 12.0, mid_y + 22.0, tw, 16.0),
                (0.58, 0.62, 0.70, 0.86 * a),
            );
            return;
        }

        let vp_h = (lr.bottom - lr.top - LIST_INNER_PAD * 2.0).max(20.0);
        let content_h = received.len() as f32 * LIST_ROW_H
            + received.len().saturating_sub(1) as f32 * LIST_ROW_GAP;
        self.qr_ui.list_max_scroll = (content_h - vp_h).max(0.0);
        self.qr_ui.list_scroll = self.qr_ui.list_scroll.clamp(0.0, self.qr_ui.list_max_scroll);

        let clip_r = rect_f(
            lr.left + 3.0,
            lr.top + 3.0,
            (lr.right - lr.left - 6.0).max(0.0),
            (lr.bottom - lr.top - 6.0).max(0.0),
        );
        let clipped = clip_r.right > clip_r.left && clip_r.bottom > clip_r.top
            && self.surface.push_rounded_clip(clip_r, 9.0);
        let has_sb = self.qr_ui.list_max_scroll > 0.5;
        let row_w =
            (lr.right - lr.left - LIST_INNER_PAD * 2.0 - if has_sb { 6.0 } else { 0.0 }).max(0.0);

        // Newest received files first for immediate visibility
        for (idx, file) in received.iter().rev().enumerate() {
            let row_y = lr.top + LIST_INNER_PAD + idx as f32 * (LIST_ROW_H + LIST_ROW_GAP)
                - self.qr_ui.list_scroll;
            if row_y + LIST_ROW_H < clip_r.top - 2.0 || row_y > clip_r.bottom + 2.0 {
                continue;
            }
            let row_r = rect_f(lr.left + LIST_INNER_PAD, row_y, row_w, LIST_ROW_H);
            let row_hov = self.mouse_pos.is_some_and(|(mx, my)| {
                point_in_rect(mx, my, row_r) && point_in_rect(mx, my, clip_r)
            });
            self.surface.fill_rounded_rect(
                row_r,
                9.0,
                (1.0, 1.0, 1.0, if row_hov { 0.08 } else { 0.035 } * a),
            );

            let ext = source_ext_badge(&file.path);
            let badge_w = 38.0f32.min(row_w * 0.30);
            let badge_r = rect_f(row_r.left + 7.0, row_r.top + 9.0, badge_w, 22.0);
            if badge_w >= 18.0 {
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
            }

            let mut right_edge = row_r.right - 6.0;

            // Icon-only Add to Shelf button
            let shelf_r = rect_f(right_edge - 24.0, row_r.top + 8.0, 24.0, 24.0);
            if shelf_r.left > badge_r.right + 4.0 {
                let added = self.qr_ui.is_added_to_shelf(&file.path);
                let s_hov = self.mouse_pos.is_some_and(|(mx, my)| {
                    point_in_rect(mx, my, shelf_r) && point_in_rect(mx, my, clip_r)
                });
                let scx = (shelf_r.left + shelf_r.right) * 0.5;
                let scy = (shelf_r.top + shelf_r.bottom) * 0.5;
                if s_hov || added {
                    self.surface.fill_ellipse(
                        scx,
                        scy,
                        10.5,
                        10.5,
                        if added {
                            (0.18, 0.78, 0.48, 0.22 * a)
                        } else {
                            (1.0, 1.0, 1.0, 0.14 * a)
                        },
                    );
                }
                if added {
                    self.draw_check_icon(scx, scy, (0.52, 0.96, 0.72, 0.98 * a));
                } else {
                    self.draw_shelf_tray_icon(
                        scx,
                        scy,
                        0.76,
                        (0.90, 0.93, 0.98, if s_hov { 1.0 } else { 0.80 } * a),
                    );
                }
                if let Some(hit_r) = clip_hit_rect(shelf_r, clip_r) {
                    self.hits.push(HitBox {
                        rect: hit_r,
                        target: HitTarget::External(IslandAction::QrAddReceivedToShelf {
                            path: file.path.clone(),
                            name: file.name.clone(),
                            size_bytes: file.size_bytes,
                        }),
                    });
                }
                right_edge = shelf_r.left - 4.0;
            }

            // Icon-only Reveal in Explorer button
            let rev_r = rect_f(right_edge - 24.0, row_r.top + 8.0, 24.0, 24.0);
            if rev_r.left > badge_r.right + 4.0 {
                let r_hov = self.mouse_pos.is_some_and(|(mx, my)| {
                    point_in_rect(mx, my, rev_r) && point_in_rect(mx, my, clip_r)
                });
                let rcx = (rev_r.left + rev_r.right) * 0.5;
                let rcy = (rev_r.top + rev_r.bottom) * 0.5;
                if r_hov {
                    self.surface
                        .fill_ellipse(rcx, rcy, 10.5, 10.5, (1.0, 1.0, 1.0, 0.14 * a));
                }
                self.draw_folder_icon(
                    rcx,
                    rcy,
                    0.76,
                    (0.90, 0.93, 0.98, if r_hov { 1.0 } else { 0.80 } * a),
                );
                if let Some(hit_r) = clip_hit_rect(rev_r, clip_r) {
                    self.hits.push(HitBox {
                        rect: hit_r,
                        target: HitTarget::External(IslandAction::QrRevealFile(file.path.clone())),
                    });
                }
                right_edge = rev_r.left - 5.0;
            }

            let text_x = badge_r.right + 9.0;
            let text_w = (right_edge - text_x).max(0.0);
            if text_w > 12.0 {
                self.surface.draw_text_themed(
                    cfg,
                    &file.name,
                    &self.fmt_sub,
                    rect_f(text_x, row_r.top + 4.0, text_w, 16.0),
                    (0.95, 0.96, 0.99, 0.96 * a),
                );
                self.surface.draw_text_themed(
                    cfg,
                    &format!("{} \u{00B7} Saved", format_file_size(file.size_bytes)),
                    &self.fmt_tiny,
                    rect_f(text_x, row_r.top + 21.0, text_w, 14.0),
                    (0.62, 0.66, 0.74, 0.86 * a),
                );
            }
        }

        if clipped {
            self.surface.pop_rounded_clip();
        }
        if has_sb {
            self.draw_qr_scrollbar(lr, vp_h, content_h, a);
        }
    }

    fn draw_qr_scrollbar(&self, plate: D2D_RECT_F, vp_h: f32, content_h: f32, a: f32) {
        let track_top = plate.top + 8.0;
        let track_h = (plate.bottom - plate.top - 16.0).max(20.0);
        let thumb_h = (track_h * (vp_h / content_h.max(1.0))).clamp(22.0, track_h);
        let scroll_frac = (self.qr_ui.list_scroll / self.qr_ui.list_max_scroll.max(1.0))
            .clamp(0.0, 1.0);
        let thumb_y = track_top + (track_h - thumb_h) * scroll_frac;
        self.surface.fill_rounded_rect(
            rect_f(plate.right - 5.5, thumb_y, 2.5, thumb_h),
            1.25,
            (0.86, 0.88, 0.94, 0.32 * a),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::{
        detail_header_back_rect, detail_header_settings_rect_opt, resolve_island_click,
        CONTENT_TOP_OFFSET, DETAIL_W, ISLAND_HOST_H, ISLAND_HOST_W, TOP_MARGIN,
    };
    use crate::sys::qr_transfer::QrSendFile;

    fn rects_overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        if a.right <= a.left || a.bottom <= a.top || b.right <= b.left || b.bottom <= b.top {
            return false;
        }
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    fn make_qr(size: usize) -> QrMatrix {
        QrMatrix {
            size,
            modules: vec![true; size.saturating_mul(size)],
        }
    }

    #[test]
    fn qr_module_layout_rejects_invalid_matrices_and_enforces_integer_grid_with_quiet_zone() {
        let card = rect_f(40.0, 80.0, QR_CARD_SIDE, QR_CARD_SIDE);
        // Zero size, oversized (> 177), mismatched modules length, and tiny cards rejected
        assert!(qr_module_layout(card, &make_qr(0)).is_none());
        assert!(qr_module_layout(card, &QrMatrix { size: 178, modules: vec![false; 178 * 178] }).is_none());
        assert!(qr_module_layout(card, &QrMatrix { size: 21, modules: vec![true; 20 * 21] }).is_none());
        assert!(qr_module_layout(rect_f(0.0, 0.0, 0.0, 0.0), &make_qr(21)).is_none());
        assert!(qr_module_layout(rect_f(0.0, 0.0, 20.0, 20.0), &make_qr(21)).is_none());

        for size in [21usize, 25, 29, 33, 37, 41] {
            let layout = qr_module_layout(card, &make_qr(size)).expect("valid QR layout");
            assert!(layout.cell_size >= 1.0);
            assert_eq!(layout.cell_size.fract(), 0.0);
            assert_eq!(layout.origin_x.fract(), 0.0);
            assert_eq!(layout.origin_y.fract(), 0.0);
            let min_quiet = QR_QUIET_MODULES as f32 * layout.cell_size;
            assert!(
                layout.quiet_zone_dip >= min_quiet,
                "size={size}: quiet_zone_dip={} < min_quiet={min_quiet}",
                layout.quiet_zone_dip
            );
            let matrix_dip = size as f32 * layout.cell_size;
            assert!(layout.origin_x >= card.left + min_quiet);
            assert!(layout.origin_y >= card.top + min_quiet);
            assert!(layout.origin_x + matrix_dip <= card.right - min_quiet);
            assert!(layout.origin_y + matrix_dip <= card.bottom - min_quiet);
        }
    }

    #[test]
    fn removing_last_shared_file_clears_staged_state_so_next_drop_only_shares_new_file() {
        let dir = PathBuf::from(r"C:\Users\demo\Downloads");
        let idle = QrSnapshot {
            mode: QrMode::Send,
            state: QrSessionState::Idle,
            url: None,
            display_host: None,
            qr: None,
            remaining_secs: 0,
            send_files: Vec::new(),
            received_files: Vec::new(),
            output_dir: dir.clone(),
            active_transfer_name: None,
            active_transfer_bytes: 0,
            active_transfer_total: 0,
        };
        let mut ui = QrUiState::new(idle.clone());
        let file_a = PathBuf::from(r"C:\tmp\secret_a.pdf");
        let file_b = PathBuf::from(r"C:\tmp\photo_b.png");

        // 1. Stage A and activate Send session
        ui.replace_staged_files(std::slice::from_ref(&file_a));
        let mut active_a = idle.clone();
        active_a.state = QrSessionState::Active;
        active_a.send_files = vec![QrSendFile {
            path: file_a.clone(),
            name: "secret_a.pdf".into(),
            size_bytes: 4096,
            download_count: 0,
        }];
        ui.set_snapshot(active_a);
        assert_eq!(ui.staged_paths, vec![file_a.clone()]);

        // 2. Remove last shared file A -> service transitions to Idle with empty send_files
        ui.set_snapshot(idle.clone());
        assert!(
            ui.staged_paths.is_empty(),
            "removing last shared file must clear staged_paths"
        );
        assert_eq!(ui.send_file_count(), 0);

        // 3. Drop B onto QR Drop -> ONLY B is staged/shared, zero ghost resharing of A
        ui.replace_staged_files(std::slice::from_ref(&file_b));
        assert_eq!(ui.staged_paths, vec![file_b.clone()]);
        assert!(!ui.staged_paths.contains(&file_a));
    }

    #[test]
    fn qr_layout_and_header_clamp_safely_with_zero_overlapping_hitboxes_across_widths() {
        let test_widths = [0.0f32, 78.0, 148.0, 280.2, 308.0, DETAIL_W];
        for width in test_widths {
            let x0 = (ISLAND_HOST_W as f32 - width) * 0.5;
            let y0 = TOP_MARGIN;
            let content_y = y0 + CONTENT_TOP_OFFSET;
            let pill_bottom = y0 + QR_EXPANDED_H;
            assert!(pill_bottom <= ISLAND_HOST_H as f32);

            // Header checks for both idle and active states
            for active in [false, true] {
                let hdr = qr_header_right_rects(x0, y0, width, active);
                let back_r = detail_header_back_rect(x0, y0);
                let settings_opt = detail_header_settings_rect_opt(x0, y0, width);
                let mut hdr_rects = Vec::new();
                if let Some(r) = hdr.send_seg_r {
                    assert!(r.left <= r.right && r.top <= r.bottom);
                    hdr_rects.push(r);
                }
                if let Some(r) = hdr.recv_seg_r {
                    assert!(r.left <= r.right && r.top <= r.bottom);
                    hdr_rects.push(r);
                }
                if let Some(r) = hdr.countdown_r {
                    assert!(r.left <= r.right && r.top <= r.bottom);
                    hdr_rects.push(r);
                }
                if let Some(r) = hdr.stop_r {
                    assert!(r.left <= r.right && r.top <= r.bottom);
                    hdr_rects.push(r);
                }
                if width >= 42.0 {
                    hdr_rects.push(back_r);
                }
                if let Some(settings_r) = settings_opt {
                    hdr_rects.push(settings_r);
                }
                for i in 0..hdr_rects.len() {
                    for j in (i + 1)..hdr_rects.len() {
                        assert!(
                            !rects_overlap(hdr_rects[i], hdr_rects[j]),
                            "header overlap at w={width}, active={active}: {:?} vs {:?}",
                            hdr_rects[i],
                            hdr_rects[j]
                        );
                    }
                }
            }

            // Body layout checks across Send (with/without shelf chips) & Receive (with/without progress)
            for (chips, prog) in [(false, false), (true, false), (false, true), (true, true)] {
                let l = qr_view_layout(x0, content_y, width, chips, prog);
                let all_rects = [
                    l.left_r,
                    l.qr_card_r,
                    l.host_r,
                    l.status_r,
                    l.sub_status_r,
                    l.progress_track_r,
                    l.left_alt_btn_r,
                    l.left_drop_hit_r,
                    l.send_hdr_r,
                    l.send_add_r,
                    l.send_list_r,
                    l.send_primary_r,
                    l.send_clear_r,
                    l.recv_folder_r,
                    l.recv_open_dir_r,
                    l.recv_list_r,
                ];
                for r in all_rects {
                    assert!(r.left.is_finite() && r.right.is_finite());
                    assert!(r.top.is_finite() && r.bottom.is_finite());
                    assert!(r.left <= r.right + 0.001, "inverted X at w={width}: {r:?}");
                    assert!(r.top <= r.bottom + 0.001, "inverted Y at w={width}: {r:?}");
                    assert!(
                        r.left >= x0 - 0.001 && r.right <= x0 + width + 0.001,
                        "rect overflow X at w={width}: {r:?} outside [{x0}..{}]",
                        x0 + width
                    );
                }

                // Send interactive hitboxes must never overlap each other
                let send_hits = [
                    l.left_drop_hit_r,
                    l.left_alt_btn_r,
                    l.send_add_r,
                    l.send_list_r,
                    l.send_primary_r,
                    l.send_clear_r,
                ];
                for i in 0..send_hits.len() {
                    for j in (i + 1)..send_hits.len() {
                        assert!(
                            !rects_overlap(send_hits[i], send_hits[j]),
                            "send hitbox overlap at w={width}: {:?} vs {:?}",
                            send_hits[i],
                            send_hits[j]
                        );
                    }
                }

                // Receive interactive hitboxes must never overlap each other
                let recv_hits = [
                    l.left_alt_btn_r,
                    l.recv_folder_r,
                    l.recv_open_dir_r,
                    l.recv_list_r,
                ];
                for i in 0..recv_hits.len() {
                    for j in (i + 1)..recv_hits.len() {
                        assert!(
                            !rects_overlap(recv_hits[i], recv_hits[j]),
                            "recv hitbox overlap at w={width}: {:?} vs {:?}",
                            recv_hits[i],
                            recv_hits[j]
                        );
                    }
                }

                if width >= DETAIL_W {
                    assert!((l.left_r.right - l.left_r.left - 242.0).abs() < 0.5);
                    assert!((l.send_list_r.right - l.send_list_r.left - 378.0).abs() < 0.5);
                    assert!((l.recv_list_r.right - l.recv_list_r.left - 378.0).abs() < 0.5);
                    assert!((l.qr_card_r.right - l.qr_card_r.left - QR_CARD_SIDE).abs() < 0.5);
                    assert!(l.left_r.bottom <= pill_bottom - 10.0);
                    assert!(l.send_clear_r.bottom <= pill_bottom - 10.0);
                    assert!(l.recv_list_r.bottom <= pill_bottom - 10.0);
                }
            }
        }
    }

    #[test]
    fn qr_header_mode_switch_and_stop_hit_test_cleanly_at_detail_width() {
        let x0 = (ISLAND_HOST_W as f32 - DETAIL_W) * 0.5;
        let y0 = TOP_MARGIN;
        let pill = rect_f(x0, y0, DETAIL_W, QR_EXPANDED_H);
        let hdr = qr_header_right_rects(x0, y0, DETAIL_W, true);
        let send_r = hdr.send_seg_r.expect("send segment");
        let recv_r = hdr.recv_seg_r.expect("recv segment");
        let stop_r = hdr.stop_r.expect("stop button");
        assert!(hdr.countdown_r.is_some());

        let hits = vec![
            HitBox {
                rect: send_r,
                target: HitTarget::QrSelectMode(QrMode::Send),
            },
            HitBox {
                rect: recv_r,
                target: HitTarget::QrSelectMode(QrMode::Receive),
            },
            HitBox {
                rect: stop_r,
                target: HitTarget::External(IslandAction::QrStop),
            },
        ];

        assert!(matches!(
            resolve_island_click(
                (recv_r.left + recv_r.right) * 0.5,
                (recv_r.top + recv_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::QrSelectMode(QrMode::Receive))
        ));
        assert!(matches!(
            resolve_island_click(
                (stop_r.left + stop_r.right) * 0.5,
                (stop_r.top + stop_r.bottom) * 0.5,
                true,
                false,
                false,
                pill,
                &hits
            ),
            Some(HitTarget::External(IslandAction::QrStop))
        ));
    }

    #[test]
    fn qr_view_contains_zero_emojis() {
        let src = include_str!("qr_view.rs");
        for ch in src.chars() {
            let cp = ch as u32;
            let is_emoji = (0x1F300..=0x1FAFF).contains(&cp)
                || (0x2600..=0x27BF).contains(&cp);
            assert!(
                !is_emoji,
                "unexpected emoji character U+{cp:04X} found in qr_view.rs"
            );
        }
    }

    #[test]
    fn qr_formatting_helpers_produce_clean_tabular_labels() {
        assert_eq!(format_qr_countdown(300), "5:00");
        assert_eq!(format_qr_countdown(298), "4:58");
        assert_eq!(format_qr_countdown(9), "0:09");
        assert_eq!(format_qr_countdown(0), "0:00");
        assert_eq!(transfer_progress_pct(0, 0), 0);
        assert_eq!(transfer_progress_pct(64, 100), 64);
        assert_eq!(transfer_progress_pct(200, 100), 100);
        assert_eq!(folder_leaf_label(Path::new(r"C:\Users\demo\Downloads")), "Downloads");
    }
}
