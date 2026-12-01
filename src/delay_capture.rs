//! Non-focus-stealing, click-through countdown pill for delayed screenshots so users can open
//! stubborn context menus, dropdowns, Start Menu, or hover tooltips before screen capture.

use crate::util::{
    DibSurface, OwnedFont, create_ui_font, current_hinstance, rgb_colorref, scale_dpi, to_wide,
};
use std::cell::RefCell;
use std::sync::Once;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, DT_CENTER, DT_NOCLIP, DT_SINGLELINE, DT_VCENTER,
    DrawTextW, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HWND_TOPMOST, KillTimer,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetTimer, SetWindowPos,
    ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_DESTROY, WM_NCDESTROY, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

const DELAY_CLASS: &str = "RHPictureDelayPillClass";
const TIMER_TICK: usize = 1;
const TIMER_CAPTURE: usize = 2;
/// Brief pause after hiding the pill so DWM completes a clean frame without the pill.
const HIDE_SETTLE_MS: u32 = 60;

struct DelayState {
    hwnd: HWND,
    remaining: u32,
    dark_theme: bool,
    dpi: u32,
    mon_rect: RECT,
    font: OwnedFont,
    on_ready: Option<Box<dyn FnOnce()>>,
}

thread_local! {
    static ACTIVE_DELAY: RefCell<Option<DelayState>> = const { RefCell::new(None) };
}

static REGISTER_CLASS: Once = Once::new();

fn ensure_class_registered() {
    REGISTER_CLASS.call_once(|| unsafe {
        let class_w = to_wide(DELAY_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(delay_wnd_proc),
            hInstance: current_hinstance(),
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
    });
}

pub fn is_delay_active() -> bool {
    ACTIVE_DELAY.with(|cell| cell.borrow().is_some())
}

pub fn cancel_delayed_capture() {
    let hwnd = ACTIVE_DELAY.with(|cell| {
        let mut borrow = cell.borrow_mut();
        borrow.take().map(|s| s.hwnd)
    });
    if let Some(hwnd) = hwnd {
        if !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_TICK);
                let _ = KillTimer(Some(hwnd), TIMER_CAPTURE);
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

/// Starts a non-focus-stealing countdown and invokes `on_ready` once hidden and settled.
pub fn start_delayed_capture(seconds: u32, dark_theme: bool, on_ready: impl FnOnce() + 'static) {
    cancel_delayed_capture();

    let secs = seconds.clamp(1, 30);
    ensure_class_registered();

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mon_rect = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let dpi = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_x >= 96
    {
        dpi_x
    } else {
        96
    };

    let class_w = to_wide(DELAY_CLASS);
    let title_w = to_wide("RHPicture Delay");
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT
                | WS_EX_LAYERED,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(current_hinstance()),
            None,
        )
    }) else {
        on_ready();
        return;
    };

    let state = DelayState {
        hwnd,
        remaining: secs,
        dark_theme,
        dpi,
        mon_rect,
        font: OwnedFont(create_ui_font(dpi, 10, true)),
        on_ready: Some(Box::new(on_ready)),
    };
    render_pill(&state);

    ACTIVE_DELAY.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetTimer(Some(hwnd), TIMER_TICK, 1000, None);
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    let k = 0.5522848 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn render_pill(state: &DelayState) {
    let dpi = state.dpi;
    let s = |v: i32| scale_dpi(v, dpi);
    let sf = dpi as f32 / 96.0;

    let pill_w = s(248);
    let pill_h = s(36);
    let pad = s(10);
    let total_w = pill_w + pad * 2;
    let total_h = pill_h + pad * 2;

    let Some(mut pm) = Pixmap::new(total_w as u32, total_h as u32) else {
        return;
    };
    let ox = pad as f32;
    let oy = pad as f32;
    let radius = (pill_h as f32) * 0.5;

    // Soft shadow
    for (sp, dy, alpha) in [(5.0f32, 3.0f32, 16u8), (2.5, 1.5, 30), (1.0, 0.8, 44)] {
        if let Some(p) = rounded_rect_path(
            ox - sp * sf,
            oy - sp * sf + dy * sf,
            pill_w as f32 + sp * 2.0 * sf,
            pill_h as f32 + sp * 2.0 * sf,
            radius + sp * 0.4 * sf,
        ) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0, 0, 0, alpha));
            paint.anti_alias = true;
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    let (bg, border, dot_col, txt_col) = if state.dark_theme {
        (
            Color::from_rgba8(15, 23, 42, 236),
            Color::from_rgba8(56, 189, 248, 120),
            Color::from_rgba8(56, 189, 248, 255),
            (248u8, 250u8, 252u8),
        )
    } else {
        (
            Color::from_rgba8(255, 255, 255, 244),
            Color::from_rgba8(14, 165, 233, 130),
            Color::from_rgba8(2, 132, 199, 255),
            (15u8, 23u8, 42u8),
        )
    };

    if let Some(p) = rounded_rect_path(ox, oy, pill_w as f32, pill_h as f32, radius) {
        let mut paint = Paint::default();
        paint.set_color(bg);
        paint.anti_alias = true;
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);

        let mut rim = Paint::default();
        rim.set_color(border);
        rim.anti_alias = true;
        let st = Stroke {
            width: 1.2 * sf,
            ..Stroke::default()
        };
        pm.stroke_path(&p, &rim, &st, Transform::identity(), None);
    }

    // Accent countdown indicator dot
    if let Some(dot) = PathBuilder::from_circle(
        ox + 18.0 * sf,
        oy + (pill_h as f32) * 0.5,
        4.2 * sf,
    ) {
        let mut paint = Paint::default();
        paint.set_color(dot_col);
        paint.anti_alias = true;
        pm.fill_path(&dot, &paint, FillRule::Winding, Transform::identity(), None);
    }

    let Some(mut surf) = DibSurface::new(total_w, total_h) else {
        return;
    };
    let src = pm.data();
    {
        let dst = surf.pixels_mut();
        for (spx, dpx) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            dpx[0] = spx[2];
            dpx[1] = spx[1];
            dpx[2] = spx[0];
            dpx[3] = spx[3];
        }
    }

    let text = format!("{} 秒后截图 · 请展开菜单", state.remaining);
    let wide = to_wide(&text);
    let mut rect = RECT {
        left: pad + s(26),
        top: pad,
        right: pad + pill_w - s(10),
        bottom: pad + pill_h,
    };
    unsafe {
        let old = SelectObject(
            surf.dc,
            windows::Win32::Graphics::Gdi::HGDIOBJ(state.font.0.0),
        );
        SetBkMode(surf.dc, TRANSPARENT);
        SetTextColor(surf.dc, rgb_colorref(txt_col.0, txt_col.1, txt_col.2));
        let _ = DrawTextW(
            surf.dc,
            &mut wide[..wide.len() - 1].to_vec(),
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
        );
        let _ = SelectObject(surf.dc, old);
    }

    // Restore premultiplied alpha cleanly after GDI text draw
    {
        let dst = surf.pixels_mut();
        for (spx, dpx) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            let orig_a = spx[3];
            if orig_a >= 210 && dpx[3] == 0 {
                dpx[3] = 255;
            } else {
                dpx[3] = orig_a;
                if dpx[0] > orig_a {
                    dpx[0] = orig_a;
                }
                if dpx[1] > orig_a {
                    dpx[1] = orig_a;
                }
                if dpx[2] > orig_a {
                    dpx[2] = orig_a;
                }
            }
        }
    }

    let mon_w = state.mon_rect.right - state.mon_rect.left;
    let dst_pt = POINT {
        x: state.mon_rect.left + (mon_w - total_w) / 2,
        y: state.mon_rect.top + s(16),
    };
    let src_pt = POINT { x: 0, y: 0 };
    let size = SIZE {
        cx: total_w,
        cy: total_h,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        let _ = SetWindowPos(
            state.hwnd,
            Some(HWND_TOPMOST),
            dst_pt.x,
            dst_pt.y,
            total_w,
            total_h,
            SWP_NOACTIVATE,
        );
        let _ = UpdateLayeredWindow(
            state.hwnd,
            None,
            Some(&dst_pt),
            Some(&size),
            Some(surf.dc),
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
    }
}

unsafe extern "system" fn delay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wparam.0 == TIMER_TICK {
                let hide_now = ACTIVE_DELAY.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(state) = borrow.as_mut() else {
                        return false;
                    };
                    if state.remaining > 1 {
                        state.remaining -= 1;
                        render_pill(state);
                        false
                    } else {
                        true
                    }
                });
                if hide_now {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_TICK);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        let _ = SetTimer(Some(hwnd), TIMER_CAPTURE, HIDE_SETTLE_MS, None);
                    }
                }
                return LRESULT(0);
            }
            if wparam.0 == TIMER_CAPTURE {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_CAPTURE);
                }
                let cb = ACTIVE_DELAY.with(|cell| {
                    cell.borrow_mut()
                        .take()
                        .and_then(|mut s| s.on_ready.take())
                });
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                if let Some(cb) = cb {
                    cb();
                }
                return LRESULT(0);
            }
        }
        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_TICK);
            let _ = KillTimer(Some(hwnd), TIMER_CAPTURE);
        },
        WM_NCDESTROY => {
            ACTIVE_DELAY.with(|cell| {
                let should_clear = cell.borrow().as_ref().is_some_and(|s| s.hwnd == hwnd);
                if should_clear {
                    *cell.borrow_mut() = None;
                }
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
