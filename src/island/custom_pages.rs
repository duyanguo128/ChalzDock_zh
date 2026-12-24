//! 汉化版自定义灵动岛页：备忘录与自选股（由 v1.5.2 汉化分支移植）。
//! 作为 `impl DynamicIslandView` 的扩展块，复用 1.9.2 的绘图层与命中盒体系。
use super::*;
use crate::sys::{memo::{Memo, MemoStore, RepeatMode}, stock::*};

const STOCK_EXPANDED_H: f32 = 430.0;
const STOCK_ROW_H: f32 = 34.0;
const STOCK_VISIBLE_ROWS: usize = 9;
const AI_DROPDOWN_VISIBLE: usize = 5;
const KLINE_ZOOM_MIN: usize = 15;
const KLINE_ZOOM_MAX: usize = 240;

fn format_local_hms() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
}

fn stock_change_is_up(change_pct: f32) -> bool {
    change_pct >= 0.0
}

pub fn toggle_memo_selection(selected: &mut Vec<u64>, id: u64) -> bool {
    if let Some(pos) = selected.iter().position(|&x| x == id) {
        selected.remove(pos);
        false
    } else {
        selected.push(id);
        true
    }
}

pub(super) fn prune_memo_selection(selected: &mut Vec<u64>, memos: &[Memo]) {
    selected.retain(|id| memos.iter().any(|m| m.id == *id));
}

fn push_memo_row_hits(
    hits: &mut Vec<HitBox>,
    card_r: D2D_RECT_F,
    vp_r: D2D_RECT_F,
    id: u64,
) -> (D2D_RECT_F, D2D_RECT_F) {
    let check_r = rect_f(card_r.left + 6.0, card_r.top + 7.0, 28.0, 28.0);
    let del_r = rect_f(card_r.right - 28.0, card_r.top + 10.0, 20.0, 20.0);
    let open_r = rect_f(
        card_r.left + 34.0,
        card_r.top,
        ((card_r.right - card_r.left) - 64.0).max(24.0),
        card_r.bottom - card_r.top,
    );
    if let Some(r) = clip_hit_rect(open_r, vp_r) {
        hits.push(HitBox { rect: r, target: HitTarget::External(IslandAction::OpenMemoDetail(id)) });
    }
    if let Some(r) = clip_hit_rect(check_r, vp_r) {
        hits.push(HitBox { rect: r, target: HitTarget::External(IslandAction::StockSelectMemo(id)) });
    }
    if let Some(r) = clip_hit_rect(del_r, vp_r) {
        hits.push(HitBox { rect: r, target: HitTarget::External(IslandAction::StockDeleteMemo(id)) });
    }
    (check_r, del_r)
}

pub fn upper_tab_slot_rect(x0: f32, y0: f32, w: f32, idx: usize, count: usize) -> D2D_RECT_F {
    let n = count.max(1);
    let sw = (w - 16.0) / n as f32;
    rect_f(x0 + 8.0 + idx as f32 * sw, y0, sw, 30.0)
}

fn display_account_label(label: &str) -> String {
    if label.eq_ignore_ascii_case("Acc 1") {
        tr!("Account 1").to_string()
    } else if label.eq_ignore_ascii_case("Acc 2") {
        tr!("Account 2").to_string()
    } else if label.eq_ignore_ascii_case("Acc 3") {
        tr!("Account 3").to_string()
    } else {
        label.to_string()
    }
}

fn ai_chip_visible_count(inner_w: f32) -> usize {
    ((inner_w + 6.0) / (128.0 + 6.0)).floor().max(1.0) as usize
}
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

#[derive(Debug, Clone)]
pub(super) struct CustomModalState {
    pub kind: CustomModalKind,
    pub primary: String,
    pub high: String,
    pub low: String,
    pub pct_up: String,
    pub pct_down: String,
    pub global_pct: bool,
    pub kline_period: KlinePeriod,
    pub provider_idx: usize,
    pub provider_scroll: usize,
    pub dropdown_open: bool,
    pub show_all_providers: bool,
    pub chat_base_url: String,
    pub chat_api_key: String,
    pub chat_model: String,
    pub chat_show_config: bool,
    pub focus: CustomModalField,
    pub caret_epoch: Instant,
    pub caret_on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CustomModalKind {
    AiService,
    StockAdd,
    StockAlert,
    StockDetail,
    AiChat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CustomModalField {
    Primary,
    High,
    Low,
    PctUp,
    PctDown,
    ChatBaseUrl,
    ChatApiKey,
    ChatModel,
    ChatInput,
}

impl DynamicIslandView {
    pub fn draw_expanded_memos(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        _h: f32,
        alpha: f32,
        _update_status: &UpdateStatus,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;

        // Reload memos from disk so edits made in the calendar popup show up here.
        // Throttled to avoid a disk read every frame; `poll_memo_reminders` also refreshes.
        if self.memo_reload_epoch.elapsed() >= Duration::from_millis(500) {
            self.memo_store = MemoStore::load_default();
            self.memo_reload_epoch = Instant::now();
        }
        prune_memo_selection(&mut self.memo_selected, self.memo_store.memos());
        let selected_count = self.memo_selected.len();

        // Header: "Memos" + count pill on the left; selection trash + "Calendar" on the right.
        self.surface.draw_text(
            tr!("Memos"),
            &self.fmt_title_lg,
            rect_f(x0 + pad, content_y + 2.0, 108.0, 24.0),
            (0.96, 0.97, 0.99, a),
        );
        let total = self.memo_store.memos().len();
        if total > 0 {
            let count_r = rect_f(x0 + pad + 92.0, content_y + 4.0, 34.0, 20.0);
            self.draw_glass_plate(count_r, 10.0, a, 0.24);
            self.surface.draw_text(
                &format!("{total}"),
                &self.fmt_tiny_center,
                count_r,
                (0.90, 0.92, 0.96, 0.94 * a),
            );
        }

        // Right-aligned "Calendar" pill button — opens the calendar popup to add a memo.
        let cal_w = 74.0f32;
        let cal_r = rect_f(x0 + w - pad - cal_w, content_y + 1.0, cal_w, 26.0);
        let cal_hov = self
            .mouse_pos
            .is_some_and(|(mx, my)| point_in_rect(mx, my, cal_r));
        self.surface.draw_glass_button_capsule(
            cfg,
            cal_r,
            13.0,
            GlassButtonStyle::DarkGlass,
            if cal_hov { 1.0 } else { 0.0 },
            0.0,
            a,
        );
        self.surface.draw_text(
            tr!("Calendar"),
            &self.fmt_tiny_center,
            cal_r,
            (0.94, 0.96, 1.0, if cal_hov { 1.0 } else { 0.92 } * a),
        );
        self.hits.push(HitBox {
            rect: cal_r,
            target: HitTarget::External(IslandAction::OpenCalendar),
        });

        // Trash button appears at the top as soon as one or more memos are
        // ticked with the leading circle; tapping it deletes every selected memo.
        if selected_count > 0 {
            let sel_w = 54.0f32;
            let sel_r = rect_f(
                x0 + w - pad - cal_w - 6.0 - sel_w,
                content_y + 1.0,
                sel_w,
                26.0,
            );
            let sel_hov = self
                .mouse_pos
                .is_some_and(|(mx, my)| point_in_rect(mx, my, sel_r));
            self.surface.draw_glass_button_capsule(
                cfg,
                sel_r,
                13.0,
                GlassButtonStyle::DarkGlass,
                if sel_hov { 1.0 } else { 0.0 },
                0.0,
                a,
            );
            self.surface.fill_rounded_rect(
                sel_r,
                13.0,
                (
                    0.96,
                    0.36,
                    0.40,
                    if sel_hov { 0.50 } else { 0.34 } * a,
                ),
            );
            self.draw_trash_icon(
                sel_r.left + 16.0,
                (sel_r.top + sel_r.bottom) * 0.5,
                (1.0, 0.94, 0.95, a),
            );
            self.surface.draw_text(
                &format!("{selected_count}"),
                &self.fmt_tiny_center,
                rect_f(sel_r.left + 26.0, sel_r.top + 5.0, 22.0, 16.0),
                (1.0, 0.96, 0.97, a),
            );
            self.hits.push(HitBox {
                rect: sel_r,
                target: HitTarget::CustomDeleteSelectedMemos,
            });
        }

        // Hint line
        self.surface.draw_text(
            tr!("Circle selects · Tap a memo for details"),
            &self.fmt_tiny,
            rect_f(x0 + pad, content_y + 28.0, w - pad * 2.0, 16.0),
            (0.68, 0.72, 0.80, 0.88 * a),
        );

        let list_top = content_y + 48.0;
        let vp_h = 232.0f32;
        let vp_r = rect_f(x0 + pad, list_top, w - pad * 2.0, vp_h);
        let row_h = 44.0f32;
        let mut memos: Vec<Memo> = self.memo_store.memos().to_vec();
        // Pending first, then most recent date first.
        memos.sort_by(|x, y| {
            x.done
                .cmp(&y.done)
                .then_with(|| y.created_unix.cmp(&x.created_unix))
        });
        let max_scroll = (memos.len() as f32 * row_h - vp_h).max(0.0);
        self.memo_max_scroll = max_scroll;
        let scroll_y = self.memo_scroll_spring.value.min(max_scroll);

        let vp_clip = self.surface.push_rounded_clip(vp_r, 12.0);
        if memos.is_empty() {
            self.surface.draw_text(
                tr!("No memos yet"),
                &self.fmt_sub,
                rect_f(vp_r.left, vp_r.top + 70.0, vp_r.right - vp_r.left, 24.0),
                (0.86, 0.90, 0.96, 0.88 * a),
            );
        } else {
            for (idx, memo) in memos.iter().enumerate() {
                let ry = vp_r.top + idx as f32 * row_h - scroll_y;
                if ry + row_h < vp_r.top || ry > vp_r.bottom {
                    continue;
                }
                let card_r = rect_f(vp_r.left + 2.0, ry + 2.0, vp_r.right - vp_r.left - 4.0, row_h - 4.0);
                let hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, card_r));
                let is_sel = self.memo_selected.contains(&memo.id);
                self.draw_glass_plate(
                    card_r,
                    10.0,
                    a,
                    if is_sel { 0.34 } else if hov { 0.30 } else { 0.20 },
                );
                if is_sel {
                    self.surface
                        .stroke_rounded_rect(card_r, 10.0, 1.2, (0.50, 0.80, 1.0, 0.88 * a));
                }

                // Row hit boxes: circle = multi-select, X = delete, body = detail.
                let (check_r, del_r) = push_memo_row_hits(&mut self.hits, card_r, vp_r, memo.id);

                // Leading multi-select circle (ticks independent of done state).
                let cx = (check_r.left + check_r.right) * 0.5;
                let cy = (check_r.top + check_r.bottom) * 0.5;
                let check_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, check_r));
                self.surface.fill_ellipse(
                    cx,
                    cy,
                    9.0,
                    9.0,
                    if is_sel {
                        (0.36, 0.66, 1.0, 0.95 * a)
                    } else if check_hov {
                        (1.0, 1.0, 1.0, 0.28 * a)
                    } else {
                        (0.04, 0.045, 0.06, 0.36 * a)
                    },
                );
                self.surface.stroke_ellipse(
                    cx,
                    cy,
                    8.5,
                    8.5,
                    1.1,
                    if is_sel {
                        (0.72, 0.88, 1.0, 0.98 * a)
                    } else {
                        (1.0, 1.0, 1.0, 0.30 * a)
                    },
                );
                if is_sel {
                    self.surface.draw_line(cx - 3.5, cy, cx - 0.7, cy + 3.2, 1.7, (1.0, 1.0, 1.0, 0.98 * a));
                    self.surface.draw_line(cx - 0.7, cy + 3.2, cx + 4.0, cy - 3.2, 1.7, (1.0, 1.0, 1.0, 0.98 * a));
                }

                // Date + time caption
                let date_lbl = format!("{:02}/{:02}{}", memo.month, memo.day,
                    if memo.has_reminder() { format!(" · {}", memo.time_label()) } else { String::new() });
                let text_col = if memo.done {
                    (0.62, 0.66, 0.72, 0.70 * a)
                } else {
                    (0.96, 0.97, 1.0, 0.98 * a)
                };
                self.surface.draw_text(
                    &memo.text,
                    &self.fmt_title,
                    rect_f(card_r.left + 39.0, card_r.top + 5.0, card_r.right - card_r.left - 74.0, 19.0),
                    text_col,
                );
                let meta_col = if memo.done {
                    (0.55, 0.88, 0.72, 0.94 * a)
                } else if memo.repeat == RepeatMode::Daily {
                    (0.72, 0.88, 0.98, 0.92 * a)
                } else {
                    (0.66, 0.70, 0.78, 0.88 * a)
                };
                let mut meta = date_lbl;
                if memo.repeat == RepeatMode::Daily {
                    meta.push_str(" · ");
                    meta.push_str(tr!("Daily"));
                }
                if memo.done {
                    meta.push_str(" · ");
                    meta.push_str(tr!("Done"));
                }
                self.surface.draw_text(
                    &meta,
                    &self.fmt_tiny,
                    rect_f(card_r.left + 39.0, card_r.top + 24.0, card_r.right - card_r.left - 74.0, 14.0),
                    meta_col,
                );

                // Delete X (per-row quick delete)
                let del_hov = self
                    .mouse_pos
                    .is_some_and(|(mx, my)| point_in_rect(mx, my, del_r));
                if hov || is_sel {
                    let dcx = (del_r.left + del_r.right) * 0.5;
                    let dcy = (del_r.top + del_r.bottom) * 0.5;
                    self.surface.fill_ellipse(dcx, dcy, 9.0, 9.0,
                        if del_hov { (0.96, 0.36, 0.40, 0.32 * a) } else { (1.0, 1.0, 1.0, 0.12 * a) });
                    let xc = if del_hov { (1.0, 0.74, 0.76, 0.98 * a) } else { (0.86, 0.89, 0.94, 0.92 * a) };
                    self.surface.draw_line(dcx - 3.0, dcy - 3.0, dcx + 3.0, dcy + 3.0, 1.4, xc);
                    self.surface.draw_line(dcx + 3.0, dcy - 3.0, dcx - 3.0, dcy + 3.0, 1.4, xc);
                }
            }
        }

        if max_scroll > 1.0 {
            self.draw_scrollbar_thumb(vp_r, scroll_y, max_scroll, vp_h, a);
        }
        if vp_clip {
            self.surface.pop_rounded_clip();
        }
    }

    pub fn draw_expanded_stock(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let inner_w = w - pad * 2.0;

        // 顶部标题 + 添加/刷新按钮
        let title = tr!("Watchlist");
        self.surface.draw_text(
            title,
            &self.fmt_title,
            rect_f(x0 + pad, content_y + 4.0, 140.0, 22.0),
            (0.97, 0.98, 1.0, a),
        );
        // 时间放大一号、奶白色，整体左移，与数据源标识之间留约两个空格间距
        self.surface.draw_text(
            &format_local_hms(),
            &self.fmt_stock_clock,
            rect_f(x0 + w - pad - 239.0, content_y + 4.0, 94.0, 20.0),
            (0.98, 0.96, 0.90, a),
        );
        let src_tag = if self.stock_source == "tencent" { "Tencent" } else { "EastMoney" };
        self.surface.draw_text(
            src_tag,
            &self.fmt_tiny_right,
            rect_f(x0 + w - pad - 156.0, content_y + 8.0, 76.0, 14.0),
            (0.62, 0.66, 0.72, a),
        );

        let add_r = rect_f(x0 + w - pad - 54.0, content_y + 2.0, 24.0, 24.0);
        let refresh_r = rect_f(x0 + w - pad - 24.0, content_y + 2.0, 24.0, 24.0);
        for (r, is_add) in [(add_r, true), (refresh_r, false)] {
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            self.surface.draw_glass_button_capsule(
                cfg, r, 12.0, GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 }, 0.0, a,
            );
            let cx = r.left + 12.0;
            let cy = r.top + 12.0;
            let col = (0.90, 0.92, 0.97, a);
            if is_add {
                self.surface.draw_line(cx - 4.0, cy, cx + 4.0, cy, 1.5, col);
                self.surface.draw_line(cx, cy - 4.0, cx, cy + 4.0, 1.5, col);
            } else {
                self.draw_refresh_icon(cx, cy, 4.6, col);
            }
        }
        self.hits.push(HitBox {
            rect: add_r,
            target: HitTarget::External(IslandAction::StockAddDialog),
        });
        self.hits.push(HitBox {
            rect: refresh_r,
            target: HitTarget::External(IslandAction::StockRefresh),
        });

        // 列表底板
        let list_top = content_y + 34.0;
        let list_h = STOCK_EXPANDED_H - CONTENT_TOP_OFFSET - 62.0;
        let plate = rect_f(x0 + pad, list_top, inner_w, list_h);
        self.draw_glass_plate(plate, 14.0, a, 0.20);

        self.stock_row_rects.clear();
        let watchlist = self.stock_watchlist.clone();
        if watchlist.is_empty() {
            let msg = tr!("No watchlist stocks yet");
            let hint = tr!("Right-click or tap + to add a stock");
            self.surface.draw_text(
                msg,
                &self.fmt_sub,
                rect_f(plate.left + 16.0, plate.top + 22.0, inner_w - 32.0, 20.0),
                (0.80, 0.84, 0.90, a),
            );
            self.surface.draw_text(
                hint,
                &self.fmt_tiny,
                rect_f(plate.left + 16.0, plate.top + 48.0, inner_w - 32.0, 16.0),
                (0.60, 0.64, 0.70, a),
            );
            return;
        }

        // 六列自适应铺满整行：名称 | 代码 | 价格 | 涨跌% | 涨跌额 | 换手
        // 按可用宽度分配列宽并加大字号，消除右侧空白。
        let usable_w = (inner_w - 48.0).max(280.0);
        let weights = [0.24_f32, 0.14, 0.16, 0.17, 0.16, 0.13];
        let mut offsets = [0.0_f32; 6];
        let mut col_w = [0.0_f32; 6];
        let mut acc = 0.0;
        for i in 0..6 {
            offsets[i] = acc;
            col_w[i] = usable_w * weights[i];
            acc += col_w[i];
        }
        let col_x = |l: f32, i: usize| -> f32 { l + 8.0 + offsets[i] };
        let hdr_y = plate.top + 3.0;
        let hdr_col = (0.60, 0.65, 0.72, 0.92 * a);
        let headers = ["名称", "代码", "价格", "涨跌%", "涨跌额", "换手"];
        for i in 0..6 {
            let fmt = if i < 2 { &self.fmt_sub } else { &self.fmt_sub_right };
            self.surface.draw_text(
                headers[i],
                fmt,
                rect_f(col_x(plate.left + 6.0, i), hdr_y, col_w[i], 18.0),
                hdr_col,
            );
        }
        self.surface.draw_line(
            plate.left + 10.0,
            hdr_y + 16.0,
            plate.right - 10.0,
            hdr_y + 16.0,
            0.7,
            (1.0, 1.0, 1.0, 0.08 * a),
        );

        let rows_top = plate.top + 22.0;
        let max_rows = ((plate.bottom - rows_top - 2.0) / STOCK_ROW_H).floor() as usize;
        let visible = max_rows.min(STOCK_VISIBLE_ROWS).max(1);
        let max_scroll = watchlist.len().saturating_sub(visible);
        if self.stock_scroll > max_scroll {
            self.stock_scroll = max_scroll;
        }
        let shown = watchlist.len().min(visible);
        let dim = (0.58, 0.62, 0.68, a);
        let amber = (0.98, 0.74, 0.30, a);
        for i in 0..shown {
            let stock = &watchlist[self.stock_scroll + i];
            let ry = rows_top + i as f32 * STOCK_ROW_H;
            let row_r = rect_f(plate.left + 6.0, ry, plate.right - plate.left - 12.0, STOCK_ROW_H - 3.0);
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, row_r));
            if hov {
                self.surface.fill_rounded_rect(row_r, 8.0, (1.0, 1.0, 1.0, 0.07 * a));
            }

            let quote = self.stock_quotes.get(&stock.code);
            let name = quote.map(|q| q.name.as_str()).filter(|s| !s.is_empty()).unwrap_or(stock.display_name());
            let (up, col) = quote.map(|q| {
                let u = stock_change_is_up(q.change_pct);
                (u, if u { (0.94, 0.32, 0.30, a) } else { (0.20, 0.78, 0.42, a) })
            }).unwrap_or((true, dim));

            if stock.has_any_alert() {
                self.surface.fill_ellipse(row_r.left + 3.0, row_r.top + 15.0, 2.4, 2.4, amber);
            }

            // 1 名称（放大字号）
            self.surface.draw_text(
                name,
                &self.fmt_stock_name,
                rect_f(col_x(row_r.left, 0), row_r.top + 4.0, col_w[0], 22.0),
                (0.97, 0.98, 1.0, a),
            );
            // 2 代码
            self.surface.draw_text(
                &stock.code,
                &self.fmt_sub,
                rect_f(col_x(row_r.left, 1), row_r.top + 7.0, col_w[1], 18.0),
                dim,
            );
            if let Some(q) = quote {
                // 3 价格
                self.surface.draw_text(
                    &format!("{:.2}", q.price),
                    &self.fmt_stock_val,
                    rect_f(col_x(row_r.left, 2), row_r.top + 4.0, col_w[2], 22.0),
                    (0.98, 0.99, 1.0, a),
                );
                // 4 涨跌%
                let pct = format!("{}{:.2}%", if up { "+" } else { "" }, q.change_pct);
                self.surface.draw_text(
                    &pct,
                    &self.fmt_stock_val,
                    rect_f(col_x(row_r.left, 3), row_r.top + 4.0, col_w[3], 22.0),
                    col,
                );
                // 5 涨跌额
                let chg = format!("{}{:.2}", if up { "+" } else { "" }, q.change);
                self.surface.draw_text(
                    &chg,
                    &self.fmt_sub_right,
                    rect_f(col_x(row_r.left, 4), row_r.top + 7.0, col_w[4], 18.0),
                    col,
                );
                // 6 换手
                self.surface.draw_text(
                    &format!("{:.2}%", q.turnover),
                    &self.fmt_sub_right,
                    rect_f(col_x(row_r.left, 5), row_r.top + 7.0, col_w[5], 18.0),
                    (0.72, 0.76, 0.82, a),
                );
            } else {
                self.surface.draw_text(
                    "—",
                    &self.fmt_sub_right,
                    rect_f(col_x(row_r.left, 2), row_r.top + 7.0, 150.0, 18.0),
                    dim,
                );
            }

            // 命中：行体=K 线详情弹窗，X=删除
            self.stock_row_rects.push((stock.code.clone(), row_r));
            self.hits.push(HitBox {
                rect: row_r,
                target: HitTarget::External(IslandAction::StockDetailDialog(stock.code.clone())),
            });
            let del_r = rect_f(row_r.right - 24.0, row_r.top + 7.0, 18.0, 18.0);
            let dcx = del_r.left + 9.0;
            let dcy = del_r.top + 9.0;
            self.surface.fill_ellipse(dcx, dcy, 8.0, 8.0, (1.0, 1.0, 1.0, 0.08 * a));
            self.draw_close_x_icon(dcx, dcy, 2.5, (0.86, 0.88, 0.93, a));
            self.hits.push(HitBox {
                rect: del_r,
                target: HitTarget::External(IslandAction::StockRemove(stock.code.clone())),
            });
        }
        let up_count = watchlist
            .iter()
            .filter(|s| self.stock_quotes.get(&s.code).is_some_and(|q| stock_change_is_up(q.change_pct)))
            .count();
        let down_count = watchlist
            .iter()
            .filter(|s| self.stock_quotes.get(&s.code).is_some_and(|q| !stock_change_is_up(q.change_pct)))
            .count();
        if up_count + down_count > 0 {
            let summary = tr!("{} up · {} down")
                .replacen("{}", &up_count.to_string(), 1)
                .replacen("{}", &down_count.to_string(), 1);
            self.surface.draw_text(
                &summary,
                &self.fmt_sub_center,
                rect_f(plate.left + inner_w * 0.34, plate.bottom + 3.0, inner_w * 0.34, 16.0),
                (0.86, 0.90, 0.96, 0.92 * a),
            );
        }
        if !self.stock_updated.is_empty() {
            self.surface.draw_text(
                &tr!("Updated {}").replace("{}", &self.stock_updated),
                &self.fmt_tiny,
                rect_f(x0 + pad + 2.0, plate.bottom + 4.0, inner_w * 0.32, 14.0),
                (0.56, 0.60, 0.66, a),
            );
        }
        if max_scroll > 0 {
            self.surface.draw_text(
                &format!("{}-{} / {}", self.stock_scroll + 1, self.stock_scroll + shown, watchlist.len()),
                &self.fmt_tiny_right,
                rect_f(plate.left, plate.bottom + 4.0, plate.right - plate.left, 14.0),
                (0.62, 0.66, 0.72, a),
            );
        }
    }

    /// 内嵌配置弹窗：AI 服务 / 自选股 / 预警 / K 线详情。
    pub(super) fn draw_modal_overlay(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        expand_alpha: f32,
    ) {
        let a = expand_alpha.clamp(0.0, 1.0);
        // 暗化背景 + 拦截点击（K 线弹窗仅右上角 × 可关闭）
        self.surface.fill_rounded_rect(self.pill_rect, 18.0, (0.0, 0.0, 0.0, 0.55 * a));
        let is_detail_now = self.modal.as_ref().is_some_and(|m| {
            m.kind == CustomModalKind::StockDetail || m.kind == CustomModalKind::AiChat
        });
        self.hits.push(HitBox {
            rect: self.pill_rect,
            target: if is_detail_now {
                HitTarget::CustomBlocker
            } else {
                HitTarget::CustomModalCancel
            },
        });

        let kind = self.modal.as_ref().map(|m| m.kind);
        let is_detail = kind == Some(CustomModalKind::StockDetail);
        let is_ai = kind == Some(CustomModalKind::AiService);
        let is_alert = kind == Some(CustomModalKind::StockAlert);
        let is_chat = kind == Some(CustomModalKind::AiChat);
        let mw = if is_chat {
            (w - 44.0).min(600.0).max(200.0)
        } else {
            (w - if is_detail { 16.0 } else { 44.0 }).max(200.0)
        };
        let mh = if is_chat {
            398.0
        } else if is_detail {
            372.0
        } else if is_alert {
            364.0
        } else if is_ai {
            320.0
        } else {
            218.0
        };
        let mx = x0 + (w - mw) * 0.5;
        let my = (y0 + (h - mh) * 0.5).max(y0 + CONTENT_TOP_OFFSET + 6.0);
        let card = rect_f(mx, my, mw, mh);
        self.modal_card_rect = Some(card);
        // 卡片本身使用不透明底色，避免下拉框与底层内容透出
        self.surface.fill_rounded_rect(card, 18.0, (0.12, 0.13, 0.17, a));
        self.surface.stroke_rounded_rect(card, 18.0, 1.0, (1.0, 1.0, 1.0, 0.18 * a));

        let pad = 16.0;
        let ix = card.left + pad;
        let iw = card.right - card.left - pad * 2.0;
        let ms = self.modal.clone();
        let Some(ms) = ms else { return };

        let (title, subtitle): (String, String) = match ms.kind {
            CustomModalKind::AiService => (tr!("Add AI service").to_string(), tr!("Choose a provider and paste its API key").to_string()),
            CustomModalKind::StockAdd => (tr!("Add watchlist stocks").to_string(), tr!("Comma-separated codes, Chinese names or pinyin initials").to_string()),
            CustomModalKind::StockAlert => (tr!("Price alert").to_string(), tr!("Price limits + gain/loss % limits").to_string()),
            CustomModalKind::StockDetail => {
                let q = self.stock_quotes.get(&ms.primary);
                let name = q.map(|v| v.name.as_str()).filter(|s| !s.is_empty()).unwrap_or(ms.primary.as_str());
                let sub = if let Some(q) = q {
                    format!(
                        "{}  {:.2}  {:+.2}%  {:+.2}",
                        ms.primary, q.price, q.change_pct, q.change
                    )
                } else {
                    ms.primary.clone()
                };
                (format!("{} · {}", name, tr!("Stock detail")), sub)
            }
            CustomModalKind::AiChat => (
                tr!("AI Chat").to_string(),
                tr!("OpenAI-compatible model · DeepSeek / Doubao / Qwen / Kimi").to_string(),
            ),
        };
        let detail_pos = if ms.kind == CustomModalKind::StockDetail {
            self.stock_watchlist.iter().position(|s| s.code == ms.primary)
        } else {
            None
        };
        let show_nav = ms.kind == CustomModalKind::StockDetail && self.stock_watchlist.len() > 1;
        let head_x = if show_nav { ix + 48.0 } else { ix };
        let head_w = iw - (head_x - ix) - if is_chat { 84.0 } else { 30.0 };
        self.surface.draw_text(&title, &self.fmt_title, rect_f(head_x, card.top + 12.0, head_w, 20.0), (0.98, 0.99, 1.0, a));
        self.surface.draw_text(&subtitle, &self.fmt_tiny, rect_f(head_x, card.top + 34.0, iw - (head_x - ix), 14.0), (0.64, 0.68, 0.74, a));

        if show_nav {
            for (is_prev, nx) in [(true, ix), (false, ix + 24.0)] {
                let r = rect_f(nx, card.top + 12.0, 20.0, 22.0);
                let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, r));
                self.surface.draw_glass_button_capsule(
                    cfg, r, 7.0, GlassButtonStyle::DarkGlass,
                    if hov { 0.6 } else { 0.0 }, 0.0, a,
                );
                self.surface.draw_text(
                    if is_prev { "‹" } else { "›" },
                    &self.fmt_center, r, (0.90, 0.92, 0.97, a),
                );
                self.hits.push(HitBox {
                    rect: r,
                    target: if is_prev {
                        HitTarget::CustomModalKlinePrevStock
                    } else {
                        HitTarget::CustomModalKlineNextStock
                    },
                });
            }
            if let Some(p) = detail_pos {
                self.surface.draw_text(
                    &format!("{}/{}", p + 1, self.stock_watchlist.len()),
                    &self.fmt_tiny_right,
                    rect_f(card.right - 78.0, card.top + 38.0, 40.0, 13.0),
                    (0.58, 0.62, 0.70, a),
                );
            }
        }

        if ms.kind == CustomModalKind::AiChat {
            for (rx, label, target) in [
                (card.right - 82.0, "⚙", HitTarget::CustomModalChatConfigToggle),
                (card.right - 58.0, "↺", HitTarget::CustomModalChatClear),
            ] {
                let r = rect_f(rx, card.top + 12.0, 22.0, 22.0);
                let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, r));
                self.surface.fill_rounded_rect(r, 7.0, (1.0, 1.0, 1.0, if hov { 0.16 } else { 0.08 } * a));
                self.surface.draw_text(label, &self.fmt_center, r, (0.90, 0.92, 0.97, a));
                self.hits.push(HitBox { rect: r, target });
            }
        }

        // 关闭 X
        let close_r = rect_f(card.right - 34.0, card.top + 12.0, 22.0, 22.0);
        let ccx = close_r.left + 11.0;
        let ccy = close_r.top + 11.0;
        self.draw_close_x_icon(ccx, ccy, 3.4, (0.86, 0.88, 0.93, a));
        self.hits.push(HitBox { rect: close_r, target: HitTarget::CustomModalCancel });

        if ms.kind == CustomModalKind::StockDetail {
            self.draw_stock_kline_modal(cfg, &ms, card, ix, iw, a);
            return;
        }
        if ms.kind == CustomModalKind::AiChat {
            self.draw_ai_chat_modal(cfg, &ms, card, ix, iw, a);
            return;
        }

        let mut fy = card.top + 56.0;
        let field_h = 32.0;

        // AI 服务商下拉框（默认仅显示已配置服务商，不透明、可滚轮滚动）
        if ms.kind == CustomModalKind::AiService {
            let providers = self.ai_provider_list();
            let n = providers.len().max(1);
            let sel_idx = ms.provider_idx % n;
            self.surface.draw_text(tr!("Provider"), &self.fmt_tiny, rect_f(ix, fy, 90.0, 13.0), (0.72, 0.76, 0.82, a));
            let filter_r = rect_f(ix + iw - 92.0, fy - 2.0, 92.0, 17.0);
            let filter_hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, filter_r));
            self.surface.draw_text(
                if ms.show_all_providers { tr!("All domestic") } else { tr!("Only configured") },
                &self.fmt_tiny_right,
                filter_r,
                if filter_hov { (0.86, 0.92, 1.0, a) } else { (0.62, 0.70, 0.82, a) },
            );
            self.hits.push(HitBox { rect: filter_r, target: HitTarget::CustomModalProviderFilterToggle });
            fy += 15.0;
            let drop_r = rect_f(ix, fy, iw, field_h);
            let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, drop_r));
            self.surface.fill_rounded_rect(drop_r, 9.0, (0.18, 0.19, 0.24, a));
            self.surface.stroke_rounded_rect(drop_r, 9.0, 0.8, (1.0, 1.0, 1.0, 0.16 * a));
            if hov {
                self.surface.fill_rounded_rect(drop_r, 9.0, (1.0, 1.0, 1.0, 0.06 * a));
            }
            let prov = providers[sel_idx];
            self.surface.draw_text(
                prov.display_name(),
                &self.fmt_sub,
                rect_f(drop_r.left + 10.0, drop_r.top, drop_r.right - drop_r.left - 30.0, field_h),
                (0.95, 0.96, 0.99, a),
            );
            self.surface.draw_line(drop_r.right - 18.0, fy + 13.0, drop_r.right - 13.0, fy + 18.0, 1.6, (0.82, 0.86, 0.92, a));
            self.surface.draw_line(drop_r.right - 13.0, fy + 18.0, drop_r.right - 8.0, fy + 13.0, 1.6, (0.82, 0.86, 0.92, a));
            self.hits.push(HitBox { rect: drop_r, target: HitTarget::CustomModalDropdownToggle });
            fy += field_h + 8.0;

            if ms.dropdown_open {
                let row_h = 26.0;
                let vis_rows = n.min(AI_DROPDOWN_VISIBLE);
                let max_scroll = n.saturating_sub(vis_rows);
                let scroll = ms.provider_scroll.min(max_scroll);
                let list_h = vis_rows as f32 * row_h + 8.0;
                let list_r = rect_f(ix, fy - 4.0, iw, list_h);
                // 纯色不透明背景
                self.surface.fill_rounded_rect(list_r, 9.0, (0.14, 0.15, 0.20, a));
                self.surface.stroke_rounded_rect(list_r, 9.0, 1.0, (1.0, 1.0, 1.0, 0.26 * a));
                for vis in 0..vis_rows {
                    let idx = scroll + vis;
                    if idx >= providers.len() {
                        break;
                    }
                    let p = providers[idx];
                    let opt_r = rect_f(
                        list_r.left + 4.0,
                        list_r.top + 4.0 + vis as f32 * row_h,
                        list_r.right - list_r.left - 8.0,
                        row_h - 2.0,
                    );
                    let sel = idx == sel_idx;
                    if sel {
                        self.surface.fill_rounded_rect(opt_r, 6.0, (0.86, 0.90, 1.0, 0.18 * a));
                    }
                    self.surface.draw_text(
                        p.display_name(),
                        &self.fmt_sub,
                        rect_f(opt_r.left + 8.0, opt_r.top, opt_r.right - opt_r.left - 16.0, opt_r.bottom - opt_r.top),
                        if sel { (1.0, 1.0, 1.0, a) } else { (0.88, 0.91, 0.96, a) },
                    );
                    self.hits.push(HitBox { rect: opt_r, target: HitTarget::CustomModalProvider(idx) });
                }
                // 滚动条
                if max_scroll > 0 {
                    let sb_x = list_r.right - 5.0;
                    let sb_top = list_r.top + 6.0;
                    let sb_h = list_h - 12.0;
                    self.surface.fill_rounded_rect(
                        rect_f(sb_x, sb_top, 2.0, sb_h),
                        1.0,
                        (1.0, 1.0, 1.0, 0.12 * a),
                    );
                    let thumb_h = sb_h * (vis_rows as f32 / providers.len().max(1) as f32);
                    let thumb_y = sb_top + (scroll as f32 / max_scroll as f32) * (sb_h - thumb_h);
                    self.surface.fill_rounded_rect(
                        rect_f(sb_x, thumb_y, 2.0, thumb_h.max(14.0)),
                        1.0,
                        (0.80, 0.85, 0.94, 0.75 * a),
                    );
                }
                fy += list_h + 8.0;
            }
            let key_label = tr!("API Key");
            self.surface.draw_text(key_label, &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
            fy += 15.0;
            self.draw_modal_input(cfg, rect_f(ix, fy, iw, field_h), &ms.primary, ms.focus == CustomModalField::Primary, ms.caret_epoch, ms.caret_on, a, true);
            self.hits.push(HitBox { rect: rect_f(ix, fy, iw, field_h), target: HitTarget::CustomModalKeyField });
            self.surface.draw_text(
                tr!("Ctrl+V to paste · Endpoint and model are built in"),
                &self.fmt_tiny,
                rect_f(ix, fy + field_h + 8.0, iw, 14.0),
                (0.58, 0.62, 0.70, a),
            );
        } else if ms.kind == CustomModalKind::StockAdd {
            self.surface.draw_text(tr!("Stock codes / names"), &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
            fy += 15.0;
            self.draw_modal_input(cfg, rect_f(ix, fy, iw, field_h), &ms.primary, ms.focus == CustomModalField::Primary, ms.caret_epoch, ms.caret_on, a, false);
            self.hits.push(HitBox { rect: rect_f(ix, fy, iw, field_h), target: HitTarget::CustomModalKeyField });
            self.surface.draw_text(
                tr!("Stock add hint"),
                &self.fmt_tiny,
                rect_f(ix, fy + field_h + 8.0, iw, 14.0),
                (0.58, 0.62, 0.70, a),
            );
        } else {
            // 预警：价格上限/下限 + 涨幅上限/跌幅下限，四行
            let fields: [(&'static str, String, CustomModalField, HitTarget); 4] = [
                (tr!("Upper limit"), ms.high.clone(), CustomModalField::High, HitTarget::CustomModalHighField),
                (tr!("Lower limit"), ms.low.clone(), CustomModalField::Low, HitTarget::CustomModalLowField),
                (tr!("Gain % limit"), ms.pct_up.clone(), CustomModalField::PctUp, HitTarget::CustomModalPctUpField),
                (tr!("Loss % limit"), ms.pct_down.clone(), CustomModalField::PctDown, HitTarget::CustomModalPctDownField),
            ];
            for (i, (label, value, field, target)) in fields.into_iter().enumerate() {
                if i > 0 {
                    fy += 2.0;
                }
                self.surface.draw_text(label, &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
                fy += 15.0;
                self.draw_modal_input(cfg, rect_f(ix, fy, iw, field_h), &value, ms.focus == field, ms.caret_epoch, ms.caret_on, a, false);
                self.hits.push(HitBox { rect: rect_f(ix, fy, iw, field_h), target });
                fy += field_h + 6.0;
            }
            // 全局复选框：勾选后涨跌幅预警同步到全部自选股
            let cb_r = rect_f(ix, fy + 2.0, 16.0, 16.0);
            let cb_hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, cb_r));
            self.surface.fill_rounded_rect(
                cb_r,
                4.0,
                if ms.global_pct { (0.92, 0.95, 1.0, 0.92 * a) } else { (1.0, 1.0, 1.0, if cb_hov { 0.18 } else { 0.08 } * a) },
            );
            self.surface.stroke_rounded_rect(cb_r, 4.0, 1.0, (1.0, 1.0, 1.0, 0.28 * a));
            if ms.global_pct {
                self.surface.draw_line(cb_r.left + 3.5, cb_r.top + 8.5, cb_r.left + 6.8, cb_r.top + 12.0, 1.7, (0.08, 0.09, 0.12, a));
                self.surface.draw_line(cb_r.left + 6.8, cb_r.top + 12.0, cb_r.left + 12.5, cb_r.top + 4.5, 1.7, (0.08, 0.09, 0.12, a));
            }
            self.surface.draw_text(
                tr!("Global gain/loss %"),
                &self.fmt_tiny,
                rect_f(cb_r.right + 8.0, fy + 2.0, iw - 26.0, 16.0),
                (0.80, 0.84, 0.90, a),
            );
            let cb_hit = rect_f(ix, fy, iw, 22.0);
            self.hits.push(HitBox { rect: cb_hit, target: HitTarget::CustomModalGlobalToggle });
        }

        // 底部按钮
        let by = card.bottom - 50.0;
        let cancel_r = rect_f(ix, by, 96.0, 34.0);
        let save_r = rect_f(card.right - pad - 110.0, by, 110.0, 34.0);
        for (r, primary, label, target) in [
            (cancel_r, false, tr!("Cancel"), HitTarget::CustomModalCancel),
            (save_r, true, if is_ai { tr!("Confirm") } else { tr!("Save") }, HitTarget::CustomModalConfirm),
        ] {
            let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, r));
            self.surface.draw_glass_button_capsule(
                cfg, r, 10.0,
                if primary { GlassButtonStyle::LightGlass } else { GlassButtonStyle::DarkGlass },
                if hov { 0.6 } else { 0.0 }, 0.0, a,
            );
            let col = if primary { (20.0/255.0, 22.0/255.0, 27.0/255.0, a) } else { (0.90, 0.92, 0.97, a) };
            self.surface.draw_text(label, &self.fmt_center, r, col);
            self.hits.push(HitBox { rect: r, target });
        }
    }

    /// 按显示宽度（半角=1，全角=2）折行，避免 Direct2D 单行裁剪丢失长回复。
    fn wrap_chat_text(text: &str, max_units: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for raw in text.split('\n') {
            let mut cur = String::new();
            let mut units = 0usize;
            for ch in raw.chars() {
                let w = if ch.is_ascii() { 1 } else { 2 };
                if units + w > max_units && !cur.is_empty() {
                    lines.push(std::mem::take(&mut cur));
                    units = 0;
                }
                cur.push(ch);
                units += w;
            }
            lines.push(cur);
        }
        lines
    }

    /// 国内 OpenAI 兼容模型聊天弹窗：配置面板 + 会话历史 + 输入发送。
    fn draw_ai_chat_modal(
        &mut self,
        cfg: &AppConfig,
        ms: &CustomModalState,
        card: D2D_RECT_F,
        ix: f32,
        iw: f32,
        a: f32,
    ) {
        let pad = 16.0;
        if ms.chat_show_config {
            let mut fy = card.top + 56.0;
            let field_h = 32.0;
            let fields: [(&str, &str, CustomModalField, HitTarget); 3] = [
                ("API Base URL", &ms.chat_base_url, CustomModalField::ChatBaseUrl, HitTarget::CustomModalChatBaseUrlField),
                ("API Key", &ms.chat_api_key, CustomModalField::ChatApiKey, HitTarget::CustomModalChatApiKeyField),
                ("Model", &ms.chat_model, CustomModalField::ChatModel, HitTarget::CustomModalChatModelField),
            ];
            for (i, (label, value, field, target)) in fields.into_iter().enumerate() {
                if i > 0 {
                    fy += 4.0;
                }
                self.surface.draw_text(label, &self.fmt_tiny, rect_f(ix, fy, iw, 13.0), (0.72, 0.76, 0.82, a));
                fy += 15.0;
                let r = rect_f(ix, fy, iw, field_h);
                self.draw_modal_input(
                    cfg, r, value, ms.focus == field, ms.caret_epoch, ms.caret_on, a,
                    field == CustomModalField::ChatApiKey,
                );
                self.hits.push(HitBox { rect: r, target });
                fy += field_h + 8.0;
            }
            self.surface.draw_text(
                "Only https:// or localhost http:// is allowed to protect your API Key.",
                &self.fmt_tiny,
                rect_f(ix, fy + 6.0, iw, 14.0),
                (0.58, 0.62, 0.70, a),
            );
            let save_r = rect_f(card.right - pad - 110.0, card.bottom - 50.0, 110.0, 34.0);
            let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, save_r));
            self.surface.draw_glass_button_capsule(
                cfg, save_r, 10.0, GlassButtonStyle::LightGlass,
                if hov { 0.6 } else { 0.0 }, 0.0, a,
            );
            self.surface.draw_text("Save", &self.fmt_center, save_r, (20.0/255.0, 22.0/255.0, 27.0/255.0, a));
            self.hits.push(HitBox { rect: save_r, target: HitTarget::CustomModalChatConfigSave });
            return;
        }

        let hist_top = card.top + 56.0;
        let hist_h = (card.bottom - 116.0 - hist_top).max(80.0);
        let hist_r = rect_f(ix, hist_top, iw, hist_h);
        self.surface.fill_rounded_rect(hist_r, 10.0, (0.08, 0.09, 0.12, a));
        self.surface.stroke_rounded_rect(hist_r, 10.0, 0.8, (1.0, 1.0, 1.0, 0.10 * a));

        let mut lines: Vec<(String, bool)> = Vec::new();
        for m in &self.ai_chat.history {
            let prefix = if m.role == "user" { "你: " } else { "AI: " };
            for (i, line) in Self::wrap_chat_text(&m.content, 86).into_iter().enumerate() {
                lines.push((if i == 0 { format!("{prefix}{line}") } else { line }, m.role == "user"));
            }
        }
        let max_lines = ((hist_h - 12.0) / 14.0).floor().max(1.0) as usize;
        let start = lines.len().saturating_sub(max_lines);
        for (i, (line, is_user)) in lines[start..].iter().enumerate() {
            let col = if *is_user { (0.80, 0.89, 1.0, a) } else { (0.94, 0.95, 0.98, a) };
            self.surface.draw_text(
                line,
                &self.fmt_tiny,
                rect_f(ix + 8.0, hist_top + 6.0 + i as f32 * 14.0, iw - 16.0, 14.0),
                col,
            );
        }
        let status_y = hist_top + hist_h + 6.0;
        let status: Option<(String, (f32, f32, f32, f32))> = if self.ai_chat.pending {
            Some(("思考中…".into(), (0.74, 0.80, 0.90, a)))
        } else if let Some(err) = &self.ai_chat.error {
            Some((err.clone(), (0.98, 0.55, 0.55, a)))
        } else if !self.ai_chat.config.is_ready() {
            Some(("未配置模型，点 ⚙ 填写接口地址、API Key 与模型名".into(), (0.98, 0.76, 0.48, a)))
        } else {
            None
        };
        if let Some((msg, col)) = status {
            self.surface.draw_text(&msg, &self.fmt_tiny, rect_f(ix, status_y, iw, 14.0), col);
        }

        let in_y = card.bottom - 52.0;
        let send_w = 72.0;
        let in_r = rect_f(ix, in_y, iw - send_w - 8.0, 34.0);
        self.draw_modal_input(
            cfg, in_r, &ms.primary, ms.focus == CustomModalField::ChatInput,
            ms.caret_epoch, ms.caret_on, a, false,
        );
        self.hits.push(HitBox { rect: in_r, target: HitTarget::CustomModalChatInputField });
        let send_r = rect_f(in_r.right + 8.0, in_y, send_w, 34.0);
        let hov = self.mouse_pos.is_some_and(|(mx, my2)| point_in_rect(mx, my2, send_r));
        self.surface.draw_glass_button_capsule(
            cfg, send_r, 10.0, GlassButtonStyle::LightGlass,
            if hov { 0.6 } else { 0.0 }, 0.0, a,
        );
        self.surface.draw_text("Send", &self.fmt_center, send_r, (20.0/255.0, 22.0/255.0, 27.0/255.0, a));
        self.hits.push(HitBox { rect: send_r, target: HitTarget::CustomModalChatSend });
    }

    /// 五档盘口宽度：按当前价格/成交量位数智能伸缩，默认紧凑，长数字自动加宽。
    fn order_book_panel_width(ob: &OrderBook) -> f32 {
        let max_price = ob
            .bids
            .iter()
            .chain(ob.asks.iter())
            .map(|l| l.price)
            .fold(0.0f32, f32::max);
        let max_vol = ob
            .bids
            .iter()
            .chain(ob.asks.iter())
            .map(|l| l.volume)
            .fold(0.0f32, f32::max);
        let price_chars = format!("{max_price:.2}").len() as f32;
        let vol_chars = format!("{}", max_vol.round() as i64).len() as f32;
        // 20px 标签 + 价格列 + 量列 + 左右留白
        (20.0 + price_chars * 6.4 + 8.0 + vol_chars * 6.4 + 8.0 + 12.0)
            .clamp(86.0, 136.0)
    }

    /// 股票详情弹窗：日/周/月/年 K 线蜡烛图 + 成交量 + 右侧五档买卖盘口。
    fn draw_stock_kline_modal(
        &mut self,
        cfg: &AppConfig,
        ms: &CustomModalState,
        card: D2D_RECT_F,
        ix: f32,
        iw: f32,
        a: f32,
    ) {
        let period = ms.kline_period;
        let key = (ms.primary.clone(), period);
        let bars_all = self.stock_kline.get(&key).cloned().unwrap_or_default();
        let zoom = self.kline_zoom.clamp(KLINE_ZOOM_MIN, KLINE_ZOOM_MAX);
        let bars = &bars_all[bars_all.len().saturating_sub(zoom)..];
        let loading = self.stock_kline_loading.as_ref() == Some(&key);
        let err = self.stock_detail_error.clone();

        let right_w = Self::order_book_panel_width(&self.stock_order_book);
        let left_w = (iw - right_w - 8.0).max(120.0);
        let right_x = ix + left_w + 8.0;

        let tab_y = card.top + 54.0;
        let tab_w = left_w / KlinePeriod::ALL.len() as f32;
        for (i, p) in KlinePeriod::ALL.iter().enumerate() {
            let r = rect_f(ix + i as f32 * tab_w, tab_y, tab_w - 4.0, 24.0);
            let active = *p == period;
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, r));
            self.surface.draw_glass_button_capsule(
                cfg,
                r,
                8.0,
                if active { GlassButtonStyle::LightGlass } else { GlassButtonStyle::DarkGlass },
                if hov && !active { 0.5 } else { 0.0 },
                0.0,
                a,
            );
            let col = if active { (20.0/255.0, 22.0/255.0, 27.0/255.0, a) } else { (0.88, 0.91, 0.96, a) };
            self.surface.draw_text(p.label(), &self.fmt_tiny_center, r, col);
            self.hits.push(HitBox {
                rect: r,
                target: HitTarget::CustomModalKlinePeriod(KlinePeriod::ALL[i % KlinePeriod::ALL.len()]),
            });
        }

        let chart_r = rect_f(ix, card.top + 84.0, left_w, card.bottom - card.top - 130.0);
        if period == KlinePeriod::Intraday {
            self.draw_intraday_modal(
                cfg, ms, card, ix, iw, chart_r, right_x, right_w, a, loading, &err,
            );
            return;
        }

        self.draw_glass_plate(chart_r, 10.0, a, 0.18);

        // 右侧五档盘口
        let ob_r = rect_f(right_x, tab_y, right_w, card.bottom - tab_y - 46.0);
        self.draw_order_book_panel(ob_r, a);

        if bars.is_empty() {
            let msg = if loading { tr!("Loading...") } else { tr!("No K-line data") };
            self.surface.draw_text(&msg, &self.fmt_center, chart_r, (0.72, 0.76, 0.82, a));
            if !loading {
                let retry_r = rect_f(chart_r.left + 40.0, chart_r.top + 40.0, 88.0, 28.0);
                self.surface.draw_glass_button_capsule(
                    cfg, retry_r, 8.0, GlassButtonStyle::DarkGlass, 0.0, 0.0, a,
                );
                self.surface.draw_text(tr!("Retry"), &self.fmt_center, retry_r, (0.90, 0.92, 0.97, a));
                self.hits.push(HitBox { rect: retry_r, target: HitTarget::CustomModalKlineRetry });
            }
            if let Some(e) = err {
                self.surface.draw_text(&e, &self.fmt_tiny, rect_f(ix, card.bottom - 40.0, iw, 14.0), (0.78, 0.62, 0.44, a));
            }
            return;
        }

        let vol_h = 34.0;
        let price_h = (chart_r.bottom - chart_r.top - vol_h - 10.0).max(40.0);
        let min_l = bars.iter().map(|b| b.low).fold(f32::INFINITY, f32::min);
        let max_h = bars.iter().map(|b| b.high).fold(f32::NEG_INFINITY, f32::max);
        let span = (max_h - min_l).max(0.01);
        let pad_p = span * 0.06;
        let lo = min_l - pad_p;
        let hi = max_h + pad_p;
        let y_of = |v: f32| -> f32 {
            chart_r.top + 6.0 + (1.0 - ((v - lo) / (hi - lo)).clamp(0.0, 1.0)) * (price_h - 10.0)
        };
        let max_vol = bars.iter().map(|b| b.volume).fold(0.0f32, f32::max).max(1.0);

        // 参考线
        for frac in [0.0, 0.5, 1.0] {
            let gy = chart_r.top + 6.0 + frac * (price_h - 10.0);
            self.surface.draw_line(chart_r.left + 4.0, gy, chart_r.right - 4.0, gy, 0.6, (1.0, 1.0, 1.0, 0.07 * a));
            let pv = hi - (hi - lo) * frac;
            self.surface.draw_text(
                &format!("{pv:.2}"),
                &self.fmt_tiny_right,
                rect_f(chart_r.left + 6.0, gy - 7.0, 58.0, 12.0),
                (0.58, 0.62, 0.68, 0.85 * a),
            );
        }

        let n = bars.len();
        let step = (chart_r.right - chart_r.left - 72.0) / n as f32;
        let body_w = (step * 0.64).clamp(1.4, 8.0);
        let x_start = chart_r.left + 66.0;
        let vol_top = chart_r.top + price_h + 4.0;
        let vol_base = chart_r.bottom - 4.0;
        for (i, b) in bars.iter().enumerate() {
            let cx = x_start + (i as f32 + 0.5) * step;
            let up = b.close >= b.open;
            let col = if up { (0.94, 0.32, 0.30, a) } else { (0.20, 0.78, 0.42, a) };
            let yh = y_of(b.high);
            let yl = y_of(b.low);
            self.surface.draw_line(cx, yh, cx, yl, 1.0, col);
            let yo = y_of(b.open);
            let yc = y_of(b.close);
            let top = yo.min(yc);
            let bh = (yc - yo).abs().max(1.2);
            self.surface.fill_rounded_rect(rect_f(cx - body_w * 0.5, top, body_w, bh), 0.8, col);
            let vh = (b.volume / max_vol) * (vol_base - vol_top - 2.0);
            self.surface.fill_rounded_rect(
                rect_f(cx - body_w * 0.5, vol_base - vh.max(1.0), body_w, vh.max(1.0)),
                0.6,
                (col.0, col.1, col.2, 0.55 * a),
            );
        }

        let last = bars.last().unwrap();
        let last_col = if last.close >= last.open {
            (0.94, 0.32, 0.30, a)
        } else {
            (0.20, 0.78, 0.42, a)
        };
        self.surface.draw_text(
            &format!("{}  开 {:.2}  高 {:.2}  低 {:.2}  收 {:.2}  {:+.2}%",
                last.date, last.open, last.high, last.low, last.close, last.change_pct),
            &self.fmt_tiny,
            rect_f(ix + 2.0, card.bottom - 40.0, left_w, 15.0),
            last_col,
        );
        self.surface.draw_text(
            &tr!("Wheel to zoom · {n} bars").replace("{n}", &n.to_string()),
            &self.fmt_tiny_right,
            rect_f(ix + 2.0, card.bottom - 22.0, iw - 4.0, 14.0),
            (0.56, 0.60, 0.66, a),
        );
        if let Some(e) = err {
            self.surface.draw_text(&e, &self.fmt_tiny_right, rect_f(right_x, card.bottom - 22.0, right_w, 14.0), (0.78, 0.62, 0.44, a));
        }
    }

    /// 右侧五档买卖盘口（K 线与分时共用）。
    fn draw_order_book_panel(&mut self, ob_r: D2D_RECT_F, a: f32) {
        let right_w = ob_r.right - ob_r.left;
        self.draw_glass_plate(ob_r, 10.0, a, 0.22);
        self.surface.draw_text(
            tr!("Order book"),
            &self.fmt_tiny_center,
            rect_f(ob_r.left, ob_r.top + 4.0, right_w, 14.0),
            (0.78, 0.82, 0.88, a),
        );
        let ob = &self.stock_order_book;
        let row_h = 23.0;
        let label_w = 20.0;
        let vol_w = (right_w - label_w - 12.0) * 0.42;
        let price_w = right_w - label_w - vol_w - 10.0;
        let vol_text = |v: f32| -> String {
            if v < 100.0 && v.fract() > 0.001 {
                format!("{v:.2}")
            } else {
                format!("{}", v.round() as i64)
            }
        };
        let mut ry = ob_r.top + 22.0;
        for i in (0..5).rev() {
            if let Some(lv) = ob.asks.get(i) {
                self.surface.draw_text(
                    &format!("{}{}", tr!("Ask"), 5 - i),
                    &self.fmt_tiny,
                    rect_f(ob_r.left + 4.0, ry, label_w, 16.0),
                    (0.78, 0.82, 0.88, a),
                );
                self.surface.draw_text(
                    &format!("{:.2}", lv.price),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.left + 4.0 + label_w, ry, price_w, 16.0),
                    (0.94, 0.34, 0.32, a),
                );
                self.surface.draw_text(
                    &vol_text(lv.volume),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.right - 4.0 - vol_w, ry, vol_w, 16.0),
                    (0.80, 0.84, 0.90, a),
                );
            }
            ry += row_h;
        }
        ry += 4.0;
        self.surface.draw_line(ob_r.left + 6.0, ry - 3.0, ob_r.right - 6.0, ry - 3.0, 0.7, (1.0, 1.0, 1.0, 0.12 * a));
        for i in 0..5 {
            if let Some(lv) = ob.bids.get(i) {
                self.surface.draw_text(
                    &format!("{}{}", tr!("Bid"), i + 1),
                    &self.fmt_tiny,
                    rect_f(ob_r.left + 4.0, ry, label_w, 16.0),
                    (0.78, 0.82, 0.88, a),
                );
                self.surface.draw_text(
                    &format!("{:.2}", lv.price),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.left + 4.0 + label_w, ry, price_w, 16.0),
                    (0.22, 0.80, 0.44, a),
                );
                self.surface.draw_text(
                    &vol_text(lv.volume),
                    &self.fmt_tiny_right,
                    rect_f(ob_r.right - 4.0 - vol_w, ry, vol_w, 16.0),
                    (0.80, 0.84, 0.90, a),
                );
            }
            ry += row_h;
        }
    }

    /// 当日实时分时走势图：价格线 + 均价线 + 昨收基准 + 每分钟成交量，随行情实时刷新。
    fn draw_intraday_modal(
        &mut self,
        cfg: &AppConfig,
        ms: &CustomModalState,
        card: D2D_RECT_F,
        ix: f32,
        iw: f32,
        chart_r: D2D_RECT_F,
        right_x: f32,
        right_w: f32,
        a: f32,
        loading: bool,
        err: &Option<String>,
    ) {
        self.draw_glass_plate(chart_r, 10.0, a, 0.18);
        let ob_r = rect_f(right_x, card.top + 54.0, right_w, card.bottom - (card.top + 54.0) - 46.0);
        self.draw_order_book_panel(ob_r, a);

        let cached = self.stock_intraday.get(&ms.primary).cloned().unwrap_or_default();
        let mut timed: Vec<(usize, IntradayPoint)> = cached
            .points
            .iter()
            .filter_map(|p| trading_minute_slot(&p.time).map(|slot| (slot, p.clone())))
            .collect();
        timed.sort_by_key(|(slot, _)| *slot);
        timed.dedup_by_key(|(slot, _)| *slot);

        if timed.is_empty() {
            let msg = if loading { tr!("Loading...") } else { tr!("No K-line data") };
            self.surface.draw_text(&msg, &self.fmt_center, chart_r, (0.72, 0.76, 0.82, a));
            if !loading {
                let retry_r = rect_f(chart_r.left + 40.0, chart_r.top + 40.0, 88.0, 28.0);
                self.surface.draw_glass_button_capsule(
                    cfg, retry_r, 8.0, GlassButtonStyle::DarkGlass, 0.0, 0.0, a,
                );
                self.surface.draw_text(tr!("Retry"), &self.fmt_center, retry_r, (0.90, 0.92, 0.97, a));
                self.hits.push(HitBox { rect: retry_r, target: HitTarget::CustomModalKlineRetry });
            }
            if let Some(e) = err {
                self.surface.draw_text(&e, &self.fmt_tiny, rect_f(ix, card.bottom - 40.0, iw, 14.0), (0.78, 0.62, 0.44, a));
            }
            return;
        }

        // 固定在 09:30–11:30 / 13:00–15:00 共 240 分钟的真实时间轴上，上午数据只占左半边
        let last_slot = timed.last().unwrap().0;
        let span = self.intraday_zoom.clamp(30, 240);
        let start_slot = last_slot.saturating_sub(span - 1);
        let end_slot = (start_slot + span - 1).min(240).max(start_slot + 1);
        let points: Vec<(usize, IntradayPoint)> = timed
            .into_iter()
            .filter(|(slot, _)| *slot >= start_slot && *slot <= end_slot)
            .collect();
        let n = points.len();

        let vol_h = 34.0;
        let price_h = (chart_r.bottom - chart_r.top - vol_h - 10.0).max(40.0);
        let prev_close = if cached.prev_close > 0.0 {
            cached.prev_close
        } else {
            points[0].1.price
        };
        let max_dev = points
            .iter()
            .map(|(_, p)| (p.price - prev_close).abs().max((p.avg - prev_close).abs()))
            .fold(prev_close * 0.01, f32::max);
        let hi = prev_close + max_dev * 1.08;
        let lo = prev_close - max_dev * 1.08;
        let y_of = |v: f32| -> f32 {
            chart_r.top + 6.0 + (1.0 - ((v - lo) / (hi - lo).max(0.01)).clamp(0.0, 1.0)) * (price_h - 10.0)
        };
        let max_vol = points.iter().map(|(_, p)| p.volume).fold(0.0f32, f32::max).max(1.0);
        let x_start = chart_r.left + 54.0;
        let plot_w = (chart_r.right - x_start - 4.0).max(20.0);
        let slot_span = (end_slot - start_slot) as f32;
        let x_of = |slot: usize| -> f32 {
            x_start + (slot.saturating_sub(start_slot) as f32 / slot_span) * plot_w
        };

        // 昨收基准虚线 + 左侧涨跌幅刻度
        let base_y = y_of(prev_close);
        for frac in [0.0, 0.5, 1.0] {
            let gy = chart_r.top + 6.0 + frac * (price_h - 10.0);
            let pv = hi - (hi - lo) * frac;
            let pct = (pv / prev_close - 1.0) * 100.0;
            let col = if pct > 0.01 { (0.94, 0.34, 0.32, 0.65 * a) } else if pct < -0.01 { (0.20, 0.78, 0.42, 0.65 * a) } else { (0.72, 0.76, 0.82, 0.85 * a) };
            self.surface.draw_text(
                &format!("{:+.2}%", pct),
                &self.fmt_tiny_right,
                rect_f(chart_r.left + 2.0, gy - 7.0, 48.0, 12.0),
                col,
            );
            self.surface.draw_line(chart_r.left + 52.0, gy, chart_r.right - 4.0, gy, 0.5, (1.0, 1.0, 1.0, 0.06 * a));
        }
        self.surface.draw_line(chart_r.left + 52.0, base_y, chart_r.right - 4.0, base_y, 0.8, (0.80, 0.84, 0.90, 0.38 * a));

        let vol_top = chart_r.top + price_h + 4.0;
        let vol_base = chart_r.bottom - 4.0;
        let bar_w = ((plot_w / slot_span) * 0.85).max(1.0).min(4.0);

        // 午间休市分隔线（11:30 / 13:00）
        if start_slot <= 120 && end_slot >= 120 {
            let mid_x = x_of(120);
            self.surface.draw_line(mid_x, chart_r.top + 4.0, mid_x, vol_base, 0.7, (1.0, 1.0, 1.0, 0.14 * a));
        }

        // 分时价格线（红涨绿跌）与均价线（黄）
        for i in 1..n {
            let (s0, p0) = &points[i - 1];
            let (s1, p1) = &points[i];
            let x0 = x_of(*s0);
            let x1 = x_of(*s1);
            let up = p1.price >= prev_close;
            let col = if up { (0.94, 0.34, 0.32, a) } else { (0.20, 0.78, 0.42, a) };
            self.surface.draw_line(x0, y_of(p0.price), x1, y_of(p1.price), 1.6, col);
            self.surface.draw_line(x0, y_of(p0.avg), x1, y_of(p1.avg), 1.0, (0.96, 0.78, 0.28, 0.9 * a));
        }
        if n == 1 {
            let y = y_of(points[0].1.price);
            let x = x_of(points[0].0);
            self.surface.draw_line(x - 4.0, y, x + 4.0, y, 2.0, (0.94, 0.34, 0.32, a));
        }
        // 分时成交量柱
        for (i, (slot, p)) in points.iter().enumerate() {
            let cx = x_of(*slot);
            let vh = (p.volume / max_vol) * (vol_base - vol_top - 2.0);
            let prev = if i > 0 { points[i - 1].1.price } else { prev_close };
            let col = if p.price >= prev { (0.94, 0.34, 0.32, 0.62 * a) } else { (0.20, 0.78, 0.42, 0.62 * a) };
            self.surface.fill_rounded_rect(
                rect_f(cx - bar_w * 0.5, vol_base - vh.max(1.0), bar_w, vh.max(1.0)),
                0.5,
                col,
            );
        }
        // 时间刻度：只在可见范围内绘制，避免上午数据被标到 15:00
        for (slot, label) in [(0usize, "09:30"), (120, "11:30/13:00"), (240, "15:00")] {
            if slot < start_slot || slot > end_slot {
                continue;
            }
            let tx = x_of(slot);
            let align_x = if slot == 0 { tx - 4.0 } else if slot == 240 { tx - 52.0 } else { tx - 26.0 };
            self.surface.draw_text(
                label,
                &self.fmt_tiny,
                rect_f(align_x, vol_base + 1.0, 56.0, 12.0),
                (0.54, 0.58, 0.66, a),
            );
        }

        let last = &points.last().unwrap().1;
        let pct = (last.price / prev_close - 1.0) * 100.0;
        let last_col = if pct >= 0.0 { (0.94, 0.34, 0.32, a) } else { (0.20, 0.78, 0.42, a) };
        self.surface.draw_text(
            &format!("{}  现价 {:.2}  均价 {:.2}  {:+.2}%",
                last.time, last.price, last.avg, pct),
            &self.fmt_tiny,
            rect_f(ix + 2.0, card.bottom - 40.0, chart_r.right - chart_r.left, 15.0),
            last_col,
        );
        self.surface.draw_text(
            &tr!("Wheel to zoom · {n} mins").replace("{n}", &n.to_string()),
            &self.fmt_tiny_right,
            rect_f(ix + 2.0, card.bottom - 22.0, iw - 4.0, 14.0),
            (0.56, 0.60, 0.66, a),
        );
        if let Some(e) = err {
            self.surface.draw_text(&e, &self.fmt_tiny_right, rect_f(right_x, card.bottom - 22.0, right_w, 14.0), (0.78, 0.62, 0.44, a));
        }
    }

    fn draw_modal_input(
        &mut self,
        cfg: &AppConfig,
        r: D2D_RECT_F,
        value: &str,
        focused: bool,
        caret_epoch: Instant,
        caret_on: bool,
        alpha: f32,
        secret: bool,
    ) {
        self.surface.fill_rounded_rect(r, 9.0, (0.0, 0.0, 0.0, 0.34 * alpha));
        self.surface.stroke_rounded_rect(
            r, 9.0, 1.0,
            if focused { (0.55, 0.72, 0.98, 0.75 * alpha) } else { (1.0, 1.0, 1.0, 0.10 * alpha) },
        );
        let shown = if secret {
            "*".repeat(value.chars().count().min(40))
        } else {
            value.to_string()
        };
        self.surface.draw_text(&shown, &self.fmt_sub, rect_f(r.left + 10.0, r.top, r.right - r.left - 18.0, r.bottom - r.top), (0.95, 0.96, 0.99, alpha));
        if focused && caret_on && ((caret_epoch.elapsed().as_millis() / 530) % 2 == 0) {
            let tx = r.left + 10.0 + shown.chars().count() as f32 * 6.6;
            self.surface.draw_line(tx.min(r.right - 8.0), r.top + 7.0, tx.min(r.right - 8.0), r.bottom - 7.0, 1.2, (0.90, 0.93, 0.98, alpha));
        }
        let _ = cfg;
    }
}

impl DynamicIslandView {
    pub fn handle_custom_hit(&mut self, target: HitTarget) -> Option<IslandAction> {
        match target {
            HitTarget::CustomBlocker => { self.hits_dirty = true; }
            HitTarget::CustomModalCancel => { self.close_custom_modal(); }
            HitTarget::CustomModalConfirm => { return self.custom_modal_confirm(); }
            HitTarget::CustomModalDropdownToggle => {
                if let Some(m) = self.modal.as_mut() {
                    m.dropdown_open = !m.dropdown_open;
                    self.hits_dirty = true;
                    self.render_dirty = true;
                }
            }
            HitTarget::CustomModalGlobalToggle => {
                if let Some(m) = self.modal.as_mut() { m.global_pct = !m.global_pct; }
                self.render_dirty = true;
            }
            HitTarget::CustomModalProvider(idx) => {
                let n = self.ai_provider_list().len().max(1);
                if let Some(m) = self.modal.as_mut() {
                    m.provider_idx = idx % n;
                    m.dropdown_open = false;
                    m.focus = CustomModalField::Primary;
                    m.caret_epoch = Instant::now();
                }
                self.hits_dirty = true;
                self.render_dirty = true;
            }
            HitTarget::CustomModalProviderFilterToggle => {
                if let Some(m) = self.modal.as_mut() {
                    m.show_all_providers = !m.show_all_providers;
                    m.provider_idx = 0;
                    m.provider_scroll = 0;
                }
                self.hits_dirty = true;
                self.render_dirty = true;
            }
            HitTarget::CustomModalKeyField => {
                if let Some(m) = self.modal.as_mut() { m.dropdown_open = false; }
                self.custom_modal_focus(CustomModalField::Primary);
            }
            HitTarget::CustomModalHighField => self.custom_modal_focus(CustomModalField::High),
            HitTarget::CustomModalLowField => self.custom_modal_focus(CustomModalField::Low),
            HitTarget::CustomModalPctUpField => self.custom_modal_focus(CustomModalField::PctUp),
            HitTarget::CustomModalPctDownField => self.custom_modal_focus(CustomModalField::PctDown),
            HitTarget::CustomModalKlinePeriod(period) => {
                if let Some(m) = self.modal.as_mut() {
                    m.kline_period = period;
                }
                self.render_dirty = true;
            }
            HitTarget::CustomModalKlinePrevStock => { return self.stock_detail_switch(-1); }
            HitTarget::CustomModalKlineNextStock => { return self.stock_detail_switch(1); }
            HitTarget::CustomModalKlineRetry => {
                let Some(m) = self.modal.clone() else { return None; };
                if m.kind == CustomModalKind::StockDetail {
                    return Some(IslandAction::StockDetailDialog(m.primary));
                }
            }
            HitTarget::CustomAddApiKey => { self.open_custom_ai_config(); }
            HitTarget::CustomRefreshApiBalances => {
                return Some(IslandAction::RefreshApiBalances);
            }
            HitTarget::CustomSelectApiKey(prov) => {
                let configured = crate::ai::api_key::ApiKeyStore::configured_providers();
                if let Some(idx) = configured.iter().position(|p| *p == prov) {
                    self.ai_provider_index = idx;
                }
                self.hits_dirty = true;
                self.render_dirty = true;
            }
            HitTarget::CustomRemoveApiKey(prov) => {
                let _ = crate::ai::api_key::ApiKeyStore::remove_provider(prov);
                self.api_key_balances.remove(&prov);
                self.ai_provider_index = 0;
                self.hits_dirty = true;
                self.render_dirty = true;
            }
            HitTarget::CustomOpenApiDashboard(prov) => {
                super::launch_target(prov.dashboard_url());
            }
            HitTarget::CustomOpenAiChat => {
                self.open_custom_ai_chat();
            }
            HitTarget::CustomModalChatConfigToggle => {
                if let Some(m) = self.modal.as_mut() {
                    m.chat_show_config = !m.chat_show_config;
                    m.focus = if m.chat_show_config {
                        CustomModalField::ChatBaseUrl
                    } else {
                        CustomModalField::ChatInput
                    };
                    m.caret_epoch = Instant::now();
                }
                self.hits_dirty = true;
                self.render_dirty = true;
            }
            HitTarget::CustomModalChatClear => {
                return Some(IslandAction::AiChatClear);
            }
            HitTarget::CustomModalChatBaseUrlField => self.custom_modal_focus(CustomModalField::ChatBaseUrl),
            HitTarget::CustomModalChatApiKeyField => self.custom_modal_focus(CustomModalField::ChatApiKey),
            HitTarget::CustomModalChatModelField => self.custom_modal_focus(CustomModalField::ChatModel),
            HitTarget::CustomModalChatInputField => self.custom_modal_focus(CustomModalField::ChatInput),
            HitTarget::CustomModalChatConfigSave => {
                return self.custom_modal_save_chat_config();
            }
            HitTarget::CustomModalChatSend => {
                return self.custom_modal_send_chat();
            }
            HitTarget::CustomDeleteSelectedMemos => {
                let ids = self.memo_selected.clone();
                for id in ids {
                    let _ = self.memo_store.delete(id);
                }
                self.memo_selected.clear();
                self.memo_reload_epoch = Instant::now();
                self.render_dirty = true;
            }
            _ => {}
        }
        None
    }

    pub fn close_custom_modal(&mut self) {
        self.modal = None;
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    fn custom_modal_focus(&mut self, field: CustomModalField) {
        if let Some(m) = self.modal.as_mut() {
            m.focus = field;
            m.caret_epoch = Instant::now();
            m.caret_on = true;
        }
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn is_custom_modal_open(&self) -> bool { self.modal.is_some() }

    /// AI 配置弹窗的服务商列表：默认只显示智谱清言、硅基流动（以及用户额外配置过的国内服务商），
    /// 点「全部国内」时才展示全部 13 家国内服务商。
    pub(super) fn ai_provider_list(&self) -> Vec<crate::ai::api_key::ApiProvider> {
        use crate::ai::api_key::{ApiKeyStore, ApiProvider};
        let all = ApiProvider::ALL.to_vec();
        let show_all = self
            .modal
            .as_ref()
            .is_some_and(|m| m.show_all_providers);
        if show_all {
            return all;
        }
        let configured = ApiKeyStore::configured_providers();
        let mut list = vec![ApiProvider::Zhipu, ApiProvider::SiliconFlow];
        for p in configured {
            if !list.contains(&p) {
                list.push(p);
            }
        }
        list
    }

    pub fn open_custom_ai_config_for(&mut self, prov: crate::ai::api_key::ApiProvider) {
        use crate::ai::api_key::ApiKeyStore;
        self.open_custom_ai_config();
        let idx = self.ai_provider_list().iter().position(|p| *p == prov);
        if let (Some(idx), Some(m)) = (idx, self.modal.as_mut()) {
            m.provider_idx = idx;
            if ApiKeyStore::is_provider_configured(prov) {
                let slot = ApiKeyStore::get_active_slot(prov);
                if let Some(key) = ApiKeyStore::load_api_key(prov, &slot) {
                    m.primary = key;
                }
            }
        }
    }

    pub fn open_custom_ai_config(&mut self) {
        self.modal = Some(CustomModalState {
            kind: CustomModalKind::AiService,
            primary: String::new(),
            high: String::new(),
            low: String::new(),
            pct_up: String::new(),
            pct_down: String::new(),
            global_pct: false,
            kline_period: KlinePeriod::Intraday,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            show_all_providers: false,
            chat_base_url: String::new(),
            chat_api_key: String::new(),
            chat_model: String::new(),
            chat_show_config: false,
            focus: CustomModalField::Primary,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn sync_ai_chat(&mut self, session: &crate::ai::chat::ChatSession) {
        self.ai_chat = session.clone();
        self.render_dirty = true;
    }

    pub fn open_custom_ai_chat(&mut self) {
        use crate::ai::api_key::ApiKeyStore;
        let mut cfg = self.ai_chat.config.clone();
        // 优先使用已配置的 API Key 服务商（接口与模型内置），无需重复配置对话。
        if let Some(prov) = ApiKeyStore::configured_providers().first().copied() {
            let slot = ApiKeyStore::get_active_slot(prov);
            if let Some(key) = ApiKeyStore::load_api_key(prov, &slot) {
                if !key.trim().is_empty() {
                    cfg = crate::ai::chat::ChatConfig::from_api_provider(prov, &key);
                    self.ai_chat.config = cfg.clone();
                }
            }
        }
        let show_config = !cfg.is_ready();
        self.modal = Some(CustomModalState {
            kind: CustomModalKind::AiChat,
            primary: String::new(),
            high: String::new(),
            low: String::new(),
            pct_up: String::new(),
            pct_down: String::new(),
            global_pct: false,
            kline_period: KlinePeriod::Intraday,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            show_all_providers: false,
            chat_base_url: cfg.base_url,
            chat_api_key: cfg.api_key,
            chat_model: cfg.model,
            chat_show_config: show_config,
            focus: if show_config { CustomModalField::ChatBaseUrl } else { CustomModalField::ChatInput },
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    fn custom_modal_save_chat_config(&mut self) -> Option<IslandAction> {
        let Some(m) = self.modal.clone() else { return None };
        if m.kind != CustomModalKind::AiChat { return None; }
        let cfg = crate::ai::chat::ChatConfig {
            base_url: m.chat_base_url.trim().to_string(),
            api_key: m.chat_api_key.trim().to_string(),
            model: m.chat_model.trim().to_string(),
        };
        if let Some(ms) = self.modal.as_mut() {
            ms.chat_show_config = false;
            ms.focus = CustomModalField::ChatInput;
            ms.caret_epoch = Instant::now();
        }
        self.hits_dirty = true;
        self.render_dirty = true;
        Some(IslandAction::AiChatConfigure(cfg))
    }

    fn custom_modal_send_chat(&mut self) -> Option<IslandAction> {
        let Some(m) = self.modal.clone() else { return None };
        if m.kind != CustomModalKind::AiChat { return None; }
        if m.chat_show_config {
            return self.custom_modal_save_chat_config();
        }
        let prompt = m.primary.trim().to_string();
        if prompt.is_empty() || self.ai_chat.pending || !self.ai_chat.config.is_ready() {
            return None;
        }
        if let Some(ms) = self.modal.as_mut() {
            ms.primary.clear();
            ms.focus = CustomModalField::ChatInput;
            ms.caret_epoch = Instant::now();
        }
        self.hits_dirty = true;
        self.render_dirty = true;
        Some(IslandAction::AiChatSend(prompt))
    }

    pub fn open_custom_stock_add(&mut self) {
        self.modal = Some(CustomModalState {
            kind: CustomModalKind::StockAdd,
            primary: String::new(),
            high: String::new(),
            low: String::new(),
            pct_up: String::new(),
            pct_down: String::new(),
            global_pct: false,
            kline_period: KlinePeriod::Intraday,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            show_all_providers: false,
            chat_base_url: String::new(),
            chat_api_key: String::new(),
            chat_model: String::new(),
            chat_show_config: false,
            focus: CustomModalField::Primary,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn open_custom_stock_alert(&mut self, code: String) {
        let existing = self.stock_watchlist.iter().find(|s| s.code == code).cloned();
        let f = |v: Option<f32>| v.map(|x| format!("{x:.2}")).unwrap_or_default();
        self.modal = Some(CustomModalState {
            kind: CustomModalKind::StockAlert,
            primary: code,
            high: f(existing.as_ref().and_then(|s| s.alert_high)),
            low: f(existing.as_ref().and_then(|s| s.alert_low)),
            pct_up: f(existing.as_ref().and_then(|s| s.alert_pct_up)),
            pct_down: f(existing.as_ref().and_then(|s| s.alert_pct_down)),
            global_pct: false,
            kline_period: KlinePeriod::Intraday,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            show_all_providers: false,
            chat_base_url: String::new(),
            chat_api_key: String::new(),
            chat_model: String::new(),
            chat_show_config: false,
            focus: CustomModalField::High,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn open_custom_stock_detail(&mut self, code: String, period: KlinePeriod) {
        self.modal = Some(CustomModalState {
            kind: CustomModalKind::StockDetail,
            primary: code.clone(),
            high: String::new(),
            low: String::new(),
            pct_up: String::new(),
            pct_down: String::new(),
            global_pct: false,
            kline_period: period,
            provider_idx: 0,
            provider_scroll: 0,
            dropdown_open: false,
            show_all_providers: false,
            chat_base_url: String::new(),
            chat_api_key: String::new(),
            chat_model: String::new(),
            chat_show_config: false,
            focus: CustomModalField::Primary,
            caret_epoch: Instant::now(),
            caret_on: true,
        });
        self.set_custom_kline_loading(code, period);
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    pub fn set_custom_kline_loading(&mut self, code: String, period: KlinePeriod) {
        let detail = crate::sys::stock::fetch_stock_detail(&code, period);
        self.stock_kline.insert((code.clone(), period), detail.bars.clone());
        self.stock_intraday.insert(code.clone(), detail.intraday.clone());
        self.stock_order_book = detail.order_book.clone();
        self.stock_detail_error = detail.error.clone();
        self.stock_kline_loading = None;
        self.hits_dirty = true;
        self.render_dirty = true;
    }

    fn stock_detail_switch(&mut self, step: isize) -> Option<IslandAction> {
        let len = self.stock_watchlist.len();
        if len == 0 { return None; }
        let Some(m) = self.modal.as_ref() else { return None };
        if m.kind != CustomModalKind::StockDetail { return None; }
        let cur = self.stock_watchlist.iter().position(|s| s.code == m.primary)? as isize;
        let next = (cur + step).rem_euclid(len as isize) as usize;
        let code = self.stock_watchlist[next].code.clone();
        let period = m.kline_period;
        self.open_custom_stock_detail(code.clone(), period);
        Some(IslandAction::StockDetailDialog(code))
    }

    pub fn custom_modal_on_char(&mut self, ch: char) -> bool {
        let Some(m) = self.modal.as_mut() else { return false };
        if m.kind == CustomModalKind::StockDetail { return false; }
        if !ch.is_control() {
            let target = match m.focus {
                CustomModalField::Primary => &mut m.primary,
                CustomModalField::High => &mut m.high,
                CustomModalField::Low => &mut m.low,
                CustomModalField::PctUp => &mut m.pct_up,
                CustomModalField::PctDown => &mut m.pct_down,
                CustomModalField::ChatBaseUrl => &mut m.chat_base_url,
                CustomModalField::ChatApiKey => &mut m.chat_api_key,
                CustomModalField::ChatModel => &mut m.chat_model,
                CustomModalField::ChatInput => &mut m.primary,
            };
            let limit = if m.kind == CustomModalKind::StockAdd { 600 } else { 2000 };
            if target.chars().count() < limit { target.push(ch); }
        }
        self.render_dirty = true;
        true
    }

    pub fn custom_modal_on_backspace(&mut self) -> bool {
        let Some(m) = self.modal.as_mut() else { return false };
        if m.kind == CustomModalKind::StockDetail { return false; }
        let target = match m.focus {
            CustomModalField::Primary => &mut m.primary,
            CustomModalField::High => &mut m.high,
            CustomModalField::Low => &mut m.low,
            CustomModalField::PctUp => &mut m.pct_up,
            CustomModalField::PctDown => &mut m.pct_down,
            CustomModalField::ChatBaseUrl => &mut m.chat_base_url,
            CustomModalField::ChatApiKey => &mut m.chat_api_key,
            CustomModalField::ChatModel => &mut m.chat_model,
            CustomModalField::ChatInput => &mut m.primary,
        };
        target.pop();
        self.render_dirty = true;
        true
    }

    pub fn custom_modal_on_paste(&mut self, text: &str) -> bool {
        let clean: String = text.trim().chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() { return false; }
        let Some(m) = self.modal.as_mut() else { return false };
        if m.kind == CustomModalKind::StockDetail { return false; }
        let is_num = m.kind == CustomModalKind::StockAlert && m.focus != CustomModalField::Primary;
        let target = match m.focus {
            CustomModalField::Primary => &mut m.primary,
            CustomModalField::High => &mut m.high,
            CustomModalField::Low => &mut m.low,
            CustomModalField::PctUp => &mut m.pct_up,
            CustomModalField::PctDown => &mut m.pct_down,
            CustomModalField::ChatBaseUrl => &mut m.chat_base_url,
            CustomModalField::ChatApiKey => &mut m.chat_api_key,
            CustomModalField::ChatModel => &mut m.chat_model,
            CustomModalField::ChatInput => &mut m.primary,
        };
        if is_num {
            *target = clean.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').take(12).collect();
        } else if (m.kind == CustomModalKind::AiService && m.focus == CustomModalField::Primary)
            || (m.kind == CustomModalKind::AiChat && m.focus != CustomModalField::ChatInput)
        {
            *target = clean;
        } else {
            target.push_str(&clean);
        }
        self.render_dirty = true;
        true
    }

    fn custom_modal_confirm(&mut self) -> Option<IslandAction> {
        let Some(m) = self.modal.clone() else { return None; };
        match m.kind {
            CustomModalKind::AiService => {
                use crate::ai::api_key::ApiKeyStore;
                let providers = self.ai_provider_list();
                let prov = providers[m.provider_idx % providers.len().max(1)];
                let key = m.primary.trim();
                if !key.is_empty() && ApiKeyStore::configure_provider(prov, key) {
                    self.close_custom_modal();
                    return Some(IslandAction::RefreshAi(crate::ai::store::AiProvider::Claude));
                }
            }
            CustomModalKind::StockAdd => {
                let input = m.primary.trim();
                if !input.is_empty() {
                    let (added, _missed) = crate::sys::stock::WatchlistStore::add_batch(input);
                    if added > 0 {
                        self.stock_watchlist = crate::sys::stock::WatchlistStore::load();
                        self.close_custom_modal();
                        return Some(IslandAction::StockRefresh);
                    }
                }
            }
            CustomModalKind::StockAlert => {
                let parse = |s: &str| -> Option<f32> {
                    let t = s.trim();
                    if t.is_empty() { None } else { t.parse::<f32>().ok() }
                };
                let (high, low, pct_up, pct_down) = (parse(&m.high), parse(&m.low), parse(&m.pct_up), parse(&m.pct_down));
                if m.global_pct {
                    let codes: Vec<String> = self.stock_watchlist.iter().map(|s| s.code.clone()).collect();
                    for code in codes {
                        let _ = crate::sys::stock::WatchlistStore::set_alerts_ex(&code, None, None, pct_up, pct_down, false);
                    }
                    let _ = crate::sys::stock::WatchlistStore::set_alerts_ex(&m.primary, high, low, pct_up, pct_down, false);
                } else {
                    let _ = crate::sys::stock::WatchlistStore::set_alerts_ex(&m.primary, high, low, pct_up, pct_down, false);
                }
                self.close_custom_modal();
                return Some(IslandAction::StockRefresh);
            }
            CustomModalKind::StockDetail => { self.close_custom_modal(); }
            CustomModalKind::AiChat => {
                if m.chat_show_config {
                    return self.custom_modal_save_chat_config();
                }
                return self.custom_modal_send_chat();
            }
        }
        self.render_dirty = true;
        None
    }

    pub fn sync_custom_stocks(
        &mut self,
        watchlist: Vec<crate::sys::stock::WatchStock>,
        quotes: std::collections::HashMap<String, crate::sys::stock::StockQuote>,
        updated: String,
        source: &'static str,
    ) {
        self.stock_watchlist = watchlist;
        self.stock_quotes = quotes;
        self.stock_updated = updated;
        self.stock_source = source;
        self.render_dirty = true;
    }

    pub fn refresh_custom_memos(&mut self) {
        self.memo_store = crate::sys::memo::MemoStore::load_default();
        self.memo_reload_epoch = Instant::now();
        prune_memo_selection(&mut self.memo_selected, self.memo_store.memos());
        self.render_dirty = true;
    }
}

impl DynamicIslandView {
    pub fn custom_delete_memo(&mut self, id: u64) {
        let _ = self.memo_store.delete(id);
        self.refresh_custom_memos();
    }
    pub fn custom_clear_selected_memos(&mut self) {
        let ids = self.memo_selected.clone();
        for id in ids { let _ = self.memo_store.delete(id); }
        self.refresh_custom_memos();
    }
    pub fn custom_toggle_memo_selection(&mut self, id: u64) {
        toggle_memo_selection(&mut self.memo_selected, id);
        self.render_dirty = true;
    }
}

impl DynamicIslandView {
    pub fn set_alarm(&mut self, enabled: bool, flash: bool, sound: &str) {
        self.alarm_enabled = enabled;
        self.alarm_flash = flash;
        self.alarm_sound = sound.to_string();
    }

    pub fn sync_custom_api_balances(&mut self, mgr: &crate::ai::api_key::ApiKeyQuotaManager) {
        use crate::ai::api_key::{ApiKeyStore, ApiProvider};
        let configured = ApiKeyStore::configured_providers();
        self.api_key_balances.clear();
        for prov in configured {
            let st = mgr.get_state(prov, "default");
            self.api_key_balances.insert(prov, st);
        }
        self.render_dirty = true;
    }
}

pub(super) fn api_provider_cn(prov: crate::ai::api_key::ApiProvider) -> &'static str {
    use crate::ai::api_key::ApiProvider;
    match prov {
        ApiProvider::Zhipu => "智谱清言",
        ApiProvider::SiliconFlow => "硅基流动",
        ApiProvider::DeepSeek => "DeepSeek",
        ApiProvider::Moonshot => "Kimi",
        ApiProvider::Qwen => "通义千问",
        ApiProvider::BaiduWenxin => "百度千帆",
        ApiProvider::Doubao => "豆包",
        ApiProvider::MiniMax => "MiniMax",
        ApiProvider::StepFun => "阶跃星辰",
        ApiProvider::Baichuan => "百川",
        ApiProvider::Yi => "零一万物",
        ApiProvider::Hunyuan => "腾讯混元",
        ApiProvider::SenseNova => "商汤日日新",
        _ => prov.short_name(),
    }
}

impl DynamicIslandView {
    /// 当前选中的已配置国内服务商；未配置时默认智谱清言。
    pub(super) fn configured_api_provider(&self) -> crate::ai::api_key::ApiProvider {
        use crate::ai::api_key::{ApiKeyStore, ApiProvider};
        let configured = ApiKeyStore::configured_providers();
        configured
            .get(self.ai_provider_index % configured.len().max(1))
            .copied()
            .unwrap_or(ApiProvider::Zhipu)
    }

    /// 已配置服务商的首个余额文本（如 ¥7.37）；无数据时返回「未配置」。
    pub(super) fn api_provider_balance_text(
        &self,
        prov: crate::ai::api_key::ApiProvider,
    ) -> String {
        self.api_key_balances
            .get(&prov)
            .and_then(|s| s.windows.first())
            .map(|w| w.balance_text.clone())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "未配置".to_string())
    }

    #[allow(dead_code)]
    pub(super) fn draw_api_key_strip(
        &mut self,
        _cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        a: f32,
    ) {
        use crate::ai::api_key::{ApiKeyStore, ApiProvider};
        let pad = 16.0;
        let r = rect_f(x0 + pad, y0, w - pad * 2.0, 76.0);
        self.draw_glass_plate(r, 11.0, a, 0.34);
        self.surface.draw_text(
            tr!("API Key Providers"),
            &self.fmt_sub_bold,
            rect_f(r.left + 12.0, r.top + 6.0, 200.0, 16.0),
            (0.94, 0.96, 1.0, a),
        );

        let add_r = rect_f(r.right - 62.0, r.top + 4.0, 52.0, 22.0);
        let add_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, add_r));
        self.surface.fill_rounded_rect(
            add_r,
            7.0,
            (0.86, 0.90, 1.0, if add_hov { 0.24 } else { 0.14 } * a),
        );
        self.surface.draw_text(
            "+ Add",
            &self.fmt_tiny,
            rect_f(add_r.left + 6.0, add_r.top + 4.0, add_r.right - add_r.left - 12.0, 14.0),
            (1.0, 1.0, 1.0, a),
        );
        self.hits.push(HitBox { rect: add_r, target: HitTarget::CustomAddApiKey });

        let refresh_r = rect_f(add_r.left - 30.0, r.top + 4.0, 24.0, 22.0);
        let refresh_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, refresh_r));
        self.surface.fill_rounded_rect(
            refresh_r,
            7.0,
            (0.86, 0.90, 1.0, if refresh_hov { 0.24 } else { 0.12 } * a),
        );
        self.surface.draw_text(
            "↻",
            &self.fmt_tiny_center,
            refresh_r,
            (0.94, 0.96, 1.0, a),
        );
        self.hits.push(HitBox {
            rect: refresh_r,
            target: HitTarget::CustomRefreshApiBalances,
        });

        let chat_r = rect_f(refresh_r.left - 52.0, r.top + 4.0, 48.0, 22.0);
        let chat_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, chat_r));
        self.surface.fill_rounded_rect(
            chat_r,
            7.0,
            (0.86, 0.90, 1.0, if chat_hov { 0.24 } else { 0.14 } * a),
        );
        self.surface.draw_text(
            "Chat",
            &self.fmt_tiny_center,
            chat_r,
            (1.0, 1.0, 1.0, a),
        );
        self.hits.push(HitBox { rect: chat_r, target: HitTarget::CustomOpenAiChat });

        // 固定显示智谱清言、硅基流动，另有已配置的国内服务商追加在后面
        let configured = ApiKeyStore::configured_providers();
        let mut listed = vec![ApiProvider::Zhipu, ApiProvider::SiliconFlow];
        for p in configured.iter() {
            if !listed.contains(p) {
                listed.push(*p);
            }
        }
        let mut cx = r.left + 12.0;
        let cy = r.top + 30.0;
        let pill_w = 94.0;
        let pill_h = 26.0;
        for prov in listed.iter().take(6) {
            if cx + pill_w > r.right - 10.0 {
                break;
            }
            let pr = rect_f(cx, cy, pill_w, pill_h);
            let pill_hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, pr));
            let is_configured = configured.contains(prov);
            self.surface.fill_rounded_rect(
                pr,
                8.0,
                (0.86, 0.90, 1.0, if pill_hov { 0.20 } else { 0.12 } * a),
            );
            let name = match prov {
                ApiProvider::Zhipu => "智谱清言",
                ApiProvider::SiliconFlow => "硅基流动",
                ApiProvider::DeepSeek => "DeepSeek",
                ApiProvider::Moonshot => "Kimi",
                ApiProvider::Qwen => "通义千问",
                ApiProvider::BaiduWenxin => "百度千帆",
                ApiProvider::Doubao => "豆包",
                ApiProvider::MiniMax => "MiniMax",
                ApiProvider::StepFun => "阶跃星辰",
                ApiProvider::Baichuan => "百川",
                ApiProvider::Yi => "零一万物",
                ApiProvider::Hunyuan => "腾讯混元",
                ApiProvider::SenseNova => "商汤日日新",
                _ => prov.short_name(),
            };
            self.surface.draw_text(
                name,
                &self.fmt_tiny,
                rect_f(pr.left + 7.0, pr.top + 6.0, pill_w - 28.0, 14.0),
                (0.96, 0.97, 1.0, a),
            );
            let del_r = rect_f(pr.right - 20.0, pr.top + 5.0, 16.0, 16.0);
            if is_configured {
                self.surface.draw_text("×", &self.fmt_tiny_center, del_r, (0.92, 0.48, 0.50, a));
                self.hits.push(HitBox {
                    rect: rect_f(pr.left, pr.top, pr.right - pr.left - 20.0, pr.bottom - pr.top),
                    target: HitTarget::CustomSelectApiKey(*prov),
                });
                self.hits.push(HitBox { rect: del_r, target: HitTarget::CustomRemoveApiKey(*prov) });
            } else {
                self.surface.draw_text("+", &self.fmt_tiny_center, del_r, (0.68, 0.76, 0.90, a));
                self.hits.push(HitBox { rect: pr, target: HitTarget::CustomSelectApiKey(*prov) });
            }
            cx += pill_w + 6.0;
        }
        // 余额摘要：只展示有余额数据的已配置服务商
        let mut parts: Vec<String> = Vec::new();
        for prov in configured.iter().take(3) {
            let text = if let Some(st) = self.api_key_balances.get(prov) {
                st.windows
                    .first()
                    .map(|w| w.balance_text.clone())
                    .unwrap_or_else(|| {
                        if st.needs_sign_in {
                            format!("{} · Console", prov.short_name())
                        } else {
                            format!("{} · API Key", prov.short_name())
                        }
                    })
            } else {
                format!("{} · API Key", prov.short_name())
            };
            parts.push(text);
        }
        if configured.len() > 3 {
            parts.push(format!("+{}", configured.len() - 3));
        }
        if parts.is_empty() {
            parts.push(tr!("Click a provider above to enter its API Key").to_string());
        }
        let summary = parts.join("   ·   ");
        self.surface.draw_text(
            &summary,
            &self.fmt_tiny,
            rect_f(r.left + 12.0, r.top + 58.0, r.right - r.left - 24.0, 14.0),
            (0.72, 0.78, 0.86, a),
        );
    }

    /// 只保留用户已配置 AI 服务的页头：状态灯 + 删除 / 添加 / 刷新 / 打开控制台。
    pub(super) fn draw_configured_ai_header(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        y0: f32,
        w: f32,
        alpha: f32,
    ) {
        use crate::ai::api_key::{ApiKeyStore, ApiProvider};
        use crate::gfx::dcomp::GlassButtonStyle;
        let a = alpha.clamp(0.0, 1.0);
        let back_r = super::detail_header_back_rect(x0, y0);
        let gear_r = super::detail_header_settings_rect_opt(x0, y0, w);
        let icon_cx = back_r.right + 16.0;
        let mid_y = (back_r.top + back_r.bottom) * 0.5;
        let active = self.configured_api_provider();
        self.draw_sparkle_icon(icon_cx, mid_y, 0.96, (0.94, 0.96, 1.0, 0.95 * a));
        self.surface.draw_text_themed(
            cfg,
            api_provider_cn(active),
            &self.fmt_title_lg,
            rect_f(icon_cx + 15.0, y0 + super::DETAIL_HEADER_TOP + 5.0, 200.0, 22.0),
            (0.97, 0.98, 1.0, 0.98 * a),
        );

        let configured = ApiKeyStore::configured_providers();
        let healthy = self.api_key_balances.get(&active).is_some_and(|s| {
            !s.stale && !s.needs_sign_in && s.error_message.is_none() && !s.windows.is_empty()
        });
        let status_col = if healthy {
            (0.32, 0.85, 0.56, a)
        } else {
            (0.95, 0.72, 0.28, a)
        };
        let right_edge = gear_r.map(|r| r.left).unwrap_or(x0 + w - 14.0) - 6.0;
        let btn_sz = 24.0;
        let cy = back_r.top + (back_r.bottom - back_r.top - btn_sz) * 0.5;
        let mut rx = right_edge - btn_sz;
        let ink = (0.90, 0.92, 0.97, a);

        // 控制台 ↗
        let dash_r = rect_f(rx, cy, btn_sz, btn_sz);
        let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, dash_r));
        self.surface.draw_glass_button_capsule(
            cfg, dash_r, 12.0, GlassButtonStyle::DarkGlass,
            if hov { 1.0 } else { 0.0 }, 0.0, a,
        );
        let dcx = dash_r.left + 12.0;
        let dcy = dash_r.top + 12.0;
        self.surface.draw_line(dcx - 4.2, dcy + 4.2, dcx + 4.2, dcy - 4.2, 1.4, ink);
        self.surface.draw_line(dcx + 0.6, dcy - 4.2, dcx + 4.2, dcy - 4.2, 1.35, ink);
        self.surface.draw_line(dcx + 4.2, dcy - 4.2, dcx + 4.2, dcy - 0.6, 1.35, ink);
        self.surface.fill_ellipse(right_edge - btn_sz - 17.0, cy + 12.0, 3.2, 3.2, status_col);
        self.hits.push(HitBox {
            rect: dash_r,
            target: HitTarget::CustomOpenApiDashboard(active),
        });
        rx -= btn_sz + 6.0;

        // 刷新余额 ↻
        let ref_r = rect_f(rx, cy, btn_sz, btn_sz);
        let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, ref_r));
        self.surface.draw_glass_button_capsule(
            cfg, ref_r, 12.0, GlassButtonStyle::DarkGlass,
            if hov { 1.0 } else { 0.0 }, 0.0, a,
        );
        self.draw_refresh_icon(ref_r.left + 12.0, ref_r.top + 12.0, 4.6, ink);
        self.hits.push(HitBox { rect: ref_r, target: HitTarget::CustomRefreshApiBalances });
        rx -= btn_sz + 6.0;

        // 添加服务 +
        let add_r = rect_f(rx, cy, btn_sz, btn_sz);
        let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, add_r));
        self.surface.draw_glass_button_capsule(
            cfg, add_r, 12.0, GlassButtonStyle::DarkGlass,
            if hov { 1.0 } else { 0.0 }, 0.0, a,
        );
        let acx = add_r.left + 12.0;
        let acy = add_r.top + 12.0;
        self.surface.draw_line(acx - 4.0, acy, acx + 4.0, acy, 1.5, ink);
        self.surface.draw_line(acx, acy - 4.0, acx, acy + 4.0, 1.5, ink);
        self.hits.push(HitBox { rect: add_r, target: HitTarget::CustomAddApiKey });
        rx -= btn_sz + 6.0;

        // 删除当前服务 ×
        if !configured.is_empty() {
            let del_r = rect_f(rx, cy, btn_sz, btn_sz);
            let hov = self.mouse_pos.is_some_and(|(mx, my)| point_in_rect(mx, my, del_r));
            self.surface.draw_glass_button_capsule(
                cfg, del_r, 12.0, GlassButtonStyle::DarkGlass,
                if hov { 1.0 } else { 0.0 }, 0.0, a,
            );
            self.draw_close_x_icon(del_r.left + 12.0, del_r.top + 12.0, 3.8, (0.92, 0.62, 0.62, a));
            self.hits.push(HitBox {
                rect: del_r,
                target: HitTarget::CustomRemoveApiKey(active),
            });
        }
    }

    /// AI 页：只展示当前已配置国内服务商（默认智谱清言）的额度/余额四项数据，
    /// 下方保留「API Key 服务商」卡片；不再出现 Claude / ChatGPT 与 OAuth 统计。
    pub(super) fn draw_configured_ai_page(
        &mut self,
        cfg: &AppConfig,
        x0: f32,
        content_y: f32,
        w: f32,
        alpha: f32,
    ) {
        let a = alpha.clamp(0.0, 1.0);
        let pad = 16.0;
        let inner_x = x0 + pad;
        let inner_w = (w - pad * 2.0).max(240.0);
        let active = self.configured_api_provider();
        let state = self.api_key_balances.get(&active).cloned();
        let defaults = [
            tr!("Available balance"),
            tr!("Recharged amount"),
            tr!("Granted amount"),
            tr!("Total spent"),
        ];

        // 四张额度卡：可用余额 / 累计充值 / 赠送额度 / 累计消耗
        let card_h = 74.0;
        let card_gap = 8.0;
        let card_w = (inner_w - card_gap * 3.0) / 4.0;
        for i in 0..4 {
            let r = rect_f(
                inner_x + i as f32 * (card_w + card_gap),
                content_y + 4.0,
                card_w,
                card_h,
            );
            self.draw_glass_plate(r, 11.0, a, 0.32);
            let win = state.as_ref().and_then(|s| s.windows.get(i));
            let label = win
                .map(|x| x.label.clone())
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| defaults[i].to_string());
            self.surface.draw_text_themed(
                cfg,
                &label,
                &self.fmt_tiny,
                rect_f(r.left + 12.0, r.top + 11.0, (card_w - 24.0).max(20.0), 14.0),
                (0.70, 0.76, 0.86, a),
            );
            let value = win
                .map(|x| x.balance_text.clone())
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "—".to_string());
            self.surface.draw_text_themed(
                cfg,
                &value,
                &self.fmt_title_lg,
                rect_f(r.left + 12.0, r.top + 32.0, (card_w - 24.0).max(20.0), 26.0),
                (0.97, 0.98, 1.0, 0.98 * a),
            );
        }

        let strip_y = content_y + 86.0;
        self.draw_api_key_strip(cfg, x0, strip_y, w, a);
        if let Some(st) = state.as_ref() {
            if !st.updated_label.trim().is_empty() {
                let txt = tr!("Updated {}").replace("{}", &st.updated_label);
                self.surface.draw_text_themed(
                    cfg,
                    &txt,
                    &self.fmt_tiny,
                    rect_f(inner_x + 2.0, strip_y + 78.0, inner_w, 12.0),
                    (0.62, 0.68, 0.78, a),
                );
            }
        }
    }

}
