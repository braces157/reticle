use super::{CaptureError, ScreenRect, VirtualScreenCapture};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW,
    HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    pub rect: ScreenRect,
    pub hmonitor: isize,
    /// Effective Windows DPI (`96` = 100%, `120` = 125%, `168` = 175%, etc.).
    pub dpi: u32,
}

impl MonitorInfo {
    /// Monitor DPI scale factor relative to 96 DPI (`>= 1.0`).
    pub fn scale_factor(self) -> f32 {
        self.dpi.max(96) as f32 / 96.0
    }
}

fn enumerate_monitors<T>(map: fn(HMONITOR, ScreenRect, u32) -> T) -> Vec<T> {
    struct State<T> {
        map: fn(HMONITOR, ScreenRect, u32) -> T,
        out: Vec<T>,
    }

    unsafe extern "system" fn enum_proc<T>(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: `data` points to a valid `State<T>` alive for the duration of EnumDisplayMonitors.
        let state = unsafe { &mut *(data.0 as *mut State<T>) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info.cbSize` is initialized and `monitor` is supplied by Windows.
        if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            let r = info.rcMonitor;
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w > 0 && h > 0 {
                let mut dpi_x = 96u32;
                let mut dpi_y = 96u32;
                // SAFETY: `monitor` is supplied by Windows and outputs are initialized locals.
                unsafe {
                    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
                }
                let rect = ScreenRect {
                    x: r.left,
                    y: r.top,
                    width: w,
                    height: h,
                };
                state.out.push((state.map)(monitor, rect, dpi_x.max(96)));
            }
        }
        BOOL(1)
    }

    let mut state = State {
        map,
        out: Vec::new(),
    };
    // SAFETY: Standard read-only Win32 monitor enumeration with a stack-owned State pointer.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc::<T>),
            LPARAM((&raw mut state) as isize),
        );
    }
    state.out
}

/// Enumerates all active display monitors in physical virtual-screen coordinates with their `HMONITOR` and effective DPI.
pub fn monitors() -> Vec<MonitorInfo> {
    enumerate_monitors(|monitor, rect, dpi| MonitorInfo {
        rect,
        hmonitor: monitor.0 as isize,
        dpi,
    })
}

/// Enumerates all active display monitors in physical virtual-screen coordinates.
pub fn monitor_rects() -> Vec<ScreenRect> {
    enumerate_monitors(|_, rect, _| rect)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCandidate {
    pub hwnd: isize,
    pub rect: ScreenRect,
    pub title: String,
}

fn is_ignored_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "Windows.Internal.Shell.TabProxyWindow"
            | "EdgeUiInputTopWndClass"
            | "DummyDWMListenerWindow"
            | "Shell_Dim"
            | "ForegroundStaging"
    )
}

fn is_taskbar_class(class_name: &str) -> bool {
    matches!(class_name, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

fn window_candidate(hwnd: HWND, self_pid: u32, bounds: ScreenRect) -> Option<WindowCandidate> {
    // SAFETY: Read-only Win32 window visibility/state queries on an enumerated top-level HWND.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }

        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == self_pid {
            return None;
        }

        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            std::mem::size_of_val(&cloaked) as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return None;
        }

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_LAYERED.0) != 0 && (ex_style & WS_EX_TRANSPARENT.0) != 0 {
            return None;
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf) as usize;
        let class_name = String::from_utf16_lossy(&class_buf[..class_len]);
        if is_ignored_window_class(&class_name) {
            return None;
        }

        let mut title_buf = [0u16; 256];
        let title_len = GetWindowTextW(hwnd, &mut title_buf) as usize;
        let mut title = String::from_utf16_lossy(&title_buf[..title_len]);
        if title.trim().len() != title.len() {
            title = title.trim().to_owned();
        }

        let is_taskbar = is_taskbar_class(&class_name);
        if is_taskbar && title.is_empty() {
            title = "Taskbar".to_string();
        }

        // Skip untitled tool/helper windows (IME, shadows, invisible overlays), except taskbar.
        if !is_taskbar && (ex_style & WS_EX_TOOLWINDOW.0) != 0 && title.is_empty() {
            return None;
        }

        let rect = window_bounds(hwnd)?.clamp_to(bounds);
        rect.is_valid_snip().then_some(WindowCandidate {
            hwnd: hwnd.0 as isize,
            rect,
            title,
        })
    }
}

// DWM excludes the invisible resize border included by GetWindowRect.
fn window_bounds(hwnd: HWND) -> Option<ScreenRect> {
    // SAFETY: Both queries write a RECT to the supplied stack storage.
    unsafe {
        let mut wr = RECT::default();
        let got_rect = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut wr).cast(),
            std::mem::size_of_val(&wr) as u32,
        )
        .is_ok()
            || GetWindowRect(hwnd, &mut wr).is_ok();
        got_rect.then_some(ScreenRect {
            x: wr.left,
            y: wr.top,
            width: wr.right - wr.left,
            height: wr.bottom - wr.top,
        })
    }
}

pub fn visible_windows(bounds: ScreenRect) -> Vec<WindowCandidate> {
    struct EnumState {
        self_pid: u32,
        bounds: ScreenRect,
        out: Vec<WindowCandidate>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` points to a stack-owned `EnumState` alive for the duration of `EnumWindows`.
        let state = unsafe { &mut *(data.0 as *mut EnumState) };

        if let Some(candidate) = window_candidate(hwnd, state.self_pid, state.bounds) {
            state.out.push(candidate);
        }
        BOOL(1)
    }

    // SAFETY: `GetCurrentProcessId` has no preconditions; `EnumWindows` is read-only.
    let mut state = EnumState {
        self_pid: unsafe { GetCurrentProcessId() },
        bounds,
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM((&raw mut state) as isize));
    }
    state.out
}

struct ScreenDcGuard(HDC);
impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: self.0 was acquired from GetDC(None) and has not been released yet.
            unsafe {
                ReleaseDC(None, self.0);
            }
        }
    }
}

struct MemDcGuard(HDC);
impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: self.0 was created by CreateCompatibleDC and is owned exclusively by this guard.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: self.0 is an owned HBITMAP that has been deselected from any DC.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

fn desktop_bitmap(
    dc: HDC,
    width: i32,
    height: i32,
) -> Result<(BitmapGuard, *const u8), CaptureError> {
    // SAFETY: The caller owns the DC. The DIB allocation is valid until the guard drops.
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // Top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap =
            CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).map_err(|e| {
                CaptureError::GdiFailed {
                    call: "CreateDIBSection",
                    detail: e.to_string(),
                }
            })?;
        let bitmap = BitmapGuard(bitmap);
        if bitmap.0.is_invalid() || bits.is_null() {
            return Err(CaptureError::GdiFailed {
                call: "CreateDIBSection",
                detail: std::io::Error::last_os_error().to_string(),
            });
        }
        Ok((bitmap, bits.cast()))
    }
}

pub fn capture_virtual_screen() -> Result<VirtualScreenCapture, CaptureError> {
    // SAFETY: GetSystemMetrics is thread-safe and reads OS virtual desktop geometry.
    let (origin_x, origin_y, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };

    let bounds = ScreenRect {
        x: origin_x,
        y: origin_y,
        width,
        height,
    };

    // HDR monitors come from Windows Graphics Capture. GDI meanwhile copies the other monitors,
    // each whole because parts of one can come out a shade off, and any area that no monitor was
    // found for.
    let monitors = super::hdr::query_monitor_color_infos();
    let hdr = super::hdr::HdrSnapshot::start(&monitors);
    let gdi_regions: Vec<ScreenRect> = match hdr {
        Some(_) => {
            let found: Vec<ScreenRect> = monitors.iter().map(|m| m.rect).collect();
            monitors
                .iter()
                .filter(|m| !m.is_hdr)
                .map(|m| m.rect)
                .chain(super::subtract_rects(bounds, &found))
                .collect()
        }
        None => vec![bounds],
    };
    let mut bgra = blit_regions(bounds, &gdi_regions)?;
    if let Some(hdr) = hdr {
        for rect in hdr.finish(bounds, &mut bgra) {
            let gdi = blit_screen(rect.x, rect.y, rect.width, rect.height)?;
            super::copy_tile(&mut bgra, bounds, rect, &gdi);
        }
    }

    Ok(VirtualScreenCapture {
        origin_x,
        origin_y,
        width,
        height,
        bgra,
    })
}

/// Copies one physical screen rectangle as top-down BGRA through GDI, without HDR tone mapping.
/// Cheap enough to poll, which scrolling capture does while content settles.
pub fn blit_screen(
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
) -> Result<Vec<u8>, CaptureError> {
    let rect = ScreenRect {
        x: origin_x,
        y: origin_y,
        width,
        height,
    };
    blit_regions(rect, &[rect])
}

/// Copies `regions` through GDI into one top-down BGRA buffer covering `bounds`. The caller
/// fills whatever lies outside them.
fn blit_regions(bounds: ScreenRect, regions: &[ScreenRect]) -> Result<Vec<u8>, CaptureError> {
    let ScreenRect { width, height, .. } = bounds;
    if width <= 0 || height <= 0 {
        return Err(CaptureError::InvalidScreenBounds { width, height });
    }

    // SAFETY: All GDI handles are checked for validity and released by RAII guards on every exit path.
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err(CaptureError::GdiFailed {
                call: "GetDC",
                detail: std::io::Error::last_os_error().to_string(),
            });
        }
        let screen_dc_guard = ScreenDcGuard(screen_dc);

        let mem_dc = CreateCompatibleDC(Some(screen_dc_guard.0));
        if mem_dc.is_invalid() {
            return Err(CaptureError::GdiFailed {
                call: "CreateCompatibleDC",
                detail: std::io::Error::last_os_error().to_string(),
            });
        }
        let mem_dc_guard = MemDcGuard(mem_dc);

        let (bitmap_guard, bits) = desktop_bitmap(mem_dc_guard.0, width, height)?;
        let prev_obj = SelectObject(mem_dc_guard.0, HGDIOBJ(bitmap_guard.0.0));
        if prev_obj.is_invalid() {
            return Err(CaptureError::GdiFailed {
                call: "SelectObject",
                detail: std::io::Error::last_os_error().to_string(),
            });
        }
        for region in regions {
            let blit = |flags| {
                BitBlt(
                    mem_dc_guard.0,
                    region.x - bounds.x,
                    region.y - bounds.y,
                    region.width,
                    region.height,
                    Some(screen_dc_guard.0),
                    region.x,
                    region.y,
                    flags,
                )
            };
            // Some drivers reject CAPTUREBLT for layered windows.
            let blt_res = blit(SRCCOPY | CAPTUREBLT).or_else(|_| blit(SRCCOPY));
            if let Err(err) = blt_res {
                let _ = SelectObject(mem_dc_guard.0, prev_obj);
                return Err(CaptureError::GdiFailed {
                    call: "BitBlt",
                    detail: err.to_string(),
                });
            }
        }

        let _ = GdiFlush();
        let _ = SelectObject(mem_dc_guard.0, prev_obj);
        let byte_len = (width as usize) * (height as usize) * 4;
        Ok(std::slice::from_raw_parts(bits, byte_len).to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visible_windows_clamps_candidates_to_bounds() {
        let bounds = ScreenRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        let wins = visible_windows(bounds);
        for w in wins {
            assert!(w.rect.is_valid_snip());
            assert!(w.rect.x >= bounds.x);
            assert!(w.rect.y >= bounds.y);
            assert!(w.rect.right() <= bounds.right());
            assert!(w.rect.bottom() <= bounds.bottom());
        }
    }
}
