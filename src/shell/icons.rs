use windows::core::PCWSTR;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHFILEINFOW,
    SHGFI_ICON, SHGFI_LARGEICON, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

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
    let has_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
    if !has_alpha {
        for px in pixels.chunks_exact_mut(4) {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                px[3] = 255;
            }
        }
    } else {
        for px in pixels.chunks_exact_mut(4) {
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
