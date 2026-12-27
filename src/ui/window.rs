use crate::capture::{ScreenRect, monitor_rects};
use crate::providers::SnipOutput;
use crate::snip::state::active_monitor_for;
#[cfg(test)]
use crate::ui::popup::POPUP_WIDTH;
use crate::ui::popup::{POPUP_HEIGHT_MAX_RESULT, QUICK_ASK_POPUP_WIDTH};
use egui::{Pos2, Vec2};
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
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GWL_EXSTYLE, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    HWND_TOPMOST, IsWindow, IsWindowVisible, PostMessageW, SIZE_RESTORED, SM_CXSCREEN,
    SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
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

/// Normalizes an effective `pixels_per_point` (`dpi * zoom_factor`), preserving positive zoom
/// scales below `1.0` while falling back to `1.0` for non-finite or non-positive values.
pub fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.max(0.01)
    } else {
        1.0
    }
}

pub fn compute_popup_pos_in_monitor_with_width(
    anchor: Option<ScreenRect>,
    monitor_phys: ScreenRect,
    ppp: f32,
    width: f32,
    height: f32,
) -> Pos2 {
    let ppp = sanitize_scale(ppp);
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

/// Target window geometry in both logical points (at the target monitor's DPI scale) and exact
/// physical virtual-screen pixels, keeping cross-DPI placement consistent across monitors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowPlacement {
    pub pos_logical: Pos2,
    pub size_logical: Vec2,
    pub rect_phys: ScreenRect,
    pub scale: f32,
}

impl WindowPlacement {
    pub fn from_logical(pos_logical: Pos2, size_logical: Vec2, scale: f32) -> Self {
        let scale = sanitize_scale(scale);
        let rect_phys = ScreenRect {
            x: (pos_logical.x * scale).round() as i32,
            y: (pos_logical.y * scale).round() as i32,
            width: (size_logical.x * scale).round().max(1.0) as i32,
            height: (size_logical.y * scale).round().max(1.0) as i32,
        };
        Self {
            pos_logical,
            size_logical,
            rect_phys,
            scale,
        }
    }
}

fn dpi_at_point(point: POINT) -> u32 {
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: Read-only Win32 monitor/DPI queries into initialized locals.
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    }
    dpi_x.max(96)
}

fn dpi_for_rect(rect: ScreenRect) -> u32 {
    dpi_at_point(POINT {
        x: rect.x + rect.width / 2,
        y: rect.y + rect.height / 2,
    })
}

/// Effective DPI scale factor (`>= 1.0`, where `1.0` is 96 DPI) of the monitor containing `rect`'s center.
pub fn dpi_scale_at_rect(rect: ScreenRect) -> f32 {
    dpi_for_rect(rect) as f32 / 96.0
}

fn active_monitor_for_anchor(anchor: Option<ScreenRect>) -> ScreenRect {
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
    match anchor {
        Some(rect) => active_monitor_for(rect, &monitors, virtual_bounds),
        None => primary_bounds,
    }
}

pub fn compute_popup_placement(
    ctx: &egui::Context,
    anchor: Option<ScreenRect>,
    width: f32,
    height: f32,
) -> WindowPlacement {
    let active_mon = active_monitor_for_anchor(anchor);
    let target_scale = sanitize_scale(dpi_scale_at_rect(active_mon) * ctx.zoom_factor());
    let pos_logical =
        compute_popup_pos_in_monitor_with_width(anchor, active_mon, target_scale, width, height);
    WindowPlacement::from_logical(pos_logical, Vec2::new(width, height), target_scale)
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

fn compute_quick_ask_placement_in_work(
    work_phys: egui::Rect,
    scale: f32,
    height: f32,
) -> WindowPlacement {
    let scale = sanitize_scale(scale);
    let size_logical = egui::vec2(QUICK_ASK_POPUP_WIDTH, height);
    let size_phys = size_logical * scale;
    let margin = 12.0 * scale;
    let max_x = (work_phys.width() - size_phys.x - margin).max(margin);
    let max_y = (work_phys.height() - size_phys.y - margin).max(margin);
    let x = ((work_phys.width() - size_phys.x) * 0.5).clamp(margin, max_x);
    let y = (work_phys.height() * 0.22).clamp(margin, max_y);
    let origin_phys = work_phys.min + egui::vec2(x, y);
    let rect_phys = ScreenRect {
        x: origin_phys.x.round() as i32,
        y: origin_phys.y.round() as i32,
        width: size_phys.x.round().max(1.0) as i32,
        height: size_phys.y.round().max(1.0) as i32,
    };
    WindowPlacement {
        pos_logical: origin_phys / scale,
        size_logical,
        rect_phys,
        scale,
    }
}

pub fn compute_quick_ask_placement(ctx: &egui::Context, height: f32) -> WindowPlacement {
    let (work, scale) = cursor_work_area(ctx);
    compute_quick_ask_placement_in_work(work, scale, height)
}

fn settings_placement_in_work(
    work_phys: egui::Rect,
    scale: f32,
    desired: egui::Vec2,
) -> WindowPlacement {
    let scale = sanitize_scale(scale);
    let rect = fit_settings(work_phys / scale, desired);
    WindowPlacement::from_logical(rect.min, rect.size(), scale)
}

pub fn settings_placement(ctx: &egui::Context, desired: egui::Vec2) -> WindowPlacement {
    let (work, scale) = cursor_work_area(ctx);
    settings_placement_in_work(work, scale, desired)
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

fn compute_toast_placement_in_monitor(
    monitor_phys: ScreenRect,
    scale: f32,
    width: f32,
    height: f32,
) -> WindowPlacement {
    let scale = sanitize_scale(scale);
    let mon_l = monitor_phys.x as f32 / scale;
    let mon_t = monitor_phys.y as f32 / scale;
    let mon_r = monitor_phys.right() as f32 / scale;
    let mon_b = monitor_phys.bottom() as f32 / scale;
    let x = (mon_r - width - 16.0).max(mon_l + 12.0);
    let y = (mon_b - height - 51.0).max(mon_t + 12.0);
    WindowPlacement::from_logical(Pos2::new(x, y), Vec2::new(width, height), scale)
}

pub fn compute_toast_placement(
    ctx: &egui::Context,
    anchor: Option<ScreenRect>,
    width: f32,
    height: f32,
) -> WindowPlacement {
    let active_mon = active_monitor_for_anchor(anchor);
    let target_scale = sanitize_scale(dpi_scale_at_rect(active_mon) * ctx.zoom_factor());
    compute_toast_placement_in_monitor(active_mon, target_scale, width, height)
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

/// Returns `true` when our own uniquely titled window currently has a different Win32 DPI than
/// the monitor that `rect` targets.
pub fn window_dpi_differs(title: &str, rect: ScreenRect) -> bool {
    let Some(hwnd) = find_own_window_by_title(title) else {
        return false;
    };
    // SAFETY: Read-only Win32 DPI query on our own verified viewport HWND.
    let cur_dpi = unsafe { GetDpiForWindow(hwnd) };
    cur_dpi != 0 && cur_dpi != dpi_for_rect(rect)
}

/// Moves and sizes one of this process's windows in exact physical virtual-screen pixels.
///
/// Crossing monitors with different DPIs fires `WM_DPICHANGED` synchronously on the first
/// `SetWindowPos`, during which winit updates its cached `scale_factor` and rescales to Windows'
/// suggested rect. Re-applying once after a DPI change or drift snaps the HWND to exact `rect`
/// without triggering a second DPI change. Returns `Some(dpi_changed)` when the HWND exists.
pub fn place_window_phys(title: &str, rect: ScreenRect, topmost: bool) -> Option<bool> {
    let hwnd = find_own_window_by_title(title)?;
    let width = rect.width.max(1);
    let height = rect.height.max(1);
    let after = topmost.then_some(HWND_TOPMOST);
    let flags = if topmost {
        SWP_NOACTIVATE
    } else {
        SWP_NOACTIVATE | SWP_NOZORDER
    };
    // SAFETY: Repositions and resizes our own verified top-level viewport HWND in physical pixels.
    unsafe {
        let cur_dpi = GetDpiForWindow(hwnd);
        let _ = SetWindowPos(hwnd, after, rect.x, rect.y, width, height, flags);
        let new_dpi = GetDpiForWindow(hwnd);
        let dpi_changed = cur_dpi != 0 && new_dpi != 0 && cur_dpi != new_dpi;
        let mut actual = RECT::default();
        let drifted = GetWindowRect(hwnd, &mut actual).is_err()
            || actual.left != rect.x
            || actual.top != rect.y
            || (actual.right - actual.left) != width
            || (actual.bottom - actual.top) != height;
        if dpi_changed || drifted {
            let _ = SetWindowPos(hwnd, after, rect.x, rect.y, width, height, flags);
        }
        Some(dpi_changed)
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

    #[test]
    fn mixed_dpi_placements_use_target_monitor_scale_for_physical_bounds() {
        let mon2_phys = ScreenRect {
            x: -1080,
            y: 0,
            width: 1080,
            height: 1920,
        };
        let mon2_scale = 1.25_f32;

        // Toast on Monitor 2 (125%): 340x70 DIPs -> 425x88 physical px, anchored near bottom-right.
        let toast = compute_toast_placement_in_monitor(mon2_phys, mon2_scale, 340.0, 70.0);
        assert_eq!(toast.rect_phys.width, 425);
        assert_eq!(toast.rect_phys.height, 88);
        assert_eq!(toast.rect_phys.right(), -20); // 16 DIPs * 1.25 from right edge 0
        assert!(toast.rect_phys.x >= mon2_phys.x);
        assert!(toast.rect_phys.bottom() <= mon2_phys.bottom());

        // Quick Ask on Monitor 2 work area (125%): 448x188 DIPs -> 560x235 physical px, centered.
        let work2 = egui::Rect::from_min_size(Pos2::new(-1022.0, 10.0), Vec2::new(1012.0, 1900.0));
        let ask = compute_quick_ask_placement_in_work(work2, mon2_scale, 188.0);
        assert_eq!(ask.rect_phys.width, 560);
        assert_eq!(ask.rect_phys.height, 235);
        assert_eq!(ask.rect_phys.x, -796); // -1022 + (1012 - 560) / 2
        assert!(ask.rect_phys.x >= -1022 && ask.rect_phys.right() <= -10);

        // Popup beside snip on Monitor 2 at 1.25x fits to the right where 1.75x would have failed.
        let snip = ScreenRect {
            x: -1000,
            y: 300,
            width: 250,
            height: 200,
        };
        let pos = compute_popup_pos_in_monitor_with_width(
            Some(snip),
            mon2_phys,
            mon2_scale,
            POPUP_WIDTH,
            260.0,
        );
        let placed = WindowPlacement::from_logical(pos, Vec2::new(POPUP_WIDTH, 260.0), mon2_scale);
        assert_eq!(placed.rect_phys.x, -750 + 15); // snip.right() + 12 DIPs * 1.25
        assert_eq!(placed.rect_phys.width, 560);
        assert!(placed.rect_phys.right() <= mon2_phys.right());
    }

    #[test]
    fn zoomed_out_placements_preserve_effective_scale_below_one() {
        let work = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1040.0));
        let zoom = 0.8_f32;

        // 100% DPI at 0.8 zoom: 600x398 logical -> 480x318 physical, centered in work area.
        let settings = settings_placement_in_work(work, zoom, Vec2::new(600.0, 398.0));
        assert_eq!(settings.scale, zoom);
        assert_eq!(settings.size_logical, Vec2::new(600.0, 398.0));
        assert_eq!(settings.rect_phys.width, 480);
        assert_eq!(settings.rect_phys.height, 318);
        assert_eq!(settings.rect_phys.x, 720);
        assert_eq!(settings.rect_phys.y, 361);

        // Quick Ask, Toast, and Popup also preserve sub-1.0 effective scale.
        let ask = compute_quick_ask_placement_in_work(work, zoom, 188.0);
        assert_eq!(ask.scale, zoom);
        assert_eq!(
            ask.rect_phys.width,
            (QUICK_ASK_POPUP_WIDTH * zoom).round() as i32
        );
        assert_eq!(ask.rect_phys.height, (188.0 * zoom).round() as i32);

        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let toast = compute_toast_placement_in_monitor(mon, zoom, 340.0, 70.0);
        assert_eq!(toast.scale, zoom);
        assert_eq!(toast.rect_phys.width, 272);
        assert_eq!(toast.rect_phys.height, 56);

        // Degenerate scales still fall back safely to 1.0.
        for bad in [0.0, -0.5, f32::NAN, f32::INFINITY] {
            assert_eq!(sanitize_scale(bad), 1.0);
        }
    }
}
