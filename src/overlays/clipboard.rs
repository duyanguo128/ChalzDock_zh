use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, IDWriteTextLayout};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_DOWN, VK_END, VK_HOME, VK_RETURN, VK_TAB, VK_UP,
};

use crate::config::AppConfig;
use crate::gfx::dcomp::{
    apply_dwm_acrylic, point_in_rect, rect_f, CompositionSurface, FontWeight, GfxContext,
    SurfaceRole, TextAlign, ThemeTokens,
};
use crate::sys::shelf::{ClipboardFilter, ShelfItem, ShelfKind, ShelfStore};

pub const CLIPBOARD_W: u32 = 560;
pub const CLIPBOARD_H: u32 = 440;

const HEADER_H: f32 = 54.0;
const FILTER_BAR_Y: f32 = 54.0;
const FILTER_BAR_H: f32 = 34.0;
const LIST_TOP: f32 = 90.0;
const LIST_H: f32 = 316.0;
const FOOTER_Y: f32 = 408.0;
const FOOTER_H: f32 = 32.0;

const ROW_H: f32 = 52.0;
const ROW_GAP: f32 = 6.0;
const ROW_STRIDE: f32 = ROW_H + ROW_GAP;
const LIST_PAD_X: f32 = 12.0;
const LIST_PAD_Y: f32 = 4.0;
const THUMB_SIZE: f32 = 36.0;
const ACTION_BTN_SIZE: f32 = 26.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardAction {
    PasteItem(u64),
    CopyItem(u64),
    TogglePin(u64),
    RemoveItem(u64),
    ClearUnpinned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    ClearUnpinned,
    Filter(usize),
    Row(usize),
    RowPin(usize),
    RowDelete(usize),
}

struct ClipboardState {
    w: f32,
    query: String,
    filter: ClipboardFilter,
    selected: usize,
    scroll_offset: f32,
    mouse_pos: Option<(f32, f32)>,
    row_ids: Vec<u64>,
    row_rects: Vec<D2D_RECT_F>,
    pin_rects: Vec<D2D_RECT_F>,
    delete_rects: Vec<D2D_RECT_F>,
    filter_rects: [D2D_RECT_F; 5],
    clear_rect: D2D_RECT_F,
    has_unpinned: bool,
}

impl ClipboardState {
    fn new(w: f32) -> Self {
        let clear_rect = rect_f(w - 44.0, 13.0, 28.0, 28.0);
        let filter_rects = compute_filter_rects(w);
        Self {
            w,
            query: String::new(),
            filter: ClipboardFilter::All,
            selected: 0,
            scroll_offset: 0.0,
            mouse_pos: None,
            row_ids: Vec::new(),
            row_rects: Vec::new(),
            pin_rects: Vec::new(),
            delete_rects: Vec::new(),
            filter_rects,
            clear_rect,
            has_unpinned: false,
        }
    }

    fn reset_open(&mut self) {
        self.query.clear();
        self.filter = ClipboardFilter::All;
        self.selected = 0;
        self.scroll_offset = 0.0;
        self.mouse_pos = None;
    }

    fn list_viewport(&self) -> D2D_RECT_F {
        rect_f(0.0, LIST_TOP, self.w, LIST_H)
    }

    fn max_scroll(&self, count: usize) -> f32 {
        if count == 0 {
            return 0.0;
        }
        let content_h = LIST_PAD_Y * 2.0 + count as f32 * ROW_H + (count.saturating_sub(1) as f32) * ROW_GAP;
        (content_h - LIST_H).max(0.0)
    }

    fn clamp_scroll(&mut self, count: usize) {
        let max_s = self.max_scroll(count);
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_s);
    }

    fn visible_row_range(&self, count: usize) -> Option<(usize, usize)> {
        if count == 0 {
            return None;
        }
        let max_idx = count - 1;
        let first = (((self.scroll_offset - LIST_PAD_Y - 1e-3) / ROW_STRIDE)
            .ceil()
            .max(0.0) as usize)
            .min(max_idx);
        let last = (((self.scroll_offset + LIST_H - LIST_PAD_Y - ROW_H + 1e-3) / ROW_STRIDE)
            .floor()
            .max(0.0) as usize)
            .min(max_idx);
        if first <= last {
            Some((first, last))
        } else {
            let nearest = (((self.scroll_offset - LIST_PAD_Y).max(0.0) / ROW_STRIDE).round()
                as usize)
                .min(max_idx);
            Some((nearest, nearest))
        }
    }

    fn select_and_scroll(&mut self, next_selected: usize) -> bool {
        let count = self.row_ids.len();
        if count == 0 {
            return false;
        }
        let prev_selected = self.selected;
        let prev_scroll = self.scroll_offset;
        self.selected = next_selected.min(count - 1);
        self.ensure_selected_visible(count);
        self.selected != prev_selected || (self.scroll_offset - prev_scroll).abs() > f32::EPSILON
    }

    fn ensure_selected_visible(&mut self, count: usize) {
        if count == 0 {
            self.selected = 0;
            self.scroll_offset = 0.0;
            return;
        }
        self.selected = self.selected.min(count - 1);
        let item_top = LIST_PAD_Y + self.selected as f32 * ROW_STRIDE;
        let item_bottom = item_top + ROW_H;
        if item_top < self.scroll_offset + LIST_PAD_Y {
            self.scroll_offset = (item_top - LIST_PAD_Y).max(0.0);
        } else if item_bottom > self.scroll_offset + LIST_H - LIST_PAD_Y {
            self.scroll_offset = item_bottom - LIST_H + LIST_PAD_Y;
        }
        self.clamp_scroll(count);
    }

    fn cycle_filter(&mut self, backward: bool) {
        let idx = ClipboardFilter::ALL
            .iter()
            .position(|&f| f == self.filter)
            .unwrap_or(0);
        let len = ClipboardFilter::ALL.len();
        let next = if backward {
            (idx + len - 1) % len
        } else {
            (idx + 1) % len
        };
        self.filter = ClipboardFilter::ALL[next];
        self.selected = 0;
        self.scroll_offset = 0.0;
    }

    fn on_char(&mut self, ch: char) -> bool {
        if !ch.is_control() && self.query.len() < 96 {
            self.query.push(ch);
            self.selected = 0;
            self.scroll_offset = 0.0;
            return true;
        }
        false
    }

    fn delete_prev_word(&mut self) {
        while self.query.ends_with(char::is_whitespace) {
            self.query.pop();
        }
        while let Some(ch) = self.query.chars().next_back() {
            if ch.is_whitespace() {
                break;
            }
            self.query.pop();
        }
    }

    fn on_key(&mut self, vk: u16, ctrl_down: bool, shift_down: bool) -> (bool, Option<ClipboardAction>) {
        match vk {
            x if x == VK_UP.0 => {
                if self.row_ids.is_empty() {
                    (false, None)
                } else {
                    let next = if self.selected == 0 {
                        self.row_ids.len() - 1
                    } else {
                        self.selected - 1
                    };
                    (self.select_and_scroll(next), None)
                }
            }
            x if x == VK_DOWN.0 => {
                if self.row_ids.is_empty() {
                    (false, None)
                } else {
                    let next = (self.selected + 1) % self.row_ids.len();
                    (self.select_and_scroll(next), None)
                }
            }
            x if x == VK_HOME.0 => (self.select_and_scroll(0), None),
            x if x == VK_END.0 => {
                if self.row_ids.is_empty() {
                    (false, None)
                } else {
                    (self.select_and_scroll(self.row_ids.len() - 1), None)
                }
            }
            x if x == VK_TAB.0 => {
                self.cycle_filter(shift_down);
                (true, None)
            }
            x if x == VK_BACK.0 => {
                if self.query.is_empty() {
                    (false, None)
                } else {
                    if ctrl_down {
                        self.delete_prev_word();
                    } else {
                        self.query.pop();
                    }
                    self.selected = 0;
                    self.scroll_offset = 0.0;
                    (true, None)
                }
            }
            x if x == VK_RETURN.0 => {
                if let Some(&id) = self.row_ids.get(self.selected) {
                    let action = if ctrl_down {
                        ClipboardAction::CopyItem(id)
                    } else {
                        ClipboardAction::PasteItem(id)
                    };
                    (false, Some(action))
                } else {
                    (false, None)
                }
            }
            _ => (false, None),
        }
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        let count = self.row_ids.len();
        let max_s = self.max_scroll(count);
        if max_s <= 0.0 {
            return false;
        }
        let step = -(delta as f32 / 120.0) * 44.0;
        let next = (self.scroll_offset + step).clamp(0.0, max_s);
        let scroll_changed = (next - self.scroll_offset).abs() > 0.1;
        if scroll_changed {
            self.scroll_offset = next;
        }
        let prev_selected = self.selected;
        if let Some((first_visible, last_visible)) = self.visible_row_range(count) {
            self.selected = self.selected.clamp(first_visible, last_visible);
        }
        scroll_changed || self.selected != prev_selected
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<HoverTarget> {
        if self.has_unpinned && point_in_rect(x, y, self.clear_rect) {
            return Some(HoverTarget::ClearUnpinned);
        }
        for (i, r) in self.filter_rects.iter().enumerate() {
            if point_in_rect(x, y, *r) {
                return Some(HoverTarget::Filter(i));
            }
        }
        let vp = self.list_viewport();
        if point_in_rect(x, y, vp) {
            for (i, r) in self.row_rects.iter().enumerate() {
                if point_in_rect(x, y, *r) {
                    if self.pin_rects.get(i).is_some_and(|pr| point_in_rect(x, y, *pr)) {
                        return Some(HoverTarget::RowPin(i));
                    }
                    if self.delete_rects.get(i).is_some_and(|dr| point_in_rect(x, y, *dr)) {
                        return Some(HoverTarget::RowDelete(i));
                    }
                    return Some(HoverTarget::Row(i));
                }
            }
        }
        None
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) -> bool {
        let old = self.mouse_pos.and_then(|(mx, my)| self.hit_test(mx, my));
        self.mouse_pos = Some((x, y));
        let new = self.hit_test(x, y);
        old != new
    }

    fn on_mouse_leave(&mut self) -> bool {
        let had = self.mouse_pos.is_some();
        self.mouse_pos = None;
        had
    }

    fn on_click(&mut self, x: f32, y: f32) -> (bool, Option<ClipboardAction>) {
        match self.hit_test(x, y) {
            Some(HoverTarget::ClearUnpinned) => (false, Some(ClipboardAction::ClearUnpinned)),
            Some(HoverTarget::Filter(i)) => {
                if let Some(&f) = ClipboardFilter::ALL.get(i) {
                    if self.filter != f {
                        self.filter = f;
                        self.selected = 0;
                        self.scroll_offset = 0.0;
                        return (true, None);
                    }
                }
                (false, None)
            }
            Some(HoverTarget::RowPin(i)) => {
                (false, self.row_ids.get(i).copied().map(ClipboardAction::TogglePin))
            }
            Some(HoverTarget::RowDelete(i)) => {
                (false, self.row_ids.get(i).copied().map(ClipboardAction::RemoveItem))
            }
            Some(HoverTarget::Row(i)) => {
                self.selected = i;
                (false, self.row_ids.get(i).copied().map(ClipboardAction::PasteItem))
            }
            None => (false, None),
        }
    }

    fn sync_layout(&mut self, items: &[&ShelfItem], has_unpinned: bool) {
        self.has_unpinned = has_unpinned;
        if items.is_empty() {
            self.selected = 0;
            self.scroll_offset = 0.0;
        } else {
            if self.selected >= items.len() {
                self.selected = items.len() - 1;
            }
            self.clamp_scroll(items.len());
        }

        self.row_ids.clear();
        self.row_rects.clear();
        self.pin_rects.clear();
        self.delete_rects.clear();

        let row_w = self.w - LIST_PAD_X * 2.0;
        for (i, item) in items.iter().enumerate() {
            let y = LIST_TOP + LIST_PAD_Y + i as f32 * ROW_STRIDE - self.scroll_offset;
            let r = rect_f(LIST_PAD_X, y, row_w, ROW_H);
            let btn_y = y + (ROW_H - ACTION_BTN_SIZE) * 0.5;
            let pin_r = rect_f(r.right - 64.0, btn_y, ACTION_BTN_SIZE, ACTION_BTN_SIZE);
            let del_r = rect_f(r.right - 34.0, btn_y, ACTION_BTN_SIZE, ACTION_BTN_SIZE);
            self.row_ids.push(item.id);
            self.row_rects.push(r);
            self.pin_rects.push(pin_r);
            self.delete_rects.push(del_r);
        }
    }
}

fn compute_filter_rects(w: f32) -> [D2D_RECT_F; 5] {
    let widths = [44.0, 52.0, 66.0, 52.0, 64.0];
    let gap = 6.0;
    let y = FILTER_BAR_Y + (FILTER_BAR_H - 24.0) * 0.5;
    let mut x = 16.0;
    let mut out = [rect_f(0.0, 0.0, 0.0, 0.0); 5];
    for (i, &pw) in widths.iter().enumerate() {
        out[i] = rect_f(x, y, pw, 24.0);
        x += pw + gap;
        if x > w - 16.0 {
            break;
        }
    }
    out
}

pub struct ClipboardView {
    pub visible: bool,
    pub surface: CompositionSurface,
    pub w: f32,
    pub h: f32,
    state: ClipboardState,
    gpu_thumbs: HashMap<u64, ID2D1Bitmap1>,
    fmt_input: IDWriteTextFormat,
    fmt_pill: IDWriteTextFormat,
    fmt_title: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_count: IDWriteTextFormat,
    fmt_empty: IDWriteTextFormat,
}

impl ClipboardView {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        dpi_scale: f32,
        acrylic: bool,
    ) -> windows::core::Result<Self> {
        let pw = (CLIPBOARD_W as f32 * dpi_scale).round() as u32;
        let ph = (CLIPBOARD_H as f32 * dpi_scale).round() as u32;
        let surface = CompositionSurface::new(gfx, hwnd, pw, ph, dpi_scale)?;
        if acrylic {
            apply_dwm_acrylic(hwnd, true);
        }

        Ok(Self {
            visible: false,
            surface,
            w: CLIPBOARD_W as f32,
            h: CLIPBOARD_H as f32,
            state: ClipboardState::new(CLIPBOARD_W as f32),
            gpu_thumbs: HashMap::new(),
            fmt_input: gfx.create_text_format(15.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_pill: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_title: gfx.create_text_format(13.0, FontWeight::SemiBold, TextAlign::Left, false)?,
            fmt_sub: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_count: gfx.create_text_format(11.0, FontWeight::Normal, TextAlign::Right, false)?,
            fmt_empty: gfx.create_text_format(13.0, FontWeight::Normal, TextAlign::Center, false)?,
        })
    }

    pub fn reset_open(&mut self) {
        self.state.reset_open();
        self.visible = true;
    }

    pub fn on_char(&mut self, ch: char) -> bool {
        self.state.on_char(ch)
    }

    pub fn on_key(&mut self, vk: u16, ctrl_down: bool, shift_down: bool) -> (bool, Option<ClipboardAction>) {
        self.state.on_key(vk, ctrl_down, shift_down)
    }

    pub fn on_mouse_move(&mut self, x: f32, y: f32) -> bool {
        self.state.on_mouse_move(x, y)
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        self.state.on_mouse_leave()
    }

    pub fn on_wheel(&mut self, delta: i32) -> bool {
        self.state.on_wheel(delta)
    }

    pub fn on_click(&mut self, x: f32, y: f32) -> (bool, Option<ClipboardAction>) {
        self.state.on_click(x, y)
    }

    fn sync_gpu_thumbs(&mut self, gfx: &GfxContext, shelf_store: &ShelfStore) {
        let valid_ids: HashSet<u64> = shelf_store
            .items()
            .iter()
            .filter(|it| matches!(it.kind, ShelfKind::Image { .. } | ShelfKind::File { icon: Some(_), .. }))
            .map(|it| it.id)
            .collect();
        self.gpu_thumbs.retain(|id, _| valid_ids.contains(id));

        for item in shelf_store.items() {
            if self.gpu_thumbs.contains_key(&item.id) {
                continue;
            }
            match &item.kind {
                ShelfKind::Image {
                    thumb_bgra,
                    thumb_w,
                    thumb_h,
                    ..
                } => {
                    if let Ok(bmp) = gfx.load_bitmap_from_bgra(
                        &self.surface.dc,
                        *thumb_w,
                        *thumb_h,
                        thumb_bgra,
                    ) {
                        self.gpu_thumbs.insert(item.id, bmp);
                    }
                }
                ShelfKind::File {
                    icon: Some(raw), ..
                } => {
                    if let Ok(bmp) = gfx.load_bitmap_from_bgra(
                        &self.surface.dc,
                        raw.width,
                        raw.height,
                        &raw.bgra,
                    ) {
                        self.gpu_thumbs.insert(item.id, bmp);
                    }
                }
                _ => {}
            }
        }
    }

    fn measure_query_width(&self, gfx: &GfxContext, max_w: f32) -> f32 {
        if self.state.query.is_empty() {
            return 0.0;
        }
        let w16: Vec<u16> = self.state.query.encode_utf16().collect();
        unsafe {
            let layout: windows::core::Result<IDWriteTextLayout> = gfx.dwrite.CreateTextLayout(
                &w16,
                &self.fmt_input,
                max_w,
                34.0,
            );
            if let Ok(layout) = layout {
                let mut metrics = Default::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace.min(max_w);
                }
            }
        }
        0.0
    }

    pub fn render(&mut self, gfx: &GfxContext, cfg: &AppConfig, shelf_store: &ShelfStore) {
        self.sync_gpu_thumbs(gfx, shelf_store);
        let filtered = shelf_store.filtered_items(self.state.filter, &self.state.query);
        let has_unpinned = shelf_store.items().iter().any(|item| !item.pinned);
        self.state.sync_layout(&filtered, has_unpinned);

        let hover = self.state.mouse_pos.and_then(|(mx, my)| self.state.hit_test(mx, my));
        let tokens = ThemeTokens::from_config(cfg);
        let alpha = if cfg.acrylic_backdrop {
            0.20
        } else {
            cfg.dock_opacity.clamp(0.42, 0.90)
        };
        let radius = if cfg.acrylic_backdrop { 10.0 } else { 16.0 };

        self.surface.begin_draw();
        self.surface.draw_themed_glass(
            cfg,
            SurfaceRole::DenseOverlay,
            rect_f(0.0, 0.0, self.w, self.h),
            radius,
            alpha,
            false,
        );

        // 1. Search Header (54px)
        let search_col = if tokens.is_liquid {
            tokens.text_primary
        } else {
            (0.90, 0.90, 0.92, 0.95)
        };
        self.surface.stroke_ellipse(27.0, 26.0, 6.5, 6.5, 1.7, search_col);
        self.surface.draw_line(31.8, 30.8, 36.6, 35.6, 1.8, search_col);

        let input_r = rect_f(48.0, 10.0, self.w - 102.0, 34.0);
        let query_empty = self.state.query.is_empty();
        let display_q = if query_empty {
            "Search clipboard history..."
        } else {
            &self.state.query
        };
        self.surface.draw_text_themed(
            cfg,
            display_q,
            &self.fmt_input,
            input_r,
            if query_empty {
                tokens.text_muted
            } else {
                tokens.text_primary
            },
        );
        // Crisp caret right after typed query (or at start when empty)
        let caret_dx = self.measure_query_width(gfx, input_r.right - input_r.left);
        let caret_x = (input_r.left + caret_dx + 1.0).min(input_r.right - 2.0);
        self.surface.draw_line(
            caret_x,
            18.0,
            caret_x,
            36.0,
            1.4,
            (0.90, 0.90, 0.92, 0.85),
        );

        // Clear Unpinned icon-only button
        let clear_hovered = hover == Some(HoverTarget::ClearUnpinned);
        if has_unpinned {
            let fill_a = if clear_hovered { 0.16 } else { 0.08 };
            self.surface.fill_rounded_rect(
                self.state.clear_rect,
                8.0,
                (1.0, 1.0, 1.0, fill_a),
            );
            if clear_hovered {
                self.surface.stroke_rounded_rect(
                    self.state.clear_rect,
                    8.0,
                    1.0,
                    tokens.hover_rim,
                );
            }
        }
        let trash_col = if has_unpinned {
            if clear_hovered {
                tokens.text_primary
            } else {
                tokens.text_secondary
            }
        } else {
            (tokens.text_muted.0, tokens.text_muted.1, tokens.text_muted.2, 0.35)
        };
        draw_trash_glyph(&self.surface, self.state.clear_rect, trash_col);

        self.surface.draw_line(16.0, HEADER_H, self.w - 16.0, HEADER_H, 1.0, tokens.divider);

        // 2. Filter Pills Bar (34px)
        for (i, (&filter, &pill_r)) in ClipboardFilter::ALL
            .iter()
            .zip(self.state.filter_rects.iter())
            .enumerate()
        {
            let active = self.state.filter == filter;
            let hovered = hover == Some(HoverTarget::Filter(i));
            if active {
                self.surface.fill_rounded_rect(
                    pill_r,
                    12.0,
                    if tokens.is_liquid {
                        tokens.active_pill_fill
                    } else {
                        (0.141, 0.141, 0.161, 0.95) // #242429
                    },
                );
                // Specular top highlight
                self.surface.draw_line(
                    pill_r.left + 8.0,
                    pill_r.top + 1.0,
                    pill_r.right - 8.0,
                    pill_r.top + 1.0,
                    1.0,
                    (1.0, 1.0, 1.0, 0.24),
                );
                self.surface.stroke_rounded_rect(
                    pill_r,
                    12.0,
                    1.0,
                    tokens.active_pill_rim,
                );
            } else if hovered {
                self.surface.fill_rounded_rect(pill_r, 12.0, tokens.hover_fill);
                self.surface.stroke_rounded_rect(pill_r, 12.0, 1.0, tokens.hover_rim);
            }
            self.surface.draw_text_themed(
                cfg,
                filter.label(),
                &self.fmt_pill,
                pill_r,
                if active {
                    tokens.text_primary
                } else if hovered {
                    tokens.text_secondary
                } else {
                    tokens.text_muted
                },
            );
        }

        self.surface.draw_line(
            16.0,
            FILTER_BAR_Y + FILTER_BAR_H,
            self.w - 16.0,
            FILTER_BAR_Y + FILTER_BAR_H,
            1.0,
            tokens.divider,
        );

        // 3. Scrollable History List (clipped D2D layer)
        let list_vp = self.state.list_viewport();
        let clipped = self.surface.push_rounded_clip(list_vp, 4.0);
        if filtered.is_empty() {
            let msg = if shelf_store.items().is_empty() {
                "Clipboard is empty"
            } else {
                "No matching clips"
            };
            self.surface.draw_text_themed(
                cfg,
                msg,
                &self.fmt_empty,
                rect_f(24.0, LIST_TOP + LIST_H * 0.5 - 16.0, self.w - 48.0, 32.0),
                tokens.text_muted,
            );
        } else {
            for (i, item) in filtered.iter().enumerate() {
                let r = self.state.row_rects[i];
                if r.bottom < LIST_TOP || r.top > LIST_TOP + LIST_H {
                    continue;
                }
                let row_hovered = matches!(
                    hover,
                    Some(HoverTarget::Row(idx) | HoverTarget::RowPin(idx) | HoverTarget::RowDelete(idx)) if idx == i
                );
                let active = i == self.state.selected || row_hovered;
                if active {
                    if tokens.is_liquid {
                        self.surface.draw_themed_card(cfg, r, 10.0, row_hovered);
                    } else {
                        self.surface.fill_rounded_rect(
                            r,
                            10.0,
                            (0.141, 0.141, 0.161, if row_hovered { 0.92 } else { 0.78 }),
                        );
                        self.surface.stroke_rounded_rect(
                            r,
                            10.0,
                            1.0,
                            (1.0, 1.0, 1.0, if row_hovered { 0.18 } else { 0.12 }),
                        );
                    }
                }

                // Left 36x36 thumbnail / icon well
                let icon_r = rect_f(r.left + 8.0, r.top + (ROW_H - THUMB_SIZE) * 0.5, THUMB_SIZE, THUMB_SIZE);
                if let Some(bmp) = self.gpu_thumbs.get(&item.id) {
                    self.surface.fill_rounded_rect(icon_r, 8.0, (0.094, 0.094, 0.106, 0.7));
                    self.surface.draw_bitmap_rounded(bmp, icon_r, 8.0, 1.0);
                    self.surface.stroke_rounded_rect(icon_r, 8.0, 1.0, (1.0, 1.0, 1.0, 0.12));
                } else {
                    self.surface.fill_rounded_rect(icon_r, 8.0, (1.0, 1.0, 1.0, 0.09));
                    match &item.kind {
                        ShelfKind::Text { .. } => {
                            draw_text_glyph(&self.surface, icon_r, tokens.text_primary);
                        }
                        ShelfKind::File { is_dir, .. } => {
                            draw_file_glyph(&self.surface, icon_r, *is_dir, tokens.text_primary);
                        }
                        ShelfKind::Image { .. } => {
                            draw_image_glyph(&self.surface, icon_r, tokens.text_primary);
                        }
                    }
                }

                // Center two-line text
                let text_x = icon_r.right + 10.0;
                let text_w = (r.right - 74.0 - text_x).max(40.0);
                let title = match &item.kind {
                    ShelfKind::Text { preview, .. } => preview.as_str(),
                    ShelfKind::Image { .. } => "Image",
                    ShelfKind::File { name, .. } => name.as_str(),
                };
                self.surface.draw_text_themed(
                    cfg,
                    title,
                    &self.fmt_title,
                    rect_f(text_x, r.top + 8.0, text_w, 18.0),
                    tokens.text_primary,
                );
                let sub = if item.pinned {
                    format!("{}  ·  Pinned", item.meta_label)
                } else {
                    item.meta_label.clone()
                };
                self.surface.draw_text_themed(
                    cfg,
                    &sub,
                    &self.fmt_sub,
                    rect_f(text_x, r.top + 27.0, text_w, 16.0),
                    tokens.text_muted,
                );

                // Right icon-only Pin & Delete buttons
                let pin_r = self.state.pin_rects[i];
                let del_r = self.state.delete_rects[i];
                let pin_hov = hover == Some(HoverTarget::RowPin(i));
                let del_hov = hover == Some(HoverTarget::RowDelete(i));

                if item.pinned || active {
                    if item.pinned || pin_hov {
                        self.surface.fill_rounded_rect(
                            pin_r,
                            7.0,
                            (1.0, 1.0, 1.0, if pin_hov { 0.20 } else { 0.12 }),
                        );
                    }
                    let pin_col = if item.pinned || pin_hov {
                        (0.894, 0.894, 0.906, 0.98) // #E4E4E7 platinum
                    } else {
                        tokens.text_muted
                    };
                    draw_pin_glyph(&self.surface, pin_r, item.pinned, pin_col);
                }

                if active {
                    if del_hov {
                        self.surface.fill_rounded_rect(del_r, 7.0, (1.0, 1.0, 1.0, 0.18));
                    }
                    let del_col = if del_hov {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    };
                    draw_close_glyph(&self.surface, del_r, del_col);
                }
            }
        }
        if clipped {
            self.surface.pop_rounded_clip();
        }

        // 4. Footer Hint Bar (32px)
        self.surface.draw_line(16.0, FOOTER_Y, self.w - 16.0, FOOTER_Y, 1.0, tokens.divider);
        self.surface.draw_text_themed(
            cfg,
            "Enter Paste  ·  Ctrl+Enter Copy  ·  Tab Filter  ·  Esc Close",
            &self.fmt_sub,
            rect_f(16.0, FOOTER_Y + 2.0, self.w - 110.0, FOOTER_H - 4.0),
            tokens.text_muted,
        );
        let count_label = format!("{} of {}", filtered.len(), shelf_store.items().len());
        self.surface.draw_text_themed(
            cfg,
            &count_label,
            &self.fmt_count,
            rect_f(self.w - 96.0, FOOTER_Y + 2.0, 80.0, FOOTER_H - 4.0),
            tokens.text_muted,
        );

        self.surface.end_draw();
    }
}

fn draw_trash_glyph(surface: &CompositionSurface, r: D2D_RECT_F, col: (f32, f32, f32, f32)) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    surface.draw_line(cx - 5.5, cy - 3.5, cx + 5.5, cy - 3.5, 1.35, col);
    surface.draw_line(cx - 2.2, cy - 5.8, cx + 2.2, cy - 5.8, 1.35, col);
    surface.draw_line(cx - 4.2, cy - 3.5, cx - 3.5, cy + 5.5, 1.3, col);
    surface.draw_line(cx + 4.2, cy - 3.5, cx + 3.5, cy + 5.5, 1.3, col);
    surface.draw_line(cx - 3.5, cy + 5.5, cx + 3.5, cy + 5.5, 1.35, col);
    surface.draw_line(cx - 1.3, cy - 1.2, cx - 1.3, cy + 3.2, 1.15, col);
    surface.draw_line(cx + 1.3, cy - 1.2, cx + 1.3, cy + 3.2, 1.15, col);
}

fn draw_text_glyph(surface: &CompositionSurface, r: D2D_RECT_F, col: (f32, f32, f32, f32)) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    surface.draw_line(cx - 6.5, cy - 4.5, cx + 6.5, cy - 4.5, 1.5, col);
    surface.draw_line(cx - 6.5, cy, cx + 6.5, cy, 1.5, col);
    surface.draw_line(cx - 6.5, cy + 4.5, cx + 2.5, cy + 4.5, 1.5, col);
}

fn draw_file_glyph(
    surface: &CompositionSurface,
    r: D2D_RECT_F,
    is_dir: bool,
    col: (f32, f32, f32, f32),
) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    if is_dir {
        surface.stroke_rounded_rect(rect_f(cx - 7.0, cy - 4.5, 14.0, 10.5), 2.0, 1.35, col);
        surface.draw_line(cx - 6.5, cy - 6.5, cx - 1.0, cy - 6.5, 1.45, col);
    } else {
        surface.stroke_rounded_rect(rect_f(cx - 5.5, cy - 7.0, 11.0, 14.0), 2.0, 1.35, col);
        surface.draw_line(cx - 2.8, cy - 2.0, cx + 2.8, cy - 2.0, 1.2, col);
        surface.draw_line(cx - 2.8, cy + 1.5, cx + 2.8, cy + 1.5, 1.2, col);
    }
}

fn draw_image_glyph(surface: &CompositionSurface, r: D2D_RECT_F, col: (f32, f32, f32, f32)) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    surface.stroke_rounded_rect(rect_f(cx - 7.0, cy - 5.5, 14.0, 11.0), 2.0, 1.35, col);
    surface.fill_ellipse(cx - 3.0, cy - 2.0, 1.3, 1.3, col);
    surface.draw_line(cx - 5.0, cy + 3.5, cx - 1.0, cy - 0.5, 1.3, col);
    surface.draw_line(cx - 1.0, cy - 0.5, cx + 2.0, cy + 2.0, 1.3, col);
    surface.draw_line(cx + 2.0, cy + 2.0, cx + 5.0, cy - 1.0, 1.3, col);
}

fn draw_pin_glyph(
    surface: &CompositionSurface,
    r: D2D_RECT_F,
    pinned: bool,
    col: (f32, f32, f32, f32),
) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    // Tilted pushpin
    surface.draw_line(cx - 2.5, cy - 5.0, cx + 3.5, cy - 5.0, 1.4, col);
    surface.draw_line(cx - 1.5, cy - 5.0, cx - 2.2, cy + 0.5, 1.3, col);
    surface.draw_line(cx + 2.5, cy - 5.0, cx + 3.2, cy + 0.5, 1.3, col);
    surface.draw_line(cx - 4.0, cy + 0.8, cx + 5.0, cy + 0.8, 1.5, col);
    surface.draw_line(cx + 0.5, cy + 0.8, cx + 0.5, cy + 5.8, 1.45, col);
    if pinned {
        surface.fill_ellipse(cx + 0.5, cy - 2.2, 1.8, 1.8, col);
    }
}

fn draw_close_glyph(surface: &CompositionSurface, r: D2D_RECT_F, col: (f32, f32, f32, f32)) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    surface.draw_line(cx - 3.8, cy - 3.8, cx + 3.8, cy + 3.8, 1.4, col);
    surface.draw_line(cx + 3.8, cy - 3.8, cx - 3.8, cy + 3.8, 1.4, col);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_store() -> ShelfStore {
        let mut store = ShelfStore::new();
        for i in 0..10 {
            store.push_text(&format!("Clipboard entry {i}"));
        }
        store
    }

    #[test]
    fn layout_bounds_do_not_overlap_footer() {
        const {
            assert!(HEADER_H <= FILTER_BAR_Y);
            assert!(FILTER_BAR_Y + FILTER_BAR_H <= LIST_TOP);
            assert!(LIST_TOP + LIST_H <= FOOTER_Y);
            assert!(FOOTER_Y + FOOTER_H <= CLIPBOARD_H as f32);
        }
    }

    #[test]
    fn filter_cycling_wraps_forward_and_backward() {
        let mut st = ClipboardState::new(CLIPBOARD_W as f32);
        assert_eq!(st.filter, ClipboardFilter::All);
        st.on_key(VK_TAB.0, false, false);
        assert_eq!(st.filter, ClipboardFilter::Text);
        st.on_key(VK_TAB.0, false, false);
        assert_eq!(st.filter, ClipboardFilter::Images);
        st.on_key(VK_TAB.0, false, true);
        assert_eq!(st.filter, ClipboardFilter::Text);
        st.on_key(VK_TAB.0, false, true);
        assert_eq!(st.filter, ClipboardFilter::All);
        st.on_key(VK_TAB.0, false, true);
        assert_eq!(st.filter, ClipboardFilter::Pinned);
    }

    #[test]
    fn keyboard_navigation_and_scroll_clamp_correctly() {
        let store = sample_store();
        let mut st = ClipboardState::new(CLIPBOARD_W as f32);
        let filtered = store.filtered_items(st.filter, &st.query);
        st.sync_layout(&filtered, true);

        // Up from 0 wraps to last item and scrolls down
        st.on_key(VK_UP.0, false, false);
        assert_eq!(st.selected, 9);
        assert!(st.scroll_offset > 0.0);
        assert!(st.scroll_offset <= st.max_scroll(10));

        // Down from last wraps to 0 and scrolls back to top
        st.on_key(VK_DOWN.0, false, false);
        assert_eq!(st.selected, 0);
        assert_eq!(st.scroll_offset, 0.0);

        // Wheel clamps within [0, max_scroll]
        assert!(st.on_wheel(-1200));
        assert_eq!(st.scroll_offset, st.max_scroll(10));
        assert!(st.on_wheel(1200));
        assert_eq!(st.scroll_offset, 0.0);
    }

    #[test]
    fn enter_and_ctrl_enter_emit_paste_or_copy() {
        let store = sample_store();
        let mut st = ClipboardState::new(CLIPBOARD_W as f32);
        let filtered = store.filtered_items(st.filter, &st.query);
        st.sync_layout(&filtered, true);
        let expected_id = filtered[0].id;

        assert_eq!(
            st.on_key(VK_RETURN.0, false, false).1,
            Some(ClipboardAction::PasteItem(expected_id))
        );
        assert_eq!(
            st.on_key(VK_RETURN.0, true, false).1,
            Some(ClipboardAction::CopyItem(expected_id))
        );
    }

    #[test]
    fn hit_testing_covers_pin_delete_clear_and_row_click() {
        let store = sample_store();
        let mut st = ClipboardState::new(CLIPBOARD_W as f32);
        let filtered = store.filtered_items(st.filter, &st.query);
        st.sync_layout(&filtered, true);
        let first_id = filtered[0].id;

        let clear_cx = (st.clear_rect.left + st.clear_rect.right) * 0.5;
        let clear_cy = (st.clear_rect.top + st.clear_rect.bottom) * 0.5;
        assert_eq!(
            st.on_click(clear_cx, clear_cy).1,
            Some(ClipboardAction::ClearUnpinned)
        );

        let pin_cx = (st.pin_rects[0].left + st.pin_rects[0].right) * 0.5;
        let pin_cy = (st.pin_rects[0].top + st.pin_rects[0].bottom) * 0.5;
        assert_eq!(
            st.on_click(pin_cx, pin_cy).1,
            Some(ClipboardAction::TogglePin(first_id))
        );

        let del_cx = (st.delete_rects[0].left + st.delete_rects[0].right) * 0.5;
        let del_cy = (st.delete_rects[0].top + st.delete_rects[0].bottom) * 0.5;
        assert_eq!(
            st.on_click(del_cx, del_cy).1,
            Some(ClipboardAction::RemoveItem(first_id))
        );

        let row_cx = st.row_rects[0].left + 20.0;
        let row_cy = (st.row_rects[0].top + st.row_rects[0].bottom) * 0.5;
        assert_eq!(
            st.on_click(row_cx, row_cy).1,
            Some(ClipboardAction::PasteItem(first_id))
        );
    }

    #[test]
    fn ctrl_backspace_deletes_word_and_control_chars_are_ignored_in_on_char() {
        let mut st = ClipboardState::new(CLIPBOARD_W as f32);
        for c in "hello world".chars() {
            assert!(st.on_char(c));
        }
        assert!(!st.on_char('\x08'));
        assert!(!st.on_char('\x7f'));
        assert_eq!(st.query, "hello world");

        st.on_key(VK_BACK.0, true, false);
        assert_eq!(st.query, "hello ");
        st.on_key(VK_BACK.0, true, false);
        assert_eq!(st.query, "");
    }

    #[test]
    fn wheel_scrolling_keeps_selection_inside_visible_viewport() {
        let store = sample_store();
        let mut st = ClipboardState::new(CLIPBOARD_W as f32);
        let filtered = store.filtered_items(st.filter, &st.query);
        st.sync_layout(&filtered, true);
        let count = filtered.len();

        let assert_selected_visible = |state: &ClipboardState| {
            let (first, last) = state.visible_row_range(count).expect("non-empty range");
            assert!(
                (first..=last).contains(&state.selected),
                "selected {} outside visible range {}..={} at scroll {}",
                state.selected,
                first,
                last,
                state.scroll_offset
            );
            let item_top = LIST_PAD_Y + state.selected as f32 * ROW_STRIDE;
            let item_bottom = item_top + ROW_H;
            assert!(
                item_top >= state.scroll_offset - 1e-3
                    && item_bottom <= state.scroll_offset + LIST_H + 1e-3,
                "selected {} [{item_top}, {item_bottom}] clipped outside viewport [{}, {}]",
                state.selected,
                state.scroll_offset,
                state.scroll_offset + LIST_H
            );
        };

        assert_eq!(st.selected, 0);
        // Scroll down incrementally until bottom
        while st.on_wheel(-120) {
            assert_selected_visible(&st);
        }
        assert_eq!(st.scroll_offset, st.max_scroll(count));
        assert!(st.selected > 0);
        assert_selected_visible(&st);

        // Pressing Enter after wheel-scrolling pastes the visible selected row, never offscreen row 0
        let expected_id = filtered[st.selected].id;
        assert_ne!(expected_id, filtered[0].id);
        assert_eq!(
            st.on_key(VK_RETURN.0, false, false),
            (false, Some(ClipboardAction::PasteItem(expected_id)))
        );

        // Select the very last row, then scroll back up to top
        assert_eq!(st.on_key(VK_END.0, false, false), (true, None));
        assert_eq!(st.selected, count - 1);
        while st.on_wheel(120) {
            assert_selected_visible(&st);
        }
        assert_eq!(st.scroll_offset, 0.0);
        assert!(st.selected < count - 1);
        assert_selected_visible(&st);
    }

    #[test]
    fn home_and_end_scroll_into_view_when_selected_already_at_boundary() {
        let store = sample_store();
        let mut st = ClipboardState::new(CLIPBOARD_W as f32);
        let filtered = store.filtered_items(st.filter, &st.query);
        st.sync_layout(&filtered, true);
        let count = filtered.len();
        let max_s = st.max_scroll(count);
        assert!(max_s > 0.0);

        // Selected is already 0, but scroll_offset is displaced away from top
        st.selected = 0;
        st.scroll_offset = max_s;
        let (dirty, action) = st.on_key(VK_HOME.0, false, false);
        assert!(dirty);
        assert_eq!(action, None);
        assert_eq!(st.selected, 0);
        assert_eq!(st.scroll_offset, 0.0);

        // Repeating Home when already selected=0 and scrolled to top is a no-op
        assert_eq!(st.on_key(VK_HOME.0, false, false), (false, None));

        // Selected is already last, but scroll_offset is displaced to top
        st.selected = count - 1;
        st.scroll_offset = 0.0;
        let (dirty, action) = st.on_key(VK_END.0, false, false);
        assert!(dirty);
        assert_eq!(action, None);
        assert_eq!(st.selected, count - 1);
        assert_eq!(st.scroll_offset, max_s);

        // Repeating End when already selected=last and scrolled to bottom is a no-op
        assert_eq!(st.on_key(VK_END.0, false, false), (false, None));

        // Single-item list: Up/Down report dirty=false when neither selection nor scroll changes
        let mut single_store = ShelfStore::new();
        single_store.push_text("Only entry");
        let single_filtered = single_store.filtered_items(st.filter, &st.query);
        st.sync_layout(&single_filtered, true);
        assert_eq!(st.on_key(VK_UP.0, false, false), (false, None));
        assert_eq!(st.on_key(VK_DOWN.0, false, false), (false, None));
    }
}
