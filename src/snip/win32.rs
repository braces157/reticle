use super::overlay_ui::overlay_viewport_id;
use super::state::{ScreenPt, monitor_under_point};
use crate::capture::ScreenRect;
use egui::{Rect, ViewportCommand};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_NONE, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HWND_TOPMOST, IsWindow, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOSENDCHANGING, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, WS_BORDER,
    WS_CAPTION, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::w;

pub(super) struct OverlayWindow {
    pub(super) bounds: ScreenRect,
    hwnd: Option<HWND>,
    revealed: bool,
    cloak_frames: u8,
    stable_frames: u8,
    reposition_attempts: u8,
}

impl OverlayWindow {
    pub(super) fn new(bounds: ScreenRect) -> Self {
        Self {
            bounds,
            hwnd: None,
            revealed: false,
            cloak_frames: 0,
            stable_frames: 0,
            reposition_attempts: 0,
        }
    }

    pub(super) fn sync(&mut self, ctx: &egui::Context, canvas: Rect, expected: ScreenRect) {
        let hwnd = self.sync_window_phys_rect(expected);
        if self.revealed {
            if self.bounds != expected
                && self.reposition_attempts < 4
                && let Some(hwnd) = hwnd
            {
                self.reposition_attempts += 1;
                position_window(hwnd, expected, false);
                self.sync_window_phys_rect(expected);
                ctx.request_repaint();
            }
            return;
        }

        if let Some(hwnd) = hwnd {
            set_overlay_cloaked_hwnd(hwnd, true);
        }
        self.cloak_frames = self.cloak_frames.saturating_add(1);
        // winit restores WS_CAPTION when showing the window, even at the correct size.
        let changed = hwnd.is_some_and(apply_overlay_tool_popup_style);
        if (changed || self.bounds != expected)
            && let Some(hwnd) = hwnd
        {
            position_window(hwnd, expected, true);
            self.sync_window_phys_rect(expected);
            self.stable_frames = 0;
        } else if self.bounds == expected
            && is_gl_canvas_synced(canvas, ctx.pixels_per_point().max(1.0), expected)
        {
            self.stable_frames = self.stable_frames.saturating_add(1);
        } else {
            self.stable_frames = 0;
        }

        // Two stable frames allow one full-size GL swap to reach DWM after WM_DPICHANGED.
        if self.stable_frames < 2 && self.cloak_frames < 10 {
            ctx.request_repaint();
            return;
        }
        if let Some(hwnd) = hwnd {
            set_overlay_cloaked_hwnd(hwnd, false);
            // SAFETY: The handle belongs to our newly revealed overlay.
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        self.revealed = true;
    }

    fn resolve_hwnd(&mut self) -> Option<HWND> {
        if let Some(hwnd) = self.hwnd
            && is_owned_window(hwnd)
        {
            return Some(hwnd);
        }
        self.hwnd = overlay_hwnd();
        self.hwnd
    }

    fn sync_window_phys_rect(&mut self, expected: ScreenRect) -> Option<HWND> {
        let hwnd = self.resolve_hwnd()?;
        let mut wr = RECT::default();
        // SAFETY: GetWindowRect writes to a live RECT for our overlay HWND.
        if unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok()
            && wr.right > wr.left
            && wr.bottom > wr.top
        {
            self.bounds = ScreenRect {
                x: wr.left,
                y: wr.top,
                width: wr.right - wr.left,
                height: wr.bottom - wr.top,
            };
        } else {
            self.hwnd = None;
            self.bounds = expected;
        }
        Some(hwnd)
    }
}

fn is_owned_window(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: Read-only handle validity and process-ownership queries.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

fn overlay_hwnd() -> Option<HWND> {
    // SAFETY: The title is a static, null-terminated UTF-16 string.
    unsafe { FindWindowW(None, w!("SnipToolOverlayViewport")) }
        .ok()
        .filter(|&hwnd| is_owned_window(hwnd))
}

fn position_window(hwnd: HWND, bounds: ScreenRect, frame_changed: bool) {
    // SWP_NOSENDCHANGING bypasses WM_GETMINMAXINFO's single-monitor size limit.
    let mut flags = SWP_NOACTIVATE | SWP_NOSENDCHANGING;
    if frame_changed {
        flags |= SWP_FRAMECHANGED;
    }
    // SAFETY: Only our overlay is repositioned, using physical desktop coordinates.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            flags,
        );
    }
}

fn set_overlay_cloaked(cloaked: bool) {
    if let Some(hwnd) = overlay_hwnd() {
        set_overlay_cloaked_hwnd(hwnd, cloaked);
    }
}

fn set_overlay_cloaked_hwnd(hwnd: HWND, cloaked: bool) {
    let flag: i32 = i32::from(cloaked);
    // SAFETY: Standard DWM cloak attribute on our own uniquely titled overlay window.
    unsafe {
        let disable_transitions: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disable_transitions).cast(),
            std::mem::size_of_val(&disable_transitions) as u32,
        );
        let no_border: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const no_border).cast(),
            std::mem::size_of_val(&no_border) as u32,
        );
        let square_corners = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const square_corners).cast(),
            std::mem::size_of_val(&square_corners) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            (&raw const flag).cast(),
            std::mem::size_of_val(&flag) as u32,
        );
    }
}

pub(super) fn is_gl_canvas_synced(canvas_logical: Rect, ppp: f32, expected: ScreenRect) -> bool {
    let phys_w = (canvas_logical.width() * ppp).round() as i32;
    let phys_h = (canvas_logical.height() * ppp).round() as i32;
    (phys_w - expected.width).abs() <= 4 && (phys_h - expected.height).abs() <= 4
}

pub(super) fn compute_overlay_window_styles(cur_style: u32, cur_ex_style: u32) -> (u32, u32) {
    let strip_style = WS_CAPTION.0
        | WS_THICKFRAME.0
        | WS_MINIMIZEBOX.0
        | WS_MAXIMIZEBOX.0
        | WS_SYSMENU.0
        | WS_BORDER.0
        | WS_DLGFRAME.0;
    let new_style = (cur_style & !strip_style) | WS_POPUP.0 | WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0;
    let new_ex_style = (cur_ex_style & !WS_EX_APPWINDOW.0) | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0;
    (new_style, new_ex_style)
}

fn apply_overlay_tool_popup_style(hwnd: HWND) -> bool {
    // SAFETY: Updates window styles on our own uniquely titled overlay HWND so tiling WMs
    // treat it as an unmanaged fullscreen overlay rather than a tileable application window.
    unsafe {
        let cur_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let cur_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let (new_style, new_ex_style) = compute_overlay_window_styles(cur_style, cur_ex_style);
        if new_style != cur_style {
            let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);
        }
        if new_ex_style != cur_ex_style {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex_style as isize);
        }
        new_style != cur_style || new_ex_style != cur_ex_style
    }
}

pub fn prepare_overlay_window_cloaked(bounds: ScreenRect) {
    set_overlay_cloaked(true);
    if let Some(hwnd) = overlay_hwnd() {
        apply_overlay_tool_popup_style(hwnd);
        position_window(hwnd, bounds, true);
    }
}

pub fn hide_overlay_viewport(ctx: &egui::Context) {
    set_overlay_cloaked(true);
    ctx.send_viewport_cmd_to(overlay_viewport_id(), ViewportCommand::Visible(false));
}

pub(super) fn initial_cursor_state(
    monitors: &[ScreenRect],
    fallback: ScreenRect,
) -> (ScreenPt, ScreenRect) {
    let mut pt = POINT::default();
    // SAFETY: Standard read-only Win32 cursor position query.
    if unsafe { GetCursorPos(&mut pt).is_ok() } {
        let cursor = ScreenPt { x: pt.x, y: pt.y };
        let mon = monitor_under_point(cursor, monitors, fallback).1;
        return (cursor, mon);
    }
    let mon = monitors.first().copied().unwrap_or(fallback);
    let center = ScreenPt {
        x: mon.x + mon.width / 2,
        y: mon.y + mon.height / 2,
    };
    (center, mon)
}
