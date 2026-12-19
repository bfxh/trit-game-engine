//! Embeds the separate 3D viewport process window into the editor host window.
//!
//! The editor host (`trit-studio`) and the viewport renderer
//! (`trit-studio-viewport`) are two OS processes. On Windows the host parents
//! the viewport's native window into its own client area with `SetParent` and
//! keeps it positioned over the viewport rectangle with `SetWindowPos`.
//! Other platforms keep the viewport as a separate top-level window.

/// Parents `child` under `host` and converts it into a borderless child window.
/// Returns `true` when the embedding call chain succeeded.
#[cfg(windows)]
pub fn embed_child(host: isize, child: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SWP_SHOWWINDOW, SetParent, SetWindowLongPtrW, SetWindowPos, WS_BORDER,
        WS_CAPTION, WS_CHILD, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
        WS_VISIBLE,
    };
    if host == 0 || child == 0 {
        return false;
    }
    // SAFETY: both handles were produced by winit for live windows owned by
    // this session; the call only updates Win32 window metadata.
    unsafe {
        let style = GetWindowLongPtrW(child, GWL_STYLE) as u32;
        let strip = WS_POPUP
            | WS_CAPTION
            | WS_THICKFRAME
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX
            | WS_SYSMENU
            | WS_BORDER;
        let new_style = (style & !strip) | WS_CHILD | WS_VISIBLE;
        SetWindowLongPtrW(child, GWL_STYLE, new_style as isize);
        SetParent(child, host);
        let placed = SetWindowPos(
            child,
            0,
            0,
            0,
            0,
            0,
            SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOACTIVATE
                | SWP_FRAMECHANGED
                | SWP_SHOWWINDOW,
        );
        placed != 0
    }
}

/// Positions the embedded child window inside the host client area (physical
/// pixels, top-left origin).
#[cfg(windows)]
pub fn place_child(child: isize, x: i32, y: i32, width: i32, height: i32, radius: i32) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
    };
    if child == 0 {
        return false;
    }
    let width = width.max(1);
    let height = height.max(1);
    // SAFETY: `child` is the embedded viewport window handle.
    unsafe {
        let placed = SetWindowPos(
            child,
            0,
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) != 0;
        if radius > 0 {
            let diameter = (radius * 2).min(width).min(height);
            let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, diameter, diameter);
            if rgn != 0 && SetWindowRgn(child, rgn, 1) == 0 {
                let _ = DeleteObject(rgn);
            }
        } else {
            let _ = SetWindowRgn(child, 0, 1);
        }
        placed
    }
}

/// Shows or hides the embedded viewport child window (used when a 2D-only
/// workspace such as the exhibit hall occupies the center area).
#[cfg(windows)]
pub fn set_child_visible(child: isize, visible: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};
    if child == 0 {
        return false;
    }
    // SAFETY: `child` is the embedded viewport window handle.
    unsafe { ShowWindow(child, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }) != 0 }
}

/// No-op stub on non-Windows targets.
#[cfg(not(windows))]
pub fn set_child_visible(_child: isize, _visible: bool) -> bool {
    false
}

/// No-op stub on non-Windows targets.
#[cfg(not(windows))]
pub fn embed_child(_host: isize, _child: isize) -> bool {
    false
}

/// No-op stub on non-Windows targets.
#[cfg(not(windows))]
pub fn place_child(
    _child: isize,
    _x: i32,
    _y: i32,
    _width: i32,
    _height: i32,
    _radius: i32,
) -> bool {
    false
}
