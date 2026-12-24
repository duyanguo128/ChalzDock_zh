use crate::config::AppConfig;
use crate::gfx::dcomp::{
    rect_f, CompositionSurface, FontWeight, GfxContext, TextAlign, ThemeTokens,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

#[allow(dead_code)]
pub const MAX_SNIP_DIB_BYTES: usize = 16 * 1024 * 1024;
#[allow(dead_code)]
pub const MAX_THUMB_EDGE: u32 = 44;

#[allow(dead_code)]
const MAX_CAPTURE_DIM: i32 = 8192;
const LOUPE_W: f32 = 154.0;
const LOUPE_H: f32 = 186.0;
const LOUPE_OFFSET: f32 = 22.0;
#[allow(dead_code)]
const LOUPE_VIEWPORT_SIZE: f32 = 126.0;
#[allow(dead_code)]
const LOUPE_ZOOM_LEVELS: [usize; 3] = [7, 11, 15];

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenToolMode {
    ColorPicker,
    RegionSnip,
    TextExtract,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenToolResult {
    PickedColor { r: u8, g: u8, b: u8, hex: String },
    CapturedSnip {
        width: u32,
        height: u32,
        dib_bytes: Vec<u8>,
        thumb_bgra: Vec<u8>,
        thumb_w: u32,
        thumb_h: u32,
    },
    CapturedOcrRegion {
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    },
    Cancelled,
}

#[allow(dead_code)]
pub struct CapturedMonitor {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width_px: u32,
    pub height_px: u32,
    pub dpi_scale: f32,
    pub bgra: Vec<u8>, // top-down, premultiplied/opaque 32-bit BGRA (alpha = 255)
}

#[allow(dead_code)]
struct ScreenDcGuard(HDC);

impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(HWND::default(), self.0);
            }
        }
    }
}

#[allow(dead_code)]
struct MemDcGuard(HDC);

impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

#[allow(dead_code)]
struct BitmapGuard(HBITMAP);

impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }
}

#[allow(dead_code)]
struct SelectedObjGuard {
    hdc: HDC,
    prev: HGDIOBJ,
}

impl Drop for SelectedObjGuard {
    fn drop(&mut self) {
        if !self.hdc.is_invalid() && !self.prev.is_invalid() {
            unsafe {
                let _ = SelectObject(self.hdc, self.prev);
            }
        }
    }
}

/// Captures the full monitor currently under the cursor into top-down opaque 32-bit BGRA pixels.
#[allow(dead_code)]
pub fn capture_cursor_monitor() -> Option<CapturedMonitor> {
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok()?;

        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return None;
        }

        let rc = mi.rcMonitor;
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        if w <= 0 || h <= 0 || w > MAX_CAPTURE_DIM || h > MAX_CAPTURE_DIM {
            return None;
        }
        let width_px = w as u32;
        let height_px = h as u32;

        let mut dx = 96u32;
        let mut dy = 96u32;
        let dpi_scale = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok()
            && dx > 0
        {
            (dx as f32 / 96.0).clamp(1.0, 4.0)
        } else {
            1.0
        };

        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return None;
        }
        let screen_dc = ScreenDcGuard(screen_dc);

        let mem_dc = CreateCompatibleDC(screen_dc.0);
        if mem_dc.is_invalid() {
            return None;
        }
        let mem_dc = MemDcGuard(mem_dc);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width_px as i32,
                biHeight: -(height_px as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc.0, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0).ok()?;
        if dib.is_invalid() || bits_ptr.is_null() {
            if !dib.is_invalid() {
                let _ = DeleteObject(dib);
            }
            return None;
        }
        let dib = BitmapGuard(dib);

        let prev = SelectObject(mem_dc.0, dib.0);
        if prev.is_invalid() {
            return None;
        }
        let _selected = SelectedObjGuard {
            hdc: mem_dc.0,
            prev,
        };

        BitBlt(
            mem_dc.0,
            0,
            0,
            width_px as i32,
            height_px as i32,
            screen_dc.0,
            rc.left,
            rc.top,
            SRCCOPY,
        )
        .ok()?;
        let _ = GdiFlush();

        let byte_len = (width_px as usize)
            .checked_mul(height_px as usize)?
            .checked_mul(4)?;
        let src_slice = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len);
        let mut bgra = src_slice.to_vec();
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }

        Some(CapturedMonitor {
            origin_x: rc.left,
            origin_y: rc.top,
            width_px,
            height_px,
            dpi_scale,
            bgra,
        })
    }
}

/// Formats an RGB triplet into uppercase `#RRGGBB` and `rgb(R, G, B)`.
#[allow(dead_code)]
pub fn format_hex_rgb(r: u8, g: u8, b: u8) -> (String, String) {
    (
        format!("#{r:02X}{g:02X}{b:02X}"),
        format!("rgb({r}, {g}, {b})"),
    )
}

/// Rounds DIP coordinates back to clamped physical pixel indices.
#[allow(dead_code)]
pub fn dip_to_pixel(
    dip_x: f32,
    dip_y: f32,
    dpi_scale: f32,
    width_px: u32,
    height_px: u32,
) -> (i32, i32) {
    let max_x = width_px.saturating_sub(1).min(i32::MAX as u32) as i32;
    let max_y = height_px.saturating_sub(1).min(i32::MAX as u32) as i32;
    let scale = dpi_scale.max(0.5);
    let px = (dip_x * scale).round() as i32;
    let py = (dip_y * scale).round() as i32;
    (px.clamp(0, max_x), py.clamp(0, max_y))
}

/// Safely samples `(r, g, b)` from a top-down BGRA buffer, clamping coordinates to bounds.
#[allow(dead_code)]
pub fn sample_pixel_rgb(bgra: &[u8], w: u32, h: u32, px: i32, py: i32) -> (u8, u8, u8) {
    if w == 0 || h == 0 {
        return (0, 0, 0);
    }
    let max_x = (w - 1).min(i32::MAX as u32) as i32;
    let max_y = (h - 1).min(i32::MAX as u32) as i32;
    let cx = px.clamp(0, max_x) as usize;
    let cy = py.clamp(0, max_y) as usize;
    let idx = (cy * w as usize + cx).saturating_mul(4);
    if idx + 2 < bgra.len() {
        (bgra[idx + 2], bgra[idx + 1], bgra[idx])
    } else {
        (0, 0, 0)
    }
}

/// Normalizes and clamps two drag endpoints into a non-inverted `D2D_RECT_F` within `0..=max_w`, `0..=max_h`.
#[allow(dead_code)]
pub fn normalized_selection_rect(
    start: (f32, f32),
    end: (f32, f32),
    max_w: f32,
    max_h: f32,
) -> D2D_RECT_F {
    let mw = max_w.max(0.0);
    let mh = max_h.max(0.0);
    let sx = start.0.clamp(0.0, mw);
    let sy = start.1.clamp(0.0, mh);
    let ex = end.0.clamp(0.0, mw);
    let ey = end.1.clamp(0.0, mh);
    D2D_RECT_F {
        left: sx.min(ex),
        top: sy.min(ey),
        right: sx.max(ex),
        bottom: sy.max(ey),
    }
}

/// Positions the `154×186` DIP Liquid Glass loupe card near the cursor and flips cleanly near edges.
#[allow(dead_code)]
pub fn loupe_card_rect(cursor_x: f32, cursor_y: f32, view_w: f32, view_h: f32) -> D2D_RECT_F {
    let edge_margin = 6.0;
    let mut left = if cursor_x + LOUPE_OFFSET + LOUPE_W > view_w - edge_margin {
        cursor_x - LOUPE_OFFSET - LOUPE_W
    } else {
        cursor_x + LOUPE_OFFSET
    };
    let mut top = if cursor_y + LOUPE_OFFSET + LOUPE_H > view_h - edge_margin {
        cursor_y - LOUPE_OFFSET - LOUPE_H
    } else {
        cursor_y + LOUPE_OFFSET
    };

    left = left.clamp(0.0, (view_w - LOUPE_W).max(0.0));
    top = top.clamp(0.0, (view_h - LOUPE_H).max(0.0));
    rect_f(left, top, LOUPE_W, LOUPE_H)
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRegion {
    pub x0: u32,
    pub y0: u32,
    pub cw: u32,
    pub ch: u32,
    pub out_w: u32,
    pub out_h: u32,
    pub bottom_up: bool,
}

#[allow(dead_code)]
fn area_average_crop(bgra: &[u8], src_w: u32, region: CropRegion) -> Vec<u8> {
    let CropRegion {
        x0,
        y0,
        cw,
        ch,
        out_w,
        out_h,
        bottom_up,
    } = region;
    let mut out = Vec::with_capacity((out_w as usize) * (out_h as usize) * 4);
    let src_stride = src_w as usize;

    for dst_y in 0..out_h {
        let logical_y = if bottom_up { out_h - 1 - dst_y } else { dst_y };
        if out_w == cw && out_h == ch {
            let row_start = ((y0 + logical_y) as usize * src_stride + x0 as usize) * 4;
            let row_end = row_start + (cw as usize) * 4;
            for px in bgra[row_start..row_end].as_chunks::<4>().0 {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            continue;
        }

        let sy0 = (u64::from(logical_y) * u64::from(ch) / u64::from(out_h)) as u32;
        let sy1 = ((u64::from(logical_y + 1) * u64::from(ch)).div_ceil(u64::from(out_h)) as u32)
            .max(sy0 + 1)
            .min(ch);

        for dst_x in 0..out_w {
            let sx0 = (u64::from(dst_x) * u64::from(cw) / u64::from(out_w)) as u32;
            let sx1 = ((u64::from(dst_x + 1) * u64::from(cw)).div_ceil(u64::from(out_w)) as u32)
                .max(sx0 + 1)
                .min(cw);

            let mut sum_b = 0u64;
            let mut sum_g = 0u64;
            let mut sum_r = 0u64;
            let mut count = 0u64;
            for sy in sy0..sy1 {
                let row_base = ((y0 + sy) as usize * src_stride + x0 as usize) * 4;
                for sx in sx0..sx1 {
                    let idx = row_base + (sx as usize) * 4;
                    sum_b += u64::from(bgra[idx]);
                    sum_g += u64::from(bgra[idx + 1]);
                    sum_r += u64::from(bgra[idx + 2]);
                    count += 1;
                }
            }
            let half = count / 2;
            out.push(((sum_b + half) / count) as u8);
            out.push(((sum_g + half) / count) as u8);
            out.push(((sum_r + half) / count) as u8);
            out.push(255);
        }
    }
    out
}

/// Crops a top-down BGRA image region into a valid bottom-up 32-bit `CF_DIB` (`<= 16 MiB`)
/// and an aspect-preserving area-averaged thumbnail (`<= 44×44`).
#[allow(dead_code)]
pub fn crop_bgra_to_dib_and_thumb(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    x0: u32,
    y0: u32,
    cw: u32,
    ch: u32,
) -> Option<(Vec<u8>, Vec<u8>, u32, u32)> {
    if src_w == 0 || src_h == 0 || cw == 0 || ch == 0 {
        return None;
    }
    let end_x = x0.checked_add(cw)?;
    let end_y = y0.checked_add(ch)?;
    if end_x > src_w || end_y > src_h {
        return None;
    }
    let expected_len = (src_w as usize).checked_mul(src_h as usize)?.checked_mul(4)?;
    if bgra.len() < expected_len {
        return None;
    }

    const HEADER_SIZE: usize = 40;
    let max_pixels = (MAX_SNIP_DIB_BYTES - HEADER_SIZE) / 4;
    let (mut out_w, mut out_h) = if u64::from(cw) * u64::from(ch) > max_pixels as u64 {
        let scale = ((max_pixels as f64) / ((cw as f64) * (ch as f64))).sqrt();
        (
            ((cw as f64) * scale).floor().max(1.0) as u32,
            ((ch as f64) * scale).floor().max(1.0) as u32,
        )
    } else {
        (cw, ch)
    };
    while HEADER_SIZE + (out_w as usize) * (out_h as usize) * 4 > MAX_SNIP_DIB_BYTES {
        if out_w >= out_h && out_w > 1 {
            out_w -= 1;
        } else if out_h > 1 {
            out_h -= 1;
        } else {
            return None;
        }
    }

    let pixel_bytes = (out_w as usize).checked_mul(out_h as usize)?.checked_mul(4)?;
    let mut dib = Vec::with_capacity(HEADER_SIZE + pixel_bytes);
    dib.extend_from_slice(&(HEADER_SIZE as u32).to_le_bytes()); // biSize
    dib.extend_from_slice(&(out_w as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(out_h as i32).to_le_bytes()); // biHeight (positive = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    dib.extend_from_slice(&(pixel_bytes as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let dib_pixels = area_average_crop(
        bgra,
        src_w,
        CropRegion {
            x0,
            y0,
            cw,
            ch,
            out_w,
            out_h,
            bottom_up: true,
        },
    );
    dib.extend_from_slice(&dib_pixels);

    let edge = cw.max(ch).max(MAX_THUMB_EDGE);
    let scale_dim = |size: u32| -> u32 {
        ((u64::from(size) * u64::from(MAX_THUMB_EDGE) + u64::from(edge / 2)) / u64::from(edge))
            .clamp(1, u64::from(MAX_THUMB_EDGE)) as u32
    };
    let thumb_w = scale_dim(cw);
    let thumb_h = scale_dim(ch);
    let thumb_bgra = area_average_crop(
        bgra,
        src_w,
        CropRegion {
            x0,
            y0,
            cw,
            ch,
            out_w: thumb_w,
            out_h: thumb_h,
            bottom_up: false,
        },
    );

    Some((dib, thumb_bgra, thumb_w, thumb_h))
}

/// Crops a top-down BGRA image region into contiguous top-down opaque 32-bit BGRA (`alpha = 255`)
/// for WinRT OCR, clamping partial out-of-bounds extents to the source image.
#[allow(dead_code)]
pub fn crop_bgra_top_down(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    region: CropRegion,
) -> Option<(u32, u32, Vec<u8>)> {
    if src_w == 0 || src_h == 0 || region.cw == 0 || region.ch == 0 {
        return None;
    }
    if region.x0 >= src_w || region.y0 >= src_h {
        return None;
    }
    let expected_len = (src_w as usize).checked_mul(src_h as usize)?.checked_mul(4)?;
    if bgra.len() < expected_len {
        return None;
    }

    let cw = region.cw.min(src_w - region.x0);
    let ch = region.ch.min(src_h - region.y0);
    if cw == 0 || ch == 0 {
        return None;
    }

    let out_w = if region.out_w == 0 || region.out_w == region.cw {
        cw
    } else {
        region.out_w
    };
    let out_h = if region.out_h == 0 || region.out_h == region.ch {
        ch
    } else {
        region.out_h
    };
    let out_len = (out_w as usize).checked_mul(out_h as usize)?.checked_mul(4)?;
    if out_len > isize::MAX as usize {
        return None;
    }

    let pixels = area_average_crop(
        bgra,
        src_w,
        CropRegion {
            x0: region.x0,
            y0: region.y0,
            cw,
            ch,
            out_w,
            out_h,
            bottom_up: false,
        },
    );
    Some((out_w, out_h, pixels))
}

#[allow(dead_code)]
struct ScreenToolState {
    mode: ScreenToolMode,
    capture: CapturedMonitor,
    view_w: f32,
    view_h: f32,
    cursor_x: f32,
    cursor_y: f32,
    grid_cells: usize,
    drag_start: Option<(f32, f32)>,
    drag_end: Option<(f32, f32)>,
}

#[allow(dead_code)]
impl ScreenToolState {
    fn new(mode: ScreenToolMode, capture: CapturedMonitor, initial_cursor_dip: (f32, f32)) -> Self {
        let view_w = capture.width_px as f32 / capture.dpi_scale;
        let view_h = capture.height_px as f32 / capture.dpi_scale;
        Self {
            mode,
            capture,
            view_w,
            view_h,
            cursor_x: initial_cursor_dip.0.clamp(0.0, view_w),
            cursor_y: initial_cursor_dip.1.clamp(0.0, view_h),
            grid_cells: 11,
            drag_start: None,
            drag_end: None,
        }
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) {
        self.cursor_x = x.clamp(0.0, self.view_w);
        self.cursor_y = y.clamp(0.0, self.view_h);
        if matches!(
            self.mode,
            ScreenToolMode::RegionSnip | ScreenToolMode::TextExtract
        ) && self.drag_start.is_some()
        {
            self.drag_end = Some((self.cursor_x, self.cursor_y));
        }
    }

    fn on_mouse_down(&mut self, x: f32, y: f32) -> Option<ScreenToolResult> {
        self.cursor_x = x.clamp(0.0, self.view_w);
        self.cursor_y = y.clamp(0.0, self.view_h);
        match self.mode {
            ScreenToolMode::ColorPicker => {
                let (px, py) = self.cursor_pixel();
                let (r, g, b) = sample_pixel_rgb(
                    &self.capture.bgra,
                    self.capture.width_px,
                    self.capture.height_px,
                    px,
                    py,
                );
                let (hex, _) = format_hex_rgb(r, g, b);
                Some(ScreenToolResult::PickedColor { r, g, b, hex })
            }
            ScreenToolMode::RegionSnip | ScreenToolMode::TextExtract => {
                let pt = (self.cursor_x, self.cursor_y);
                self.drag_start = Some(pt);
                self.drag_end = Some(pt);
                None
            }
        }
    }

    fn on_mouse_up(&mut self, x: f32, y: f32) -> Option<ScreenToolResult> {
        self.cursor_x = x.clamp(0.0, self.view_w);
        self.cursor_y = y.clamp(0.0, self.view_h);
        if !matches!(
            self.mode,
            ScreenToolMode::RegionSnip | ScreenToolMode::TextExtract
        ) {
            return None;
        }
        let start = self.drag_start.take()?;
        self.drag_end = None;

        let rect = normalized_selection_rect(
            start,
            (self.cursor_x, self.cursor_y),
            self.view_w,
            self.view_h,
        );
        let x0 = (rect.left * self.capture.dpi_scale)
            .round()
            .clamp(0.0, self.capture.width_px as f32) as u32;
        let y0 = (rect.top * self.capture.dpi_scale)
            .round()
            .clamp(0.0, self.capture.height_px as f32) as u32;
        let x1 = (rect.right * self.capture.dpi_scale)
            .round()
            .clamp(0.0, self.capture.width_px as f32) as u32;
        let y1 = (rect.bottom * self.capture.dpi_scale)
            .round()
            .clamp(0.0, self.capture.height_px as f32) as u32;
        let cw = x1.saturating_sub(x0);
        let ch = y1.saturating_sub(y0);

        match self.mode {
            ScreenToolMode::RegionSnip => {
                if cw < 2 || ch < 2 {
                    return None;
                }
                let (dib_bytes, thumb_bgra, thumb_w, thumb_h) = crop_bgra_to_dib_and_thumb(
                    &self.capture.bgra,
                    self.capture.width_px,
                    self.capture.height_px,
                    x0,
                    y0,
                    cw,
                    ch,
                )?;
                let width = i32::from_le_bytes(dib_bytes[4..8].try_into().ok()?) as u32;
                let height = i32::from_le_bytes(dib_bytes[8..12].try_into().ok()?) as u32;

                Some(ScreenToolResult::CapturedSnip {
                    width,
                    height,
                    dib_bytes,
                    thumb_bgra,
                    thumb_w,
                    thumb_h,
                })
            }
            ScreenToolMode::TextExtract => {
                if cw < 4 || ch < 4 {
                    return None;
                }
                let (width, height, bgra) = crop_bgra_top_down(
                    &self.capture.bgra,
                    self.capture.width_px,
                    self.capture.height_px,
                    CropRegion {
                        x0,
                        y0,
                        cw,
                        ch,
                        out_w: cw,
                        out_h: ch,
                        bottom_up: false,
                    },
                )?;
                Some(ScreenToolResult::CapturedOcrRegion {
                    width,
                    height,
                    bgra,
                })
            }
            ScreenToolMode::ColorPicker => None,
        }
    }

    fn on_scroll(&mut self, delta: i16) {
        if delta == 0 || self.mode != ScreenToolMode::ColorPicker {
            return;
        }
        let idx = LOUPE_ZOOM_LEVELS
            .iter()
            .position(|&v| v == self.grid_cells)
            .unwrap_or(1);
        let next = if delta > 0 {
            (idx + LOUPE_ZOOM_LEVELS.len() - 1) % LOUPE_ZOOM_LEVELS.len()
        } else {
            (idx + 1) % LOUPE_ZOOM_LEVELS.len()
        };
        self.grid_cells = LOUPE_ZOOM_LEVELS[next];
    }

    fn on_key_down(&mut self, vk: u16) -> Option<ScreenToolResult> {
        if vk == VK_ESCAPE.0 {
            return Some(ScreenToolResult::Cancelled);
        }
        None
    }

    fn cursor_pixel(&self) -> (i32, i32) {
        dip_to_pixel(
            self.cursor_x,
            self.cursor_y,
            self.capture.dpi_scale,
            self.capture.width_px,
            self.capture.height_px,
        )
    }
}

#[allow(dead_code)]
pub struct ScreenToolOverlay {
    surface: CompositionSurface,
    desktop_bmp: ID2D1Bitmap1,
    state: ScreenToolState,
    fmt_hex: IDWriteTextFormat,
    fmt_rgb: IDWriteTextFormat,
    fmt_pill: IDWriteTextFormat,
    fmt_hint: IDWriteTextFormat,
}

#[allow(dead_code)]
impl ScreenToolOverlay {
    pub fn new(
        gfx: &GfxContext,
        hwnd: HWND,
        mode: ScreenToolMode,
        capture: CapturedMonitor,
        initial_cursor_dip: (f32, f32),
    ) -> windows::core::Result<Self> {
        let surface = CompositionSurface::new(
            gfx,
            hwnd,
            capture.width_px,
            capture.height_px,
            capture.dpi_scale,
        )?;
        let desktop_bmp = gfx.load_bitmap_from_bgra(
            &surface.dc,
            capture.width_px,
            capture.height_px,
            &capture.bgra,
        )?;

        Ok(Self {
            surface,
            desktop_bmp,
            state: ScreenToolState::new(mode, capture, initial_cursor_dip),
            fmt_hex: gfx.create_text_format(13.5, FontWeight::Bold, TextAlign::Left, false)?,
            fmt_rgb: gfx.create_text_format(10.0, FontWeight::Normal, TextAlign::Left, false)?,
            fmt_pill: gfx.create_text_format(11.5, FontWeight::SemiBold, TextAlign::Center, false)?,
            fmt_hint: gfx.create_text_format(12.5, FontWeight::SemiBold, TextAlign::Center, false)?,
        })
    }

    pub fn mode(&self) -> ScreenToolMode {
        self.state.mode
    }

    pub fn on_mouse_move(&mut self, x: f32, y: f32) {
        self.state.on_mouse_move(x, y);
    }

    pub fn on_mouse_down(&mut self, x: f32, y: f32) -> Option<ScreenToolResult> {
        self.state.on_mouse_down(x, y)
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32) -> Option<ScreenToolResult> {
        self.state.on_mouse_up(x, y)
    }

    pub fn on_right_click(&mut self) -> ScreenToolResult {
        ScreenToolResult::Cancelled
    }

    pub fn on_scroll(&mut self, delta: i16) {
        self.state.on_scroll(delta);
    }

    pub fn on_key_down(&mut self, vk: u16) -> Option<ScreenToolResult> {
        self.state.on_key_down(vk)
    }

    pub fn render(&mut self, _gfx: &GfxContext, cfg: &AppConfig) {
        let tokens = ThemeTokens::from_config(cfg);
        self.surface.begin_draw();

        let full_rect = rect_f(0.0, 0.0, self.state.view_w, self.state.view_h);
        unsafe {
            self.surface.dc.DrawBitmap(
                &self.desktop_bmp,
                Some(&full_rect),
                1.0,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
                None,
            );
        }

        match self.state.mode {
            ScreenToolMode::ColorPicker => self.render_color_picker(cfg, &tokens),
            ScreenToolMode::RegionSnip | ScreenToolMode::TextExtract => {
                self.render_region_snip(cfg, &tokens)
            }
        }

        self.surface.end_draw();
    }

    fn cursor_pixel(&self) -> (i32, i32) {
        self.state.cursor_pixel()
    }

    fn fill_rect(&self, rect: D2D_RECT_F, rgba: (f32, f32, f32, f32)) {
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return;
        }
        if let Some(brush) = self.surface.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                self.surface.dc.FillRectangle(&rect, &brush);
            }
        }
    }

    fn stroke_rect(&self, rect: D2D_RECT_F, width: f32, rgba: (f32, f32, f32, f32)) {
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return;
        }
        if let Some(brush) = self.surface.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                self.surface.dc.DrawRectangle(&rect, &brush, width, None);
            }
        }
    }

    fn draw_glass_card(&self, rect: D2D_RECT_F, radius: f32, cfg: &AppConfig, tokens: &ThemeTokens) {
        for i in (1..=4).rev() {
            let spread = i as f32 * 2.6;
            let y_off = i as f32 * 1.4;
            let alpha = 0.08 * (5 - i) as f32 / 4.0;
            self.surface.fill_rounded_rect(
                D2D_RECT_F {
                    left: rect.left - spread,
                    top: rect.top - spread * 0.4 + y_off,
                    right: rect.right + spread,
                    bottom: rect.bottom + spread + y_off,
                },
                radius + spread * 0.55,
                (0.0, 0.0, 0.0, alpha),
            );
        }

        let (fill, rim) = if cfg.is_liquid_glass() || tokens.is_liquid {
            let tint = cfg.glass_tint.clamp(0.50, 1.35);
            let alpha = (0.78 * tint).clamp(0.68, 0.92);
            ((0.05, 0.08, 0.14, alpha), tokens.recessed_rim)
        } else {
            let alpha = cfg.dock_opacity.clamp(0.42, 0.90).max(0.84);
            ((0.055, 0.058, 0.064, alpha), tokens.recessed_rim)
        };

        self.surface.fill_rounded_rect(rect, radius, fill);

        let rim_rect = D2D_RECT_F {
            left: rect.left + 0.5,
            top: rect.top + 0.5,
            right: rect.right - 0.5,
            bottom: rect.bottom - 0.5,
        };
        self.surface
            .stroke_rounded_rect(rim_rect, (radius - 0.5).max(0.0), 1.0, rim);
    }

    fn draw_crosshair(&self, x: f32, y: f32) {
        let arm = 10.0;
        let gap = 3.0;
        let dark = (0.04, 0.05, 0.08, 0.65);
        let light = (1.0, 1.0, 1.0, 0.90);

        // Dark outer arms for contrast over bright areas
        self.surface.draw_line(x - arm, y, x - gap, y, 2.2, dark);
        self.surface.draw_line(x + gap, y, x + arm, y, 2.2, dark);
        self.surface.draw_line(x, y - arm, x, y - gap, 2.2, dark);
        self.surface.draw_line(x, y + gap, x, y + arm, 2.2, dark);

        // Crisp inner white arms
        self.surface.draw_line(x - arm, y, x - gap, y, 1.1, light);
        self.surface.draw_line(x + gap, y, x + arm, y, 1.1, light);
        self.surface.draw_line(x, y - arm, x, y - gap, 1.1, light);
        self.surface.draw_line(x, y + gap, x, y + arm, 1.1, light);
    }

    fn render_color_picker(&self, cfg: &AppConfig, tokens: &ThemeTokens) {
        self.draw_crosshair(self.state.cursor_x, self.state.cursor_y);

        let card = loupe_card_rect(
            self.state.cursor_x,
            self.state.cursor_y,
            self.state.view_w,
            self.state.view_h,
        );
        let card_radius = if cfg.is_liquid_glass() || tokens.is_liquid {
            18.0
        } else {
            16.0
        };
        self.draw_glass_card(card, card_radius, cfg, tokens);

        let vp_pad_x = (LOUPE_W - LOUPE_VIEWPORT_SIZE) * 0.5;
        let vp_rect = rect_f(
            card.left + vp_pad_x,
            card.top + 12.0,
            LOUPE_VIEWPORT_SIZE,
            LOUPE_VIEWPORT_SIZE,
        );

        let (px, py) = self.cursor_pixel();
        let n = self.state.grid_cells.max(3);
        let half = (n / 2) as i32;
        let cell_sz = LOUPE_VIEWPORT_SIZE / n as f32;

        let clipped = self.surface.push_rounded_clip(vp_rect, 12.0);
        if let Some(brush) = self.surface.brush(1.0, 1.0, 1.0, 1.0) {
            for gy in 0..n {
                for gx in 0..n {
                    let (r, g, b) = sample_pixel_rgb(
                        &self.state.capture.bgra,
                        self.state.capture.width_px,
                        self.state.capture.height_px,
                        px + gx as i32 - half,
                        py + gy as i32 - half,
                    );
                    let cell_r = rect_f(
                        vp_rect.left + gx as f32 * cell_sz,
                        vp_rect.top + gy as f32 * cell_sz,
                        cell_sz + 0.35,
                        cell_sz + 0.35,
                    );
                    unsafe {
                        brush.SetColor(&D2D1_COLOR_F {
                            r: r as f32 / 255.0,
                            g: g as f32 / 255.0,
                            b: b as f32 / 255.0,
                            a: 1.0,
                        });
                        self.surface.dc.FillRectangle(&cell_r, &brush);
                    }
                }
            }
        }

        // Subtle 0.5px pixel gridlines
        let grid_col = (1.0, 1.0, 1.0, 0.11);
        for i in 1..n {
            let offset = i as f32 * cell_sz;
            self.surface.draw_line(
                vp_rect.left + offset,
                vp_rect.top,
                vp_rect.left + offset,
                vp_rect.bottom,
                0.5,
                grid_col,
            );
            self.surface.draw_line(
                vp_rect.left,
                vp_rect.top + offset,
                vp_rect.right,
                vp_rect.top + offset,
                0.5,
                grid_col,
            );
        }

        // Bright double-stroked center pixel reticle
        let center_cell = rect_f(
            vp_rect.left + half as f32 * cell_sz,
            vp_rect.top + half as f32 * cell_sz,
            cell_sz,
            cell_sz,
        );
        self.stroke_rect(
            D2D_RECT_F {
                left: center_cell.left - 0.5,
                top: center_cell.top - 0.5,
                right: center_cell.right + 0.5,
                bottom: center_cell.bottom + 0.5,
            },
            1.4,
            (0.03, 0.04, 0.07, 0.88),
        );
        self.stroke_rect(center_cell, 1.3, (1.0, 1.0, 1.0, 0.98));

        if clipped {
            self.surface.pop_rounded_clip();
        }
        self.surface
            .stroke_rounded_rect(vp_rect, 12.0, 1.0, tokens.recessed_rim);

        // Bottom strip: 22x22 circular swatch + bold #RRGGBB + muted rgb(R, G, B)
        let (cr, cg, cb) = sample_pixel_rgb(
            &self.state.capture.bgra,
            self.state.capture.width_px,
            self.state.capture.height_px,
            px,
            py,
        );
        let (hex_str, rgb_str) = format_hex_rgb(cr, cg, cb);

        let swatch_cx = card.left + vp_pad_x + 11.0;
        let swatch_cy = vp_rect.bottom + (card.bottom - vp_rect.bottom) * 0.5;
        self.surface.fill_ellipse(
            swatch_cx,
            swatch_cy,
            11.0,
            11.0,
            (cr as f32 / 255.0, cg as f32 / 255.0, cb as f32 / 255.0, 1.0),
        );
        self.surface
            .stroke_ellipse(swatch_cx, swatch_cy, 11.0, 11.0, 1.5, (1.0, 1.0, 1.0, 0.92));

        let text_left = card.left + vp_pad_x + 30.0;
        let text_right = card.right - 10.0;
        self.surface.draw_text(
            &hex_str,
            &self.fmt_hex,
            D2D_RECT_F {
                left: text_left,
                top: vp_rect.bottom + 7.0,
                right: text_right,
                bottom: vp_rect.bottom + 25.0,
            },
            tokens.text_primary,
        );
        self.surface.draw_text(
            &rgb_str,
            &self.fmt_rgb,
            D2D_RECT_F {
                left: text_left,
                top: vp_rect.bottom + 24.0,
                right: text_right,
                bottom: card.bottom - 6.0,
            },
            tokens.text_muted,
        );
    }

    fn render_region_snip(&self, cfg: &AppConfig, tokens: &ThemeTokens) {
        let veil = (0.03, 0.04, 0.07, 0.48);
        let is_ocr = self.state.mode == ScreenToolMode::TextExtract;

        let Some(start) = self.state.drag_start else {
            self.fill_rect(rect_f(0.0, 0.0, self.state.view_w, self.state.view_h), veil);
            self.draw_crosshair(self.state.cursor_x, self.state.cursor_y);

            let pill_w = 340.0f32.min((self.state.view_w - 24.0).max(180.0));
            let pill_h = 34.0;
            let pill_rect = rect_f((self.state.view_w - pill_w) * 0.5, 22.0, pill_w, pill_h);
            self.draw_glass_card(pill_rect, 17.0, cfg, tokens);
            let hint = if is_ocr {
                "Drag over text to extract offline  ·  Esc to cancel"
            } else {
                "Drag to snip to Clipboard & Shelf  ·  Esc to cancel"
            };
            self.surface.draw_text(
                hint,
                &self.fmt_hint,
                pill_rect,
                tokens.text_primary,
            );
            return;
        };

        let end = self
            .state
            .drag_end
            .unwrap_or((self.state.cursor_x, self.state.cursor_y));
        let sel = normalized_selection_rect(start, end, self.state.view_w, self.state.view_h);

        // 4 outer veil bands leaving the interior 100% crystal clear
        self.fill_rect(
            D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: self.state.view_w,
                bottom: sel.top,
            },
            veil,
        );
        self.fill_rect(
            D2D_RECT_F {
                left: 0.0,
                top: sel.bottom,
                right: self.state.view_w,
                bottom: self.state.view_h,
            },
            veil,
        );
        self.fill_rect(
            D2D_RECT_F {
                left: 0.0,
                top: sel.top,
                right: sel.left,
                bottom: sel.bottom,
            },
            veil,
        );
        self.fill_rect(
            D2D_RECT_F {
                left: sel.right,
                top: sel.top,
                right: self.state.view_w,
                bottom: sel.bottom,
            },
            veil,
        );

        let sel_w = sel.right - sel.left;
        let sel_h = sel.bottom - sel.top;
        if sel_w >= 1.0 && sel_h >= 1.0 {
            let border = if is_ocr {
                (0.98, 0.78, 0.34, 0.95)
            } else {
                (0.94, 0.95, 0.98, 0.96)
            };
            self.stroke_rect(sel, 1.5, border);

            // Subtle 4px corner accent ticks
            let tick = 4.0f32.min(sel_w * 0.4).min(sel_h * 0.4);
            let accent = if is_ocr {
                (0.98, 0.78, 0.34, 1.0)
            } else {
                (1.0, 1.0, 1.0, 1.0)
            };
            let w_tick = 2.2;
            // Top-left
            self.surface.draw_line(sel.left, sel.top, sel.left + tick, sel.top, w_tick, accent);
            self.surface.draw_line(sel.left, sel.top, sel.left, sel.top + tick, w_tick, accent);
            // Top-right
            self.surface.draw_line(sel.right - tick, sel.top, sel.right, sel.top, w_tick, accent);
            self.surface.draw_line(sel.right, sel.top, sel.right, sel.top + tick, w_tick, accent);
            // Bottom-left
            self.surface.draw_line(sel.left, sel.bottom, sel.left + tick, sel.bottom, w_tick, accent);
            self.surface.draw_line(sel.left, sel.bottom - tick, sel.left, sel.bottom, w_tick, accent);
            // Bottom-right
            self.surface.draw_line(sel.right - tick, sel.bottom, sel.right, sel.bottom, w_tick, accent);
            self.surface.draw_line(sel.right, sel.bottom - tick, sel.right, sel.bottom, w_tick, accent);

            // Floating dark-glass W × H pill
            let px_w = (sel_w * self.state.capture.dpi_scale).round().max(1.0) as u32;
            let px_h = (sel_h * self.state.capture.dpi_scale).round().max(1.0) as u32;
            let label = format!("{px_w} × {px_h}");
            let pill_w = (label.len() as f32 * 7.5 + 22.0).max(76.0);
            let pill_h = 24.0;
            let pill_x = sel
                .left
                .clamp(8.0, (self.state.view_w - pill_w - 8.0).max(8.0));
            let pill_y = if sel.top >= pill_h + 10.0 {
                sel.top - pill_h - 6.0
            } else {
                (sel.top + 8.0).min((self.state.view_h - pill_h - 8.0).max(0.0))
            };
            let pill_rect = rect_f(pill_x, pill_y, pill_w, pill_h);
            self.draw_glass_card(pill_rect, 12.0, cfg, tokens);
            self.surface
                .draw_text(&label, &self.fmt_pill, pill_rect, tokens.text_primary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_hex_rgb_uses_uppercase_hex() {
        assert_eq!(
            format_hex_rgb(10, 171, 255),
            ("#0AABFF".to_string(), "rgb(10, 171, 255)".to_string())
        );
        assert_eq!(
            format_hex_rgb(0, 0, 0),
            ("#000000".to_string(), "rgb(0, 0, 0)".to_string())
        );
    }

    #[test]
    fn sample_pixel_rgb_clamps_to_bounds() {
        // 2x2 BGRA: (0,0)=Red, (1,0)=Green, (0,1)=Blue, (1,1)=White
        let bgra = vec![
            0, 0, 255, 255, // (0,0) R=255
            0, 255, 0, 255, // (1,0) G=255
            255, 0, 0, 255, // (0,1) B=255
            255, 255, 255, 255, // (1,1) White
        ];
        assert_eq!(sample_pixel_rgb(&bgra, 2, 2, -10, -5), (255, 0, 0));
        assert_eq!(sample_pixel_rgb(&bgra, 2, 2, 99, 0), (0, 255, 0));
        assert_eq!(sample_pixel_rgb(&bgra, 2, 2, 0, 99), (0, 0, 255));
        assert_eq!(sample_pixel_rgb(&bgra, 2, 2, 99, 99), (255, 255, 255));
        assert_eq!(sample_pixel_rgb(&[], 0, 0, 0, 0), (0, 0, 0));
    }

    #[test]
    fn loupe_card_rect_offsets_and_flips_at_edges() {
        let normal = loupe_card_rect(400.0, 300.0, 1920.0, 1080.0);
        assert_eq!(normal.left, 422.0);
        assert_eq!(normal.top, 322.0);
        assert_eq!(normal.right - normal.left, LOUPE_W);
        assert_eq!(normal.bottom - normal.top, LOUPE_H);

        let right_edge = loupe_card_rect(1900.0, 300.0, 1920.0, 1080.0);
        assert!(right_edge.right <= 1920.0);
        assert!(right_edge.left < 1900.0);

        let bottom_edge = loupe_card_rect(400.0, 1060.0, 1920.0, 1080.0);
        assert!(bottom_edge.bottom <= 1080.0);
        assert!(bottom_edge.top < 1060.0);

        let corner = loupe_card_rect(1919.0, 1079.0, 1920.0, 1080.0);
        assert!(corner.left >= 0.0 && corner.top >= 0.0);
        assert!(corner.right <= 1920.0 && corner.bottom <= 1080.0);
    }

    #[test]
    fn normalized_selection_rect_handles_reverse_drag_and_clamping() {
        let r = normalized_selection_rect((500.0, 400.0), (-20.0, 1200.0), 1920.0, 1080.0);
        assert_eq!(r.left, 0.0);
        assert_eq!(r.top, 400.0);
        assert_eq!(r.right, 500.0);
        assert_eq!(r.bottom, 1080.0);
    }

    #[test]
    fn crop_bgra_to_dib_and_thumb_builds_bottom_up_dib_and_aspect_thumb() {
        // 4x4 top-down source; crop 2x2 at (1,1)
        // Row 1 col 1..3 = (B=10, G=20, R=30), (B=40, G=50, R=60)
        // Row 2 col 1..3 = (B=70, G=80, R=90), (B=100, G=110, R=120)
        let mut src = vec![0u8; 4 * 4 * 4];
        let set_px = |buf: &mut [u8], x: usize, y: usize, b: u8, g: u8, r: u8| {
            let idx = (y * 4 + x) * 4;
            buf[idx] = b;
            buf[idx + 1] = g;
            buf[idx + 2] = r;
            buf[idx + 3] = 0; // intentionally 0 to verify alpha=255 enforcement
        };
        set_px(&mut src, 1, 1, 10, 20, 30);
        set_px(&mut src, 2, 1, 40, 50, 60);
        set_px(&mut src, 1, 2, 70, 80, 90);
        set_px(&mut src, 2, 2, 100, 110, 120);

        let (dib, thumb, tw, th) = crop_bgra_to_dib_and_thumb(&src, 4, 4, 1, 1, 2, 2).unwrap();
        assert_eq!(dib.len(), 40 + 2 * 2 * 4);
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[12..14].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(dib[16..20].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(dib[20..24].try_into().unwrap()), 16);

        // Bottom-up DIB: first row in DIB is top-down row 2 -> (70,80,90,255), (100,110,120,255)
        assert_eq!(&dib[40..48], &[70, 80, 90, 255, 100, 110, 120, 255]);
        // Second row in DIB is top-down row 1 -> (10,20,30,255), (40,50,60,255)
        assert_eq!(&dib[48..56], &[10, 20, 30, 255, 40, 50, 60, 255]);

        assert_eq!((tw, th), (2, 2));
        assert_eq!(thumb.len(), 16);
        assert_eq!(&thumb[0..8], &[10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn crop_bgra_to_dib_and_thumb_preserves_aspect_and_caps_4k_under_16mib() {
        let w = 3840u32;
        let h = 2160u32;
        let src = vec![128u8; (w as usize) * (h as usize) * 4];
        let (dib, thumb, tw, th) = crop_bgra_to_dib_and_thumb(&src, w, h, 0, 0, w, h).unwrap();

        assert!(dib.len() <= MAX_SNIP_DIB_BYTES);
        let out_w = i32::from_le_bytes(dib[4..8].try_into().unwrap()) as u32;
        let out_h = i32::from_le_bytes(dib[8..12].try_into().unwrap()) as u32;
        assert!(out_w < w && out_h < h);
        assert_eq!(dib.len(), 40 + (out_w as usize) * (out_h as usize) * 4);

        assert_eq!(tw, 44);
        assert_eq!(th, 25);
        assert_eq!(thumb.len(), (tw as usize) * (th as usize) * 4);
        assert!(thumb.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
    }

    #[test]
    fn dip_to_pixel_round_trips_fractional_dpi_scales_without_drift() {
        for dpi in [1.25f32, 1.5, 1.75] {
            for px in 0..1920i32 {
                let dip_x = px as f32 / dpi;
                let dip_y = (px.min(1079)) as f32 / dpi;
                let (rx, ry) = dip_to_pixel(dip_x, dip_y, dpi, 1920, 1080);
                assert_eq!(rx, px, "x drift at dpi={dpi} px={px}");
                assert_eq!(ry, px.min(1079), "y drift at dpi={dpi} py={}", px.min(1079));
            }
        }
        assert_eq!(dip_to_pixel(-10.0, 9999.0, 1.5, 1920, 1080), (0, 1079));
    }

    #[test]
    fn crop_bgra_top_down_preserves_pixel_order_alpha_and_clamps_bounds() {
        let mut src = vec![0u8; 4 * 4 * 4];
        for y in 0..4u32 {
            for x in 0..4u32 {
                let idx = ((y * 4 + x) * 4) as usize;
                src[idx] = (x * 10 + y) as u8;
                src[idx + 1] = (y * 20 + x) as u8;
                src[idx + 2] = (x + y + 100) as u8;
                src[idx + 3] = 0; // verify alpha=255 enforcement
            }
        }

        // Exact top-down 2x2 crop from (1, 1)
        let (w, h, out) = crop_bgra_top_down(
            &src,
            4,
            4,
            CropRegion {
                x0: 1,
                y0: 1,
                cw: 2,
                ch: 2,
                out_w: 2,
                out_h: 2,
                bottom_up: true, // must still return top-down!
            },
        )
        .unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            out,
            vec![
                11, 21, 102, 255, // (1,1)
                21, 22, 103, 255, // (2,1)
                12, 41, 103, 255, // (1,2)
                22, 42, 104, 255, // (2,2)
            ]
        );

        // Partial out-of-bounds clamps to source edge
        let (cw, ch, clamped) = crop_bgra_top_down(
            &src,
            4,
            4,
            CropRegion {
                x0: 2,
                y0: 3,
                cw: 10,
                ch: 10,
                out_w: 10,
                out_h: 10,
                bottom_up: false,
            },
        )
        .unwrap();
        assert_eq!((cw, ch), (2, 1));
        assert_eq!(
            clamped,
            vec![
                23, 62, 105, 255, // (2,3)
                33, 63, 106, 255, // (3,3)
            ]
        );

        // Origin completely out of bounds returns None
        assert!(crop_bgra_top_down(
            &src,
            4,
            4,
            CropRegion {
                x0: 4,
                y0: 0,
                cw: 1,
                ch: 1,
                out_w: 1,
                out_h: 1,
                bottom_up: false,
            }
        )
        .is_none());
    }

    #[test]
    fn text_extract_drag_release_emits_captured_ocr_region() {
        let w = 12u32;
        let h = 10u32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                bgra[idx] = x as u8;
                bgra[idx + 1] = y as u8;
                bgra[idx + 2] = 200;
                bgra[idx + 3] = 255;
            }
        }
        let capture = CapturedMonitor {
            origin_x: 0,
            origin_y: 0,
            width_px: w,
            height_px: h,
            dpi_scale: 1.0,
            bgra,
        };
        let mut state = ScreenToolState::new(ScreenToolMode::TextExtract, capture, (0.0, 0.0));

        // Too-small (< 4x4) drag is ignored
        assert!(state.on_mouse_down(1.0, 1.0).is_none());
        state.on_mouse_move(3.0, 4.0);
        assert!(state.on_mouse_up(3.0, 4.0).is_none());

        // >= 4x4 drag emits CapturedOcrRegion with top-down BGRA
        assert!(state.on_mouse_down(2.0, 1.0).is_none());
        state.on_mouse_move(7.0, 6.0);
        let res = state.on_mouse_up(7.0, 6.0).unwrap();
        match res {
            ScreenToolResult::CapturedOcrRegion { width, height, bgra } => {
                assert_eq!((width, height), (5, 5));
                assert_eq!(bgra.len(), 5 * 5 * 4);
                // First pixel is (2, 1), last pixel is (6, 5)
                assert_eq!(&bgra[0..4], &[2, 1, 200, 255]);
                let last = bgra.len() - 4;
                assert_eq!(&bgra[last..], &[6, 5, 200, 255]);
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }
}
