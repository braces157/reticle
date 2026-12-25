use crate::capture::{ScreenRect, monitor_rects};
use crate::providers::SnipOutput;
use crate::snip::state::active_monitor_for;
#[cfg(test)]
use crate::ui::popup::POPUP_WIDTH;
use crate::ui::popup::{POPUP_HEIGHT_MAX_RESULT, QUICK_ASK_POPUP_WIDTH};
use egui::Pos2;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GWL_EXSTYLE, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, HWND_TOPMOST,
    IsWindow, IsWindowVisible, PostMessageW, SIZE_RESTORED, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
    SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, WDA_EXCLUDEFROMCAPTURE, WM_SIZE,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::BOOL;

const POPUP_HEIGHT_MIN_RESULT: f32 = 136.0;

/// Marks the borderless popup/toast HWND as an unmanaged topmost tool window (`WS_EX_TOOLWINDOW`,
/// no `WS_EX_APPWINDOW`) so tiling window managers and Alt+Tab never hijack or tile it while
/// preserving Win11 DWM rounded corners and dark border styling.
pub(crate) fn compute_popup_window_ex_style(cur_ex_style: u32) -> u32 {
    (cur_ex_style & !WS_EX_APPWINDOW.0) | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0
}

pub fn apply_popup_dwm_styling() -> bool {
    apply_tool_window_dwm_styling("Reticle")
}

static ROOT_WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Records the root window, for [`nudge_hidden_root`]. Call on the UI thread once it exists.
pub fn remember_root_window() {
    if let Some(hwnd) = find_own_window_by_title("Reticle") {
        ROOT_WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
    }
}

/// Sends the hidden root window its current size. eframe holds a hidden window's repaint request
/// back by 100 ms, but handles a window event at once. Never blocks, so it is safe to call from
/// the keyboard hook.
pub fn nudge_hidden_root() {
    let hwnd = HWND(ROOT_WINDOW.load(Ordering::Relaxed) as *mut std::ffi::c_void);
    if hwnd.is_invalid() {
        return;
    }
    let mut client = RECT::default();
    // SAFETY: Read-only window queries, then `PostMessageW`, which only enqueues.
    unsafe {
        if IsWindowVisible(hwnd).as_bool()
            || GetClientRect(hwnd, &mut client).is_err()
            || client.right <= 0
            || client.bottom <= 0
        {
            return;
        }
        let size = ((client.bottom as u32 & 0xFFFF) << 16) | (client.right as u32 & 0xFFFF);
        let _ = PostMessageW(
            Some(hwnd),
            WM_SIZE,
            WPARAM(SIZE_RESTORED as usize),
            LPARAM(size as isize),
        );
    }
}

/// Cloaks or uncloaks the root Reticle popup/toast HWND via `DWMWA_CLOAK` so `ShowWindow` +
/// initial OpenGL swapchain resize never flashes a white frame before dark obsidian pixels swap.
pub fn set_popup_cloaked(cloaked: bool) {
    set_window_cloaked("Reticle", cloaked);
}

pub fn capture_foreground_window() -> Option<isize> {
    // SAFETY: Read-only Win32 query for the current foreground HWND.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        if find_own_window_by_title("Reticle") == Some(hwnd) {
            return None;
        }
        Some(hwnd.0 as isize)
    }
}

pub fn focus_popup_window() -> bool {
    let Some(hwnd) = find_own_window_by_title("Reticle") else {
        return false;
    };
    // SAFETY: Acquires foreground focus for our own verified root viewport HWND via
    // temporary AttachThreadInput + BringWindowToTop + SetForegroundWindow + SetFocus.
    unsafe {
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.is_invalid() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let ok = SetForegroundWindow(hwnd).as_bool();
        let _ = SetFocus(Some(hwnd));
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
        ok
    }
}

pub fn restore_foreground_window(prev_hwnd: Option<isize>) {
    let Some(raw) = prev_hwnd else {
        return;
    };
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut std::ffi::c_void);
    // SAFETY: Restores foreground focus to a previously captured valid HWND.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        let cur_tid = GetCurrentThreadId();
        let target_tid = GetWindowThreadProcessId(hwnd, None);
        let attached = target_tid != 0
            && target_tid != cur_tid
            && AttachThreadInput(cur_tid, target_tid, true).as_bool();
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, target_tid, false);
        }
    }
}

pub fn is_short_ocr(raw: &str) -> bool {
    raw.lines().count() <= 2 && raw.chars().count() <= 110
}

pub fn estimate_result_height(output: &SnipOutput, ocr_expanded: bool) -> f32 {
    let mut h = 104.0f32;

    if output.warning.is_some() {
        h += 50.0;
    }

    if !output.primary_text.is_empty() {
        if output.is_markdown {
            let lines = output.primary_text.lines().count().clamp(4, 16);
            h += 48.0 + (lines as f32 * 21.0);
        } else {
            let wrapped: usize = output
                .primary_text
                .lines()
                .map(|l| (l.chars().count() / 42) + 1)
                .sum();
            h += (wrapped.max(1) as f32) * 23.0;
        }
    }

    if let Some(ref raw) = output.original_text {
        if is_short_ocr(raw) {
            let ocr_lines: usize = raw.lines().map(|l| (l.chars().count() / 48) + 1).sum();
            h += 18.0 + (ocr_lines.max(1) as f32) * 18.0;
        } else if ocr_expanded {
            let ocr_lines: usize = raw
                .lines()
                .map(|l| (l.chars().count() / 48) + 1)
                .sum::<usize>()
                .min(8);
            h += 34.0 + (ocr_lines.max(1) as f32) * 17.0;
        } else {
            h += 28.0;
        }
    }

    h.clamp(POPUP_HEIGHT_MIN_RESULT, POPUP_HEIGHT_MAX_RESULT)
}

pub fn estimate_ocr_height(text: &str) -> f32 {
    let wrapped: usize = text.lines().map(|l| (l.chars().count() / 44) + 1).sum();
    let h = 152.0 + (wrapped.max(2) as f32) * 21.0;
    h.clamp(POPUP_HEIGHT_MIN_RESULT + 24.0, POPUP_HEIGHT_MAX_RESULT)
}

#[cfg(test)]
pub fn compute_popup_pos_in_monitor(
    anchor: Option<ScreenRect>,
    monitor_phys: ScreenRect,
    ppp: f32,
    height: f32,
) -> Pos2 {
    compute_popup_pos_in_monitor_with_width(anchor, monitor_phys, ppp, POPUP_WIDTH, height)
}

pub fn compute_popup_pos_in_monitor_with_width(
    anchor: Option<ScreenRect>,
    monitor_phys: ScreenRect,
    ppp: f32,
    width: f32,
    height: f32,
) -> Pos2 {
    let ppp = ppp.max(1.0);
    let margin = 12.0;
    let gap = 12.0;

    let mon_l = monitor_phys.x as f32 / ppp;
    let mon_t = monitor_phys.y as f32 / ppp;
    let mon_r = monitor_phys.right() as f32 / ppp;
    let mon_b = monitor_phys.bottom() as f32 / ppp;

    let min_x = mon_l + margin;
    let max_x = (mon_r - width - margin).max(min_x);
    let min_y = mon_t + margin;
    let max_y = (mon_b - height - margin).max(min_y);

    let (raw_x, raw_y) = if let Some(rect) = anchor {
        let rx = rect.x as f32 / ppp;
        let ry = rect.y as f32 / ppp;
        let r_right = rect.right() as f32 / ppp;

        let right_x = r_right + gap;
        let left_x = rx - width - gap;

        if right_x + width <= mon_r - margin {
            (right_x, ry)
        } else if left_x >= mon_l + margin {
            (left_x, ry)
        } else {
            (max_x, ry)
        }
    } else {
        (mon_r - width - 20.0, mon_b - height - 62.0)
    };

    Pos2::new(raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
}

pub fn compute_popup_pos_with_width(
    ctx: &egui::Context,
    anchor: Option<ScreenRect>,
    width: f32,
    height: f32,
) -> Pos2 {
    let ppp = ctx.pixels_per_point().max(1.0);
    // SAFETY: Read-only Win32 virtual screen geometry queries.
    let virtual_bounds = unsafe {
        ScreenRect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    };
    let primary_bounds = unsafe {
        ScreenRect {
            x: 0,
            y: 0,
            width: GetSystemMetrics(SM_CXSCREEN),
            height: GetSystemMetrics(SM_CYSCREEN),
        }
    };

    let monitors = monitor_rects();
    let active_mon = match anchor {
        Some(rect) => active_monitor_for(rect, &monitors, virtual_bounds),
        None => primary_bounds,
    };

    compute_popup_pos_in_monitor_with_width(anchor, active_mon, ppp, width, height)
}

/// The Win32 work area excludes the taskbar. Keep the origin in physical
/// coordinates until we know which viewport will consume the position.
pub fn work_area_at(point: POINT) -> Option<(egui::Rect, f32)> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut x, mut y) = (96, 96);
    // SAFETY: All outputs are initialized and the monitor is queried synchronously.
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
    }
    let r = info.rcWork;
    Some((
        egui::Rect::from_min_max(
            Pos2::new(r.left as f32, r.top as f32),
            Pos2::new(r.right as f32, r.bottom as f32),
        ),
        x.max(96) as f32 / 96.,
    ))
}

fn cursor_work_area(ctx: &egui::Context) -> (egui::Rect, f32) {
    let mut pt = POINT::default();
    // SAFETY: GetCursorPos writes only to the local point.
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    if let Some((area, dpi)) = work_area_at(pt) {
        return (area, dpi * ctx.zoom_factor());
    }
    let scale = ctx.pixels_per_point();
    let size = ctx.input(|i| i.viewport().monitor_size.unwrap_or(egui::vec2(800., 600.)));
    (egui::Rect::from_min_size(Pos2::ZERO, size * scale), scale)
}

pub fn compute_quick_ask_center_pos(ctx: &egui::Context, height: f32) -> Pos2 {
    let (work, scale) = cursor_work_area(ctx);
    let size = egui::vec2(QUICK_ASK_POPUP_WIDTH, height) * scale;
    let x = (work.width() - size.x) * 0.5;
    let y = (work.height() * 0.22).min(work.height() - size.y - 12. * scale);
    // OuterPosition on the existing popup uses its current scale.
    (work.min + egui::vec2(x, y).max(egui::Vec2::splat(12. * scale))) / ctx.pixels_per_point()
}

pub fn settings_rect(ctx: &egui::Context, desired: egui::Vec2) -> egui::Rect {
    let (work, scale) = cursor_work_area(ctx);
    fit_settings(work / scale, desired)
}

fn fit_settings(work: egui::Rect, desired: egui::Vec2) -> egui::Rect {
    egui::Rect::from_center_size(
        work.center(),
        desired.min(work.shrink(12.).size().max(egui::Vec2::splat(1.))),
    )
}

#[test]
fn settings_fits_scaled_negative_monitor_work_area() {
    let area = egui::Rect::from_min_size(Pos2::new(-1280., 0.), egui::vec2(1280., 680.)) / 2.;
    let rect = fit_settings(area, egui::vec2(600., 398.));
    assert!(area.shrink(12.).contains_rect(rect));
    assert_eq!(rect.height(), 316.);
}

pub fn compute_toast_pos(
    ctx: &egui::Context,
    anchor: Option<ScreenRect>,
    width: f32,
    height: f32,
) -> Pos2 {
    let ppp = ctx.pixels_per_point().max(1.0);
    // SAFETY: Read-only Win32 virtual screen geometry queries.
    let virtual_bounds = unsafe {
        ScreenRect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    };
    let primary_bounds = unsafe {
        ScreenRect {
            x: 0,
            y: 0,
            width: GetSystemMetrics(SM_CXSCREEN),
            height: GetSystemMetrics(SM_CYSCREEN),
        }
    };
    let monitors = monitor_rects();
    let active_mon = match anchor {
        Some(rect) => active_monitor_for(rect, &monitors, virtual_bounds),
        None => primary_bounds,
    };

    let mon_l = active_mon.x as f32 / ppp;
    let mon_t = active_mon.y as f32 / ppp;
    let mon_r = active_mon.right() as f32 / ppp;
    let mon_b = active_mon.bottom() as f32 / ppp;
    let x = (mon_r - width - 16.0).max(mon_l + 12.0);
    let y = (mon_b - height - 51.0).max(mon_t + 12.0);
    Pos2::new(x, y)
}

pub fn open_path_in_shell(path: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    if let Err(err) = std::process::Command::new("cmd")
        .args(["/C", "start", "", &path.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        log::warn!("Failed to open path {}: {err}", path.display());
    }
}

/// Reveals `path` in Windows Explorer with the file pre-selected.
pub fn reveal_in_explorer(path: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let path_str = crate::clipboard::strip_verbatim_prefix(path);
    if let Err(err) = std::process::Command::new("explorer.exe")
        .arg(format!("/select,{path_str}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        log::warn!("Failed to reveal path {}: {err}", path.display());
    }
}

/// Enumerates top-level windows owned by the current process and returns the first whose title
/// matches `title` exactly, so unrelated processes with the same window title never shadow ours.
pub(crate) fn find_own_window_by_title(title: &str) -> Option<HWND> {
    struct SearchState {
        self_pid: u32,
        target: Vec<u16>,
        found: Option<HWND>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to stack-owned `SearchState` alive for `EnumWindows`.
        let state = unsafe { &mut *(lparam.0 as *mut SearchState) };
        let mut pid: u32 = 0;
        // SAFETY: Read-only Win32 queries on an enumerated top-level HWND.
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != state.self_pid {
            return BOOL(1);
        }
        let mut buf = [0u16; 128];
        // SAFETY: `buf` is valid writable UTF-16 storage for `GetWindowTextW`.
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
        if buf[..len] == state.target[..] {
            state.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut state = SearchState {
        // SAFETY: `GetCurrentProcessId` has no preconditions.
        self_pid: unsafe { GetCurrentProcessId() },
        target: title.encode_utf16().collect(),
        found: None,
    };
    // SAFETY: Standard read-only Win32 enumeration with a stack-owned `SearchState` pointer.
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM((&raw mut state) as isize));
    }
    state.found
}

/// Cloaks or uncloaks any uniquely titled top-level viewport HWND owned by this process.
pub fn set_window_cloaked(title: &str, cloaked: bool) {
    let flag: i32 = i32::from(cloaked);
    if let Some(hwnd) = find_own_window_by_title(title) {
        // SAFETY: Standard DWM cloak attribute on our own verified viewport HWND.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                (&raw const flag).cast(),
                std::mem::size_of_val(&flag) as u32,
            );
        }
    }
}

/// Moves one of this process's windows to a physical screen position and raises it above other
/// topmost windows, without activating it.
pub fn raise_window_at(title: &str, x: i32, y: i32) {
    if let Some(hwnd) = find_own_window_by_title(title) {
        // SAFETY: Repositions our own verified viewport HWND.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

/// Excludes a uniquely titled top-level viewport HWND owned by this process from capture APIs.
pub fn exclude_window_from_capture(title: &str) -> bool {
    if let Some(hwnd) = find_own_window_by_title(title) {
        // SAFETY: Applies `WDA_EXCLUDEFROMCAPTURE` to our own verified viewport HWND.
        return unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() };
    }
    false
}

/// Applies Reticle's rounded obsidian DWM styling and `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`
/// extended style (clearing `WS_EX_APPWINDOW`) to our own uniquely titled viewport HWND.
pub fn apply_tool_window_dwm_styling(title: &str) -> bool {
    let Some(hwnd) = find_own_window_by_title(title) else {
        return false;
    };
    // SAFETY: Verified top-level viewport HWND owned by this process; sets standard Win11 DWM attributes.
    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
        let dark_mode: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark_mode).cast(),
            std::mem::size_of_val(&dark_mode) as u32,
        );
        let disable_transitions: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disable_transitions).cast(),
            std::mem::size_of_val(&disable_transitions) as u32,
        );
        // Surface with an 8% white hairline, in COLORREF byte order.
        let border_color: u32 = 0x002F2C2C;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const border_color).cast(),
            std::mem::size_of_val(&border_color) as u32,
        );
        let cur_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let new_ex_style = compute_popup_window_ex_style(cur_ex_style);
        if new_ex_style != cur_ex_style {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex_style as isize);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_popup_to_right_of_snip_when_space_available() {
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let snip = ScreenRect {
            x: 200,
            y: 250,
            width: 600,
            height: 400,
        };
        let pos = compute_popup_pos_in_monitor(Some(snip), mon, 1.0, 260.0);
        assert_eq!(pos, Pos2::new(812.0, 250.0));
    }

    #[test]
    fn flips_popup_to_left_of_snip_when_right_edge_is_tight() {
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 1646,
            height: 1029,
        };

        let snip = ScreenRect {
            x: 560,
            y: 280,
            width: 790,
            height: 550,
        };
        let pos = compute_popup_pos_in_monitor(Some(snip), mon, 1.0, 320.0);
        assert_eq!(pos, Pos2::new(560.0 - POPUP_WIDTH - 12.0, 280.0));
    }

    #[test]
    fn keeps_popup_inside_negative_origin_secondary_monitor() {
        let mon = ScreenRect {
            x: -1080,
            y: 0,
            width: 1080,
            height: 1920,
        };
        let snip = ScreenRect {
            x: -1000,
            y: 300,
            width: 400,
            height: 300,
        };
        let pos = compute_popup_pos_in_monitor(Some(snip), mon, 1.0, 260.0);
        assert_eq!(pos, Pos2::new(-588.0, 300.0));
        assert!(pos.x + POPUP_WIDTH <= 0.0);
    }

    #[test]
    fn positions_wider_quick_ask_popup_without_overflowing_monitor() {
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 1646,
            height: 1029,
        };
        let snip = ScreenRect {
            x: 560,
            y: 280,
            width: 790,
            height: 550,
        };
        let pos = compute_popup_pos_in_monitor_with_width(
            Some(snip),
            mon,
            1.0,
            QUICK_ASK_POPUP_WIDTH,
            320.0,
        );
        assert_eq!(pos, Pos2::new(560.0 - QUICK_ASK_POPUP_WIDTH - 12.0, 280.0));
        assert!(pos.x >= 12.0);
        assert!(pos.x + QUICK_ASK_POPUP_WIDTH <= 1646.0 - 12.0);
    }

    #[test]
    fn popup_ex_style_marks_tool_window_and_clears_appwindow() {
        let winit_default_ex = WS_EX_APPWINDOW.0 | 0x0000_0110;
        let ex = compute_popup_window_ex_style(winit_default_ex);
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0, "must set WS_EX_TOOLWINDOW");
        assert_ne!(ex & WS_EX_TOPMOST.0, 0, "must set WS_EX_TOPMOST");
        assert_eq!(ex & WS_EX_APPWINDOW.0, 0, "must clear WS_EX_APPWINDOW");
    }
}
