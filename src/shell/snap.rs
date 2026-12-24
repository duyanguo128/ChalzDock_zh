use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    IsWindow, IsWindowVisible, IsZoomed, SetWindowPos, ShowWindowAsync, GWL_EXSTYLE, GWL_STYLE,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SW_MAXIMIZE, SW_RESTORE, WS_EX_TOOLWINDOW,
    WS_THICKFRAME,
};
use windows_core::Owned;

use super::taskbar::window_class_name;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapZone {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
    MaximizeToggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapError {
    NotSnappable,
    AccessDenied,
    Failed,
}

fn snap_error(error: windows_core::Error) -> SnapError {
    if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
        SnapError::AccessDenied
    } else {
        SnapError::Failed
    }
}

pub fn compute_snap_target_rect(work: RECT, zone: SnapZone) -> Option<RECT> {
    use SnapZone::*;

    let width = work.right.checked_sub(work.left)?;
    let height = work.bottom.checked_sub(work.top)?;
    if width <= 0 || height <= 0 {
        return None;
    }
    let mid_x = work.left + width / 2;
    let mid_y = work.top + height / 2;
    let mut target = work;
    match zone {
        MaximizeToggle => return None,
        Center => {
            let w = ((i64::from(width) * 70 / 100) as i32).max(160).min(width);
            let h = ((i64::from(height) * 75 / 100) as i32).max(100).min(height);
            target.left += (width - w) / 2;
            target.top += (height - h) / 2;
            target.right = target.left + w;
            target.bottom = target.top + h;
        }
        LeftHalf => target.right = mid_x,
        RightHalf => target.left = mid_x,
        TopHalf => target.bottom = mid_y,
        BottomHalf => target.top = mid_y,
        TopLeft => {
            target.right = mid_x;
            target.bottom = mid_y;
        }
        TopRight => {
            target.left = mid_x;
            target.bottom = mid_y;
        }
        BottomLeft => {
            target.right = mid_x;
            target.top = mid_y;
        }
        BottomRight => {
            target.left = mid_x;
            target.top = mid_y;
        }
    }
    Some(target)
}

pub fn compute_compensated_snap_rect(target: RECT, win_rect: RECT, ext_rect: RECT) -> RECT {
    const MAX_DWM_BORDER_PX: i64 = 64;
    if win_rect.right <= win_rect.left
        || win_rect.bottom <= win_rect.top
        || ext_rect.right <= ext_rect.left
        || ext_rect.bottom <= ext_rect.top
    {
        return target;
    }
    let left_border = i64::from(ext_rect.left) - i64::from(win_rect.left);
    let top_border = i64::from(ext_rect.top) - i64::from(win_rect.top);
    let right_border = i64::from(win_rect.right) - i64::from(ext_rect.right);
    let bottom_border = i64::from(win_rect.bottom) - i64::from(ext_rect.bottom);
    if !(0..=MAX_DWM_BORDER_PX).contains(&left_border)
        || !(0..=MAX_DWM_BORDER_PX).contains(&top_border)
        || !(0..=MAX_DWM_BORDER_PX).contains(&right_border)
        || !(0..=MAX_DWM_BORDER_PX).contains(&bottom_border)
    {
        return target;
    }
    RECT {
        left: target.left.saturating_sub(left_border as i32),
        top: target.top.saturating_sub(top_border as i32),
        right: target.right.saturating_add(right_border as i32),
        bottom: target.bottom.saturating_add(bottom_border as i32),
    }
}

fn eligible_frame(class: &str, style: u32, ex_style: u32) -> bool {
    !matches!(
        class,
        "" | "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "Windows.UI.Core.CoreWindow"
    ) && style & WS_THICKFRAME.0 != 0
        && ex_style & WS_EX_TOOLWINDOW.0 == 0
}

pub fn is_snappable_window(hwnd: HWND, own_hwnds: &[HWND]) -> bool {
    if hwnd.0.is_null() || own_hwnds.contains(&hwnd) {
        return false;
    }
    unsafe {
        if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        eligible_frame(
            &window_class_name(hwnd),
            GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
        )
    }
}

fn process_is_elevated(process: HANDLE) -> windows_core::Result<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let token = Owned::new(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0;
        GetTokenInformation(
            *token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )?;
        Ok(elevation.TokenIsElevated != 0)
    }
}

/// Treat access-denied targets as protected even if we cannot inspect their token.
pub fn is_window_elevated_above_self(hwnd: HWND) -> bool {
    static SELF_ELEVATED: OnceLock<bool> = OnceLock::new();
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let target = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map(|handle| Owned::new(handle))
            .and_then(|process| process_is_elevated(*process));
        match target {
            Ok(elevated) => {
                elevated
                    && !*SELF_ELEVATED
                        .get_or_init(|| process_is_elevated(GetCurrentProcess()).unwrap_or(false))
            }
            Err(error) => error.code() == ERROR_ACCESS_DENIED.to_hresult(),
        }
    }
}

/// Restore before measuring the visible frame, then queue placement without raising it.
pub fn snap_window(hwnd: HWND, zone: SnapZone, own_hwnds: &[HWND]) -> Result<(), SnapError> {
    if !is_snappable_window(hwnd, own_hwnds) {
        return Err(SnapError::NotSnappable);
    }
    unsafe {
        if IsHungAppWindow(hwnd).as_bool() {
            return Err(SnapError::Failed);
        }
        if is_window_elevated_above_self(hwnd) {
            return Err(SnapError::AccessDenied);
        }
        let zoomed = IsZoomed(hwnd).as_bool();
        if zone == SnapZone::MaximizeToggle {
            let command = if zoomed { SW_RESTORE } else { SW_MAXIMIZE };
            return ShowWindowAsync(hwnd, command).ok().map_err(snap_error);
        }
        let was_iconic = IsIconic(hwnd).as_bool();
        if was_iconic || zoomed {
            ShowWindowAsync(hwnd, SW_RESTORE).ok().map_err(snap_error)?;
            let deadline = Instant::now() + Duration::from_millis(60);
            while (IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool())
                && Instant::now() < deadline
            {
                if IsHungAppWindow(hwnd).as_bool() {
                    return Err(SnapError::Failed);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info)
            .ok()
            .map_err(snap_error)?;
        let target = compute_snap_target_rect(info.rcWork, zone).ok_or(SnapError::Failed)?;
        let snap = if !IsIconic(hwnd).as_bool() && !IsZoomed(hwnd).as_bool() {
            let mut win_rect = RECT::default();
            let mut ext_rect = RECT::default();
            if GetWindowRect(hwnd, &mut win_rect).is_ok()
                && DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut ext_rect as *mut RECT).cast(),
                    std::mem::size_of::<RECT>() as u32,
                )
                .is_ok()
            {
                compute_compensated_snap_rect(target, win_rect, ext_rect)
            } else {
                target
            }
        } else {
            target
        };
        SetWindowPos(
            hwnd,
            HWND::default(),
            snap.left,
            snap.top,
            (snap.right - snap.left).max(1),
            (snap.bottom - snap.top).max(1),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
        .map_err(snap_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_APPWINDOW;
    use SnapZone::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn halves_and_quadrants_share_exact_seams_on_offset_monitors() {
        for (work, x, y) in [
            (rect(0, 0, 1920, 1040), 960, 520),
            (rect(-1921, -1081, 0, -40), -961, -561),
            (rect(2020, 33, 3385, 800), 2702, 416),
        ] {
            let (l, t, r, b) = (work.left, work.top, work.right, work.bottom);
            for (zone, expected) in [
                (LeftHalf, rect(l, t, x, b)),
                (RightHalf, rect(x, t, r, b)),
                (TopHalf, rect(l, t, r, y)),
                (BottomHalf, rect(l, y, r, b)),
                (TopLeft, rect(l, t, x, y)),
                (TopRight, rect(x, t, r, y)),
                (BottomLeft, rect(l, y, x, b)),
                (BottomRight, rect(x, y, r, b)),
            ] {
                assert_eq!(
                    compute_snap_target_rect(work, zone),
                    Some(expected),
                    "{zone:?}"
                );
            }
        }
    }

    #[test]
    fn center_is_proportional_and_bounded_even_on_tiny_work_areas() {
        for (work, expected) in [
            (rect(-1920, 40, 0, 1080), rect(-1632, 170, -288, 950)),
            (rect(2000, -801, 3001, 0), rect(2150, -701, 2850, -101)),
            (rect(-25, 3, 25, 8), rect(-25, 3, 25, 8)),
            (rect(3, 4, 4, 5), rect(3, 4, 4, 5)),
        ] {
            assert_eq!(compute_snap_target_rect(work, Center), Some(expected));
        }
        assert_eq!(compute_snap_target_rect(RECT::default(), Center), None);
        assert_eq!(
            compute_snap_target_rect(rect(0, 0, 800, 600), MaximizeToggle),
            None
        );
    }

    #[test]
    fn compensation_expands_each_edge_by_its_invisible_border() {
        let target = rect(-960, 40, 0, 1080);
        let outer = rect(10, 10, 400, 300);
        assert_eq!(compute_compensated_snap_rect(target, outer, outer), target);
        assert_eq!(
            compute_compensated_snap_rect(target, outer, rect(17, 12, 392, 291)),
            rect(-967, 38, 8, 1089)
        );
    }

    #[test]
    fn compensation_validates_border_deltas_and_preserves_large_negative_virtual_coords() {
        let target = rect(0, 0, 960, 1040);
        let outer = rect(10, 10, 400, 300);
        let visible = rect(17, 10, 393, 293);
        // Invalid/zero-area or displaced/stale measurements must fall back to target
        for invalid in [
            rect(-32000, -32000, -31900, -31900),
            rect(10, 10, 10, 300),
            rect(10, 10, 400, 9),
            rect(200, 200, 600, 500), // displaced from `visible` (negative/oversized deltas)
        ] {
            assert_eq!(
                compute_compensated_snap_rect(target, invalid, visible),
                target
            );
        }
        // Invalid or displaced ext_rect (negative border or > 64px border) falls back to target
        for invalid_ext in [
            rect(17, 10, 16, 293),
            rect(17, 10, 393, 10),
            rect(5, 10, 393, 293),   // negative left_border
            rect(17, 10, 405, 293),  // negative right_border
            rect(80, 10, 393, 293),  // left_border = 70 > 64
            rect(17, 10, 320, 293),  // right_border = 80 > 64
        ] {
            assert_eq!(
                compute_compensated_snap_rect(target, outer, invalid_ext),
                target
            );
        }
        // Legitimate large negative virtual-desktop coordinates beyond -16000 must still compensate
        assert_eq!(
            compute_compensated_snap_rect(
                target,
                rect(-20000, -18000, -19600, -17700),
                rect(-19993, -18000, -19607, -17707)
            ),
            rect(-7, 0, 967, 1047)
        );
    }

    #[test]
    fn rejects_null_and_own_handles_before_placement() {
        let own = HWND(std::ptr::dangling_mut());
        assert!(!is_window_elevated_above_self(HWND::default()));
        assert!(!is_snappable_window(HWND::default(), &[]));
        assert!(!is_snappable_window(own, &[own]));
        assert_eq!(
            snap_window(own, MaximizeToggle, &[own]),
            Err(SnapError::NotSnappable)
        );
    }

    #[test]
    fn excludes_shell_classes_fixed_frames_and_all_tool_windows() {
        let style = WS_THICKFRAME.0;
        for class in [
            "",
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "Windows.UI.Core.CoreWindow",
        ] {
            assert!(!eligible_frame(class, style, 0));
        }
        assert!(!eligible_frame("Editor", 0, 0));
        assert!(!eligible_frame("Editor", style, WS_EX_TOOLWINDOW.0));
        assert!(!eligible_frame(
            "Editor",
            style,
            WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0
        ));
        assert!(eligible_frame("Editor", style, WS_EX_APPWINDOW.0));
        assert!(eligible_frame("Editor", style, 0));
    }

    #[test]
    fn distinguishes_access_denied_from_other_placement_failures() {
        assert_eq!(
            snap_error(windows_core::Error::from_hresult(
                ERROR_ACCESS_DENIED.to_hresult()
            )),
            SnapError::AccessDenied
        );
        assert_eq!(
            snap_error(windows_core::Error::from_hresult(
                windows::Win32::Foundation::E_FAIL
            )),
            SnapError::Failed
        );
    }
}
