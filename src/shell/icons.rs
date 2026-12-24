use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDIBits, GetObjectW,
    SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHFILEINFOW,
    SHGFI_ICON, SHGFI_LARGEICON, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CopyIcon, DestroyIcon, DrawIconEx, GetClassLongPtrW, GetIconInfo, IsHungAppWindow,
    SendMessageTimeoutW, DI_MASK, DI_NORMAL, GCLP_HICON, GCLP_HICONSM, HICON, ICONINFO, ICON_BIG,
    ICON_SMALL, ICON_SMALL2, SMTO_ABORTIFHUNG, WM_GETICON,
};

/// Raw premultiplied BGRA bitmap extracted from Windows Shell (safe to pass across threads).
#[derive(Clone)]
pub struct RawIcon {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Extracts a high-res 64x64 premultiplied BGRA icon from any file path, `.lnk`, `.exe`,
/// `shell:AppsFolder\<AUMID>`, or shell CLSID (e.g. Recycle Bin).
pub fn extract_icon(parsing_name: &str, size: i32) -> Option<RawIcon> {
    if let Some(icon) = extract_via_shell_item(parsing_name, size) {
        return Some(icon);
    }
    extract_via_shgetfileinfo(parsing_name)
}

fn extract_via_shell_item(parsing_name: &str, size: i32) -> Option<RawIcon> {
    let wide: Vec<u16> = parsing_name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let hbmp = item
            .GetImage(
                SIZE { cx: size, cy: size },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        let res = hbitmap_to_bgra(hbmp);
        let _ = DeleteObject(hbmp);
        res
    }
}

fn extract_via_shgetfileinfo(path: &str) -> Option<RawIcon> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let ret = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            Default::default(),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ret == 0 || sfi.hIcon.0.is_null() {
            return None;
        }
        let mut info = ICONINFO::default();
        let ok = GetIconInfo(sfi.hIcon, &mut info).is_ok();
        let res = if ok && !info.hbmColor.0.is_null() {
            hbitmap_to_bgra(info.hbmColor)
        } else {
            None
        };
        if !info.hbmColor.0.is_null() {
            let _ = DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.0.is_null() {
            let _ = DeleteObject(info.hbmMask);
        }
        let _ = DestroyIcon(sfi.hIcon);
        res
    }
}

unsafe fn hbitmap_to_bgra(hbmp: HBITMAP) -> Option<RawIcon> {
    let mut bm = BITMAP::default();
    if GetObjectW(
        hbmp,
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut _ as *mut _),
    ) == 0
    {
        return None;
    }
    let w = bm.bmWidth.max(0) as u32;
    let h = bm.bmHeight.unsigned_abs();
    if w == 0 || h == 0 || w > 512 || h > 512 {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let hdc = CreateCompatibleDC(None);
    let lines = GetDIBits(
        hdc,
        hbmp,
        0,
        h,
        Some(pixels.as_mut_ptr() as *mut _),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(hdc);
    if lines == 0 {
        return None;
    }

    // Ensure premultiplied alpha for Direct2D (if all alpha bytes are 0, treat as opaque)
    let has_alpha = pixels.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
    if !has_alpha {
        for px in pixels.as_chunks_mut::<4>().0 {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                px[3] = 255;
            }
        }
    } else {
        for px in pixels.as_chunks_mut::<4>().0 {
            let a = px[3] as u16;
            if a < 255 {
                px[0] = ((px[0] as u16 * a) / 255) as u8;
                px[1] = ((px[1] as u16 * a) / 255) as u8;
                px[2] = ((px[2] as u16 * a) / 255) as u8;
            }
        }
    }

    Some(RawIcon {
        width: w,
        height: h,
        bgra: pixels,
    })
}

pub const RECYCLE_BIN_SHELL: &str = "shell:::{645FF040-5081-101B-9F08-00AA002F954E}";

/// Fallback icon extraction directly from a live HWND (`WM_GETICON` + `GetClassLongPtrW`),
/// rendered to a premultiplied 64x64 BGRA DIBSection with full GDI / `DestroyIcon` cleanup.
pub fn extract_window_icon(hwnd: HWND) -> Option<RawIcon> {
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        let borrowed = query_window_hicon(hwnd)?;
        // CopyIcon validates the handle and gives us an owned HICON so we never destroy the window's icon.
        let owned = CopyIcon(borrowed).ok()?;
        let res = hicon_to_bgra(owned, 64);
        let _ = DestroyIcon(owned);
        res
    }
}

unsafe fn query_window_hicon(hwnd: HWND) -> Option<HICON> {
    if !IsHungAppWindow(hwnd).as_bool() {
        for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            let mut raw_res: usize = 0;
            let ok = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                25,
                Some(&mut raw_res),
            );
            if ok.0 != 0 && raw_res != 0 {
                return Some(HICON(raw_res as *mut std::ffi::c_void));
            }
        }
    }
    for index in [GCLP_HICON, GCLP_HICONSM] {
        let raw = GetClassLongPtrW(hwnd, index);
        if raw != 0 {
            return Some(HICON(raw as *mut std::ffi::c_void));
        }
    }
    None
}

unsafe fn render_hicon_dib(hicon: HICON, size: i32, flags: u32, fill_byte: u8) -> Option<Vec<u8>> {
    if size <= 0 || size > 512 {
        return None;
    }
    let w = size as u32;
    let h = size as u32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let hdc = CreateCompatibleDC(None);
    if hdc.is_invalid() {
        return None;
    }
    let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(hdc);
        return None;
    };
    if hbmp.is_invalid() || bits_ptr.is_null() {
        if !hbmp.is_invalid() {
            let _ = DeleteObject(hbmp);
        }
        let _ = DeleteDC(hdc);
        return None;
    }

    let byte_len = (w * h * 4) as usize;
    std::ptr::write_bytes(bits_ptr as *mut u8, fill_byte, byte_len);

    let old_obj = SelectObject(hdc, hbmp);
    let draw_ok = DrawIconEx(
        hdc,
        0,
        0,
        hicon,
        size,
        size,
        0,
        None,
        windows::Win32::UI::WindowsAndMessaging::DI_FLAGS(flags),
    )
    .is_ok();
    let _ = GdiFlush();

    let pixels = if draw_ok {
        let slice = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len);
        Some(slice.to_vec())
    } else {
        None
    };

    if !old_obj.is_invalid() {
        let _ = SelectObject(hdc, old_obj);
    }
    let _ = DeleteObject(hbmp);
    let _ = DeleteDC(hdc);
    pixels
}

unsafe fn hicon_to_bgra(hicon: HICON, size: i32) -> Option<RawIcon> {
    let mut pixels = render_hicon_dib(hicon, size, DI_NORMAL.0, 0x00)?;
    let has_alpha = pixels.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
    if has_alpha {
        let needs_premultiply = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > px[3] || px[1] > px[3] || px[2] > px[3]);
        if needs_premultiply {
            for px in pixels.as_chunks_mut::<4>().0 {
                let a = px[3] as u16;
                if a < 255 {
                    px[0] = ((px[0] as u16 * a) / 255) as u8;
                    px[1] = ((px[1] as u16 * a) / 255) as u8;
                    px[2] = ((px[2] as u16 * a) / 255) as u8;
                }
            }
        }
    } else if let Some(mask) = render_hicon_dib(hicon, size, DI_MASK.0, 0xFF) {
        for (px, m) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask.as_chunks::<4>().0)
        {
            if m[0] == 0 && m[1] == 0 && m[2] == 0 {
                px[3] = 255;
            } else {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
                px[3] = 0;
            }
        }
    } else {
        for px in pixels.as_chunks_mut::<4>().0 {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                px[3] = 255;
            }
        }
    }

    if !pixels.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
        return None;
    }

    Some(RawIcon {
        width: size as u32,
        height: size as u32,
        bgra: pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_window_icon_returns_none_for_null_hwnd() {
        assert!(extract_window_icon(HWND::default()).is_none());
    }
}
