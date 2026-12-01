use crate::image_ops::BgraImage;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn normalized(self) -> Self {
        Self {
            left: self.left.min(self.right),
            top: self.top.min(self.bottom),
            right: self.left.max(self.right),
            bottom: self.top.max(self.bottom),
        }
    }

    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub fn offset(self, dx: i32, dy: i32) -> Self {
        Self {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub rect: RectI,
    pub dpi: u32,
}

pub struct ScreenCapture {
    pub origin_x: i32,
    pub origin_y: i32,
    pub image: BgraImage,
    pub monitors: Vec<MonitorInfo>,
    pub window_rects: Vec<RectI>,
}

#[cfg(windows)]
fn draw_current_cursor_onto_dc(
    dc: windows::Win32::Graphics::Gdi::HDC,
    origin_x: i32,
    origin_y: i32,
) {
    use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
    use windows::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HICON,
        ICONINFO,
    };

    unsafe {
        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut ci).is_err()
            || (ci.flags.0 & CURSOR_SHOWING.0) == 0
            || ci.hCursor.is_invalid()
        {
            return;
        }
        let icon = HICON(ci.hCursor.0);
        let mut ii = ICONINFO::default();
        let (hx, hy) = if GetIconInfo(icon, &mut ii).is_ok() {
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
            }
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
            }
            (ii.xHotspot as i32, ii.yHotspot as i32)
        } else {
            (0, 0)
        };
        let draw_x = ci.ptScreenPos.x - origin_x - hx;
        let draw_y = ci.ptScreenPos.y - origin_y - hy;
        let _ = DrawIconEx(dc, draw_x, draw_y, icon, 0, 0, 0, None, DI_NORMAL);
    }
}

#[cfg(windows)]
pub fn capture_virtual_screen(
    detect_windows: bool,
    capture_cursor: bool,
) -> Result<ScreenCapture, String> {
    use crate::util::DibSurface;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{BitBlt, CAPTUREBLT, GetDC, ReleaseDC, SRCCOPY};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowLongW, GetWindowRect, GWL_EXSTYLE,
        IsIconic, IsWindowVisible, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, WS_EX_TOOLWINDOW,
    };
    use windows::core::BOOL;

    unsafe {
        let origin_x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let origin_y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);

        if width <= 0 || height <= 0 {
            return Err("无法获取屏幕尺寸".into());
        }

        let mut surface =
            DibSurface::new(width, height).ok_or_else(|| "无法分配截屏缓冲区".to_string())?;

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("无法获取屏幕设备上下文".into());
        }

        let blit_res = BitBlt(
            surface.dc,
            0,
            0,
            width,
            height,
            Some(screen_dc),
            origin_x,
            origin_y,
            SRCCOPY | CAPTUREBLT,
        )
        .or_else(|_| {
            BitBlt(
                surface.dc,
                0,
                0,
                width,
                height,
                Some(screen_dc),
                origin_x,
                origin_y,
                SRCCOPY,
            )
        });
        let _ = ReleaseDC(None, screen_dc);
        blit_res.map_err(|e| format!("屏幕捕获失败：{e}"))?;

        if capture_cursor {
            draw_current_cursor_onto_dc(surface.dc, origin_x, origin_y);
        }

        let mut data = surface.pixels_mut().to_vec();
        // Force opaque alpha on captured desktop pixels
        for px in data.chunks_exact_mut(4) {
            px[3] = 255;
        }
        drop(surface);

        let bounds = RectI::new(0, 0, width, height);
        let monitors = enumerate_monitors(origin_x, origin_y, bounds);

        // Enumerate visible windows in Z-order (front-to-back) for smart hover detection
        let mut window_rects = Vec::new();
        if detect_windows {
            struct WinCtx {
                origin_x: i32,
                origin_y: i32,
                bounds: RectI,
                rects: Vec<RectI>,
            }
            unsafe extern "system" fn enum_win_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
                let ctx = unsafe { &mut *(lparam.0 as *mut WinCtx) };
                if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                    return BOOL(1);
                }
                if unsafe { IsIconic(hwnd) }.as_bool() {
                    return BOOL(1);
                }
                let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
                if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
                    // Allow open popup/context menus to be smart-selected when captured
                    let mut cls = [0u16; 64];
                    let len = unsafe { GetClassNameW(hwnd, &mut cls) } as usize;
                    let cls_name = String::from_utf16_lossy(&cls[..len]);
                    let is_popup_menu = cls_name == "#32768"
                        || cls_name == "Xaml_WindowedPopupClass"
                        || cls_name == "PopupHost"
                        || cls_name == "RHPicturePopupMenuClass";
                    if !is_popup_menu {
                        return BOOL(1);
                    }
                }
                let mut cloaked: u32 = 0;
                if unsafe {
                    DwmGetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAKED,
                        &mut cloaked as *mut u32 as *mut _,
                        std::mem::size_of::<u32>() as u32,
                    )
                }
                .is_ok()
                    && cloaked != 0
                {
                    return BOOL(1);
                }

                let mut r = RECT::default();
                let got_dwm = unsafe {
                    DwmGetWindowAttribute(
                        hwnd,
                        DWMWA_EXTENDED_FRAME_BOUNDS,
                        &mut r as *mut RECT as *mut _,
                        std::mem::size_of::<RECT>() as u32,
                    )
                }
                .is_ok();
                if !got_dwm && unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
                    return BOOL(1);
                }

                let local = RectI::new(
                    r.left - ctx.origin_x,
                    r.top - ctx.origin_y,
                    r.right - ctx.origin_x,
                    r.bottom - ctx.origin_y,
                )
                .intersect(ctx.bounds);

                if local.width() >= 24 && local.height() >= 24 {
                    ctx.rects.push(local);
                }
                BOOL(1)
            }

            let mut win_ctx = WinCtx {
                origin_x,
                origin_y,
                bounds,
                rects: Vec::new(),
            };
            let _ = EnumWindows(
                Some(enum_win_proc),
                LPARAM(&mut win_ctx as *mut WinCtx as isize),
            );
            window_rects = win_ctx.rects;
        }

        let image = BgraImage::from_bgra(width as u32, height as u32, data)?;
        Ok(ScreenCapture {
            origin_x,
            origin_y,
            image,
            monitors,
            window_rects,
        })
    }
}

#[cfg(windows)]
pub fn enumerate_monitors(origin_x: i32, origin_y: i32, bounds: RectI) -> Vec<MonitorInfo> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::core::BOOL;

    struct MonCtx {
        origin_x: i32,
        origin_y: i32,
        monitors: Vec<MonitorInfo>,
    }

    unsafe extern "system" fn enum_mon_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut MonCtx) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
            let r = info.rcMonitor;
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let dpi = if unsafe {
                GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y)
            }
            .is_ok()
                && dpi_x >= 96
            {
                dpi_x
            } else {
                96
            };
            ctx.monitors.push(MonitorInfo {
                rect: RectI::new(
                    r.left - ctx.origin_x,
                    r.top - ctx.origin_y,
                    r.right - ctx.origin_x,
                    r.bottom - ctx.origin_y,
                ),
                dpi,
            });
        }
        BOOL(1)
    }

    let mut mon_ctx = MonCtx {
        origin_x,
        origin_y,
        monitors: Vec::new(),
    };
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_mon_proc),
            LPARAM(&mut mon_ctx as *mut MonCtx as isize),
        );
    }
    if mon_ctx.monitors.is_empty() {
        mon_ctx.monitors.push(MonitorInfo {
            rect: bounds,
            dpi: 96,
        });
    }
    mon_ctx.monitors
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn enumerates_monitors_with_per_monitor_dpi() {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let ox = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let oy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let mons = enumerate_monitors(ox, oy, RectI::new(0, 0, w, h));
        assert!(!mons.is_empty());
        for m in &mons {
            println!("Detected monitor rect={:?} dpi={} ({}%)", m.rect, m.dpi, (m.dpi * 100) / 96);
            assert!(m.dpi >= 96);
            assert!(m.rect.width() > 0 && m.rect.height() > 0);
        }
    }

    #[test]
    fn draw_cursor_onto_surface_modifies_pixels() {
        use crate::util::DibSurface;
        use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON, IDC_ARROW, LoadCursorW};

        let mut surface = DibSurface::new(96, 96).expect("allocate 96x96 DibSurface");
        surface.pixels_mut().fill(255);
        unsafe {
            let cur = LoadCursorW(None, IDC_ARROW).expect("load system arrow cursor");
            DrawIconEx(surface.dc, 16, 16, HICON(cur.0), 0, 0, 0, None, DI_NORMAL)
                .expect("DrawIconEx cursor");
        }
        let touched = surface
            .pixels_mut()
            .chunks_exact(4)
            .filter(|px| px[0] != 255 || px[1] != 255 || px[2] != 255)
            .count();
        assert!(touched > 10, "expected cursor outline/body pixels to be drawn onto DIB, got {touched}");
    }
}
