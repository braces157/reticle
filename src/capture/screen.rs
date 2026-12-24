use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::{resize, FilterType};
use image::{ExtendedColorType, ImageBuffer, ImageEncoder, Rgba};
use thiserror::Error;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors,
    GdiFlush, GetDC, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO, SRCCOPY,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

/// Minimum valid snip dimension in physical pixels (ignores accidental tiny drags).
pub const MIN_SNIP_SIZE: i32 = 8;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("virtual screen has invalid dimensions ({width}x{height})")]
    InvalidScreenBounds { width: i32, height: i32 },
    #[error("Win32 GDI call failed ({call}): {detail}")]
    GdiFailed { call: &'static str, detail: String },
    #[error("selection too small ({width}x{height} px; minimum {MIN_SNIP_SIZE}x{MIN_SNIP_SIZE} px)")]
    SelectionTooSmall { width: i32, height: i32 },
    #[error("failed to encode PNG: {0}")]
    PngEncode(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    pub fn from_points(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        let left = x1.min(x2);
        let top = y1.min(y2);
        let right = x1.max(x2);
        let bottom = y1.max(y2);
        Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }

    pub fn is_valid_snip(&self) -> bool {
        self.width >= MIN_SNIP_SIZE && self.height >= MIN_SNIP_SIZE
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub fn contains_point(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn clamp_to(&self, bounds: ScreenRect) -> Self {
        let left = self.x.max(bounds.x).min(bounds.right());
        let top = self.y.max(bounds.y).min(bounds.bottom());
        let right = self.right().max(bounds.x).min(bounds.right());
        let bottom = self.bottom().max(bounds.y).min(bounds.bottom());
        Self {
            x: left,
            y: top,
            width: (right - left).max(0),
            height: (bottom - top).max(0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VirtualScreenCapture {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: i32,
    pub height: i32,
    /// Top-down 32-bit BGRA pixels (4 bytes per pixel).
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CroppedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub screen_rect: ScreenRect,
}

impl CroppedImage {
    #[cfg(test)]
    pub fn to_captured_region(&self) -> Result<CapturedRegion, CaptureError> {
        let png_bytes = encode_rgba_to_png(self.width, self.height, &self.rgba)?;
        Ok(CapturedRegion {
            png_bytes,
            screen_rect: self.screen_rect,
        })
    }

    pub fn encode_vision_jpeg_sized(
        &self,
        max_edge: u32,
        quality: u8,
    ) -> Result<(Vec<u8>, u32, u32), CaptureError> {
        encode_rgba_to_vision_jpeg_sized(self.width, self.height, &self.rgba, max_edge, quality)
    }
}

pub const VISION_EDGE_DEFAULT: u32 = 1024;
pub const VISION_QUALITY_DEFAULT: u8 = 80;
pub const VISION_EDGE_OCR: u32 = 1280;
pub const VISION_QUALITY_OCR: u8 = 82;

pub fn encode_rgba_to_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, CaptureError> {
    let mut png_bytes = Vec::with_capacity(((width as usize) * (height as usize)) / 2);
    let encoder = PngEncoder::new_with_quality(
        &mut png_bytes,
        CompressionType::Fast,
        PngFilterType::Sub,
    );
    encoder
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|e| CaptureError::PngEncode(e.to_string()))?;
    Ok(png_bytes)
}

#[cfg(test)]
pub fn encode_rgba_to_vision_jpeg(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, CaptureError> {
    encode_rgba_to_vision_jpeg_sized(
        width,
        height,
        rgba,
        VISION_EDGE_DEFAULT,
        VISION_QUALITY_DEFAULT,
    )
    .map(|(bytes, _, _)| bytes)
}

pub fn encode_rgba_to_vision_jpeg_sized(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_edge: u32,
    quality: u8,
) -> Result<(Vec<u8>, u32, u32), CaptureError> {
    let (enc_w, enc_h, rgb): (u32, u32, Vec<u8>) = if width > max_edge || height > max_edge {
        let scale = (max_edge as f32 / width.max(height) as f32).min(1.0);
        let target_w = ((width as f32 * scale).round() as u32).max(1);
        let target_h = ((height as f32 * scale).round() as u32).max(1);
        let src = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(width, height, rgba)
            .ok_or_else(|| CaptureError::PngEncode("invalid RGBA buffer length".to_string()))?;
        let resized = resize(&src, target_w, target_h, FilterType::Triangle);
        let mut rgb = Vec::with_capacity((target_w as usize) * (target_h as usize) * 3);
        for px in resized.as_raw().as_chunks::<4>().0 {
            rgb.extend_from_slice(&px[..3]);
        }
        (target_w, target_h, rgb)
    } else {
        let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for px in rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&px[..3]);
        }
        (width, height, rgb)
    };

    let mut jpeg_bytes = Vec::with_capacity((enc_w as usize * enc_h as usize) / 4);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
    encoder
        .encode(&rgb, enc_w, enc_h, ExtendedColorType::Rgb8)
        .map_err(|e| CaptureError::PngEncode(format!("JPEG encode failed: {e}")))?;
    Ok((jpeg_bytes, enc_w, enc_h))
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub struct CapturedRegion {
    pub png_bytes: Vec<u8>,
    pub screen_rect: ScreenRect,
}

impl VirtualScreenCapture {
    pub fn bounds(&self) -> ScreenRect {
        ScreenRect {
            x: self.origin_x,
            y: self.origin_y,
            width: self.width,
            height: self.height,
        }
    }

    /// Converts the full virtual desktop capture directly from BGRA into an `egui::ColorImage`
    /// in a single pass, avoiding a 30MB+ intermediate RGBA allocation + copy on HiDPI multi-monitor setups.
    pub fn to_color_image(&self) -> egui::ColorImage {
        let pixels = self
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| egui::Color32::from_rgb(px[2], px[1], px[0]))
            .collect();
        egui::ColorImage::new([self.width as usize, self.height as usize], pixels)
    }

    /// Crops a rectangle in virtual-screen coordinates into opaque RGBA pixels.
    /// Rejects selections smaller than `MIN_SNIP_SIZE`x`MIN_SNIP_SIZE`.
    pub fn crop_to_rgba(&self, screen_rect: ScreenRect) -> Result<CroppedImage, CaptureError> {
        let clamped = screen_rect.clamp_to(self.bounds());
        if !clamped.is_valid_snip() {
            return Err(CaptureError::SelectionTooSmall {
                width: clamped.width,
                height: clamped.height,
            });
        }

        let rel_x = (clamped.x - self.origin_x) as usize;
        let rel_y = (clamped.y - self.origin_y) as usize;
        let crop_w = clamped.width as usize;
        let crop_h = clamped.height as usize;
        let full_w = self.width as usize;

        let mut rgba = vec![0u8; crop_w * crop_h * 4];
        for row in 0..crop_h {
            let src_row_start = ((rel_y + row) * full_w + rel_x) * 4;
            let dst_row_start = row * crop_w * 4;
            let src_slice = &self.bgra[src_row_start..src_row_start + crop_w * 4];
            let dst_slice = &mut rgba[dst_row_start..dst_row_start + crop_w * 4];
            for (src, dst) in src_slice
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_slice.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
        }

        Ok(CroppedImage {
            width: crop_w as u32,
            height: crop_h as u32,
            rgba,
            screen_rect: clamped,
        })
    }

    #[cfg(test)]
    pub fn crop_to_png(&self, screen_rect: ScreenRect) -> Result<CapturedRegion, CaptureError> {
        self.crop_to_rgba(screen_rect)?.to_captured_region()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    pub rect: ScreenRect,
    pub hmonitor: isize,
}

/// Enumerates all active display monitors in physical virtual-screen coordinates with their `HMONITOR`.
pub fn monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn enum_proc(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: `data` points to a valid `Vec<MonitorInfo>` alive for the duration of EnumDisplayMonitors.
        let out = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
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
                out.push(MonitorInfo {
                    rect: ScreenRect {
                        x: r.left,
                        y: r.top,
                        width: w,
                        height: h,
                    },
                    hmonitor: monitor.0 as isize,
                });
            }
        }
        BOOL(1)
    }

    let mut list = Vec::new();
    // SAFETY: Standard read-only Win32 monitor enumeration with a stack-owned Vec pointer.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM((&raw mut list) as isize),
        );
    }
    list
}

/// Enumerates all active display monitors in physical virtual-screen coordinates.
pub fn monitor_rects() -> Vec<ScreenRect> {
    monitors().into_iter().map(|m| m.rect).collect()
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

/// Enumerates visible, non-cloaked top-level windows in front-to-back Z-order using DWM
/// extended frame bounds (excluding invisible drop-shadow padding and Reticle's own windows).
pub fn visible_windows(bounds: ScreenRect) -> Vec<WindowCandidate> {
    struct EnumState {
        self_pid: u32,
        bounds: ScreenRect,
        out: Vec<WindowCandidate>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` points to a stack-owned `EnumState` alive for the duration of `EnumWindows`.
        let state = unsafe { &mut *(data.0 as *mut EnumState) };

        // SAFETY: Read-only Win32 window visibility/state queries on an enumerated top-level HWND.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }

            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == state.self_pid {
                return BOOL(1);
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
                return BOOL(1);
            }

            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_LAYERED.0) != 0 && (ex_style & WS_EX_TRANSPARENT.0) != 0 {
                return BOOL(1);
            }

            let mut class_buf = [0u16; 128];
            let class_len = GetClassNameW(hwnd, &mut class_buf) as usize;
            let class_name = String::from_utf16_lossy(&class_buf[..class_len]);
            if is_ignored_window_class(&class_name) {
                return BOOL(1);
            }

            let mut title_buf = [0u16; 256];
            let title_len = GetWindowTextW(hwnd, &mut title_buf) as usize;
            let mut title = String::from_utf16_lossy(&title_buf[..title_len])
                .trim()
                .to_string();

            let is_taskbar = is_taskbar_class(&class_name);
            if is_taskbar && title.is_empty() {
                title = "Taskbar".to_string();
            }

            // Skip untitled tool/helper windows (IME, shadows, invisible overlays), except taskbar.
            if !is_taskbar && (ex_style & WS_EX_TOOLWINDOW.0) != 0 && title.is_empty() {
                return BOOL(1);
            }

            let mut wr = RECT::default();
            let got_rect = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut wr).cast(),
                std::mem::size_of_val(&wr) as u32,
            )
            .is_ok()
                || GetWindowRect(hwnd, &mut wr).is_ok();
            if !got_rect {
                return BOOL(1);
            }

            let rect = ScreenRect {
                x: wr.left,
                y: wr.top,
                width: wr.right - wr.left,
                height: wr.bottom - wr.top,
            }
            .clamp_to(state.bounds);

            if rect.is_valid_snip() {
                state.out.push(WindowCandidate {
                    hwnd: hwnd.0 as isize,
                    rect,
                    title,
                });
            }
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
        let bitmap = CreateDIBSection(
            Some(mem_dc_guard.0),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
        .map_err(|e| CaptureError::GdiFailed {
            call: "CreateDIBSection",
            detail: e.to_string(),
        })?;
        if bitmap.is_invalid() || bits.is_null() {
            return Err(CaptureError::GdiFailed {
                call: "CreateDIBSection",
                detail: std::io::Error::last_os_error().to_string(),
            });
        }
        let bitmap_guard = BitmapGuard(bitmap);

        let prev_obj = SelectObject(mem_dc_guard.0, HGDIOBJ(bitmap_guard.0.0));
        let blt_res = BitBlt(
            mem_dc_guard.0,
            0,
            0,
            width,
            height,
            Some(screen_dc_guard.0),
            origin_x,
            origin_y,
            SRCCOPY | CAPTUREBLT,
        )
        .or_else(|_| {
            // Fallback without CAPTUREBLT for drivers/sessions that disallow layered window capture.
            BitBlt(
                mem_dc_guard.0,
                0,
                0,
                width,
                height,
                Some(screen_dc_guard.0),
                origin_x,
                origin_y,
                SRCCOPY,
            )
        });
        if let Err(err) = blt_res {
            let _ = SelectObject(mem_dc_guard.0, prev_obj);
            return Err(CaptureError::GdiFailed {
                call: "BitBlt",
                detail: err.to_string(),
            });
        }

        let _ = GdiFlush();
        let _ = SelectObject(mem_dc_guard.0, prev_obj);
        let byte_len = (width as usize) * (height as usize) * 4;
        let bgra = std::slice::from_raw_parts(bits as *const u8, byte_len).to_vec();

        Ok(VirtualScreenCapture {
            origin_x,
            origin_y,
            width,
            height,
            bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_from_points_normalizes_all_drag_directions() {
        assert_eq!(
            ScreenRect::from_points(100, 200, 40, 50),
            ScreenRect {
                x: 40,
                y: 50,
                width: 60,
                height: 150
            }
        );
        assert_eq!(
            ScreenRect::from_points(-300, 10, -100, 90),
            ScreenRect {
                x: -300,
                y: 10,
                width: 200,
                height: 80
            }
        );
    }

    #[test]
    fn rejects_tiny_accidental_drags() {
        let capture = VirtualScreenCapture {
            origin_x: 0,
            origin_y: 0,
            width: 32,
            height: 32,
            bgra: vec![255; 32 * 32 * 4],
        };
        let err = capture
            .crop_to_png(ScreenRect {
                x: 5,
                y: 5,
                width: 7,
                height: 12,
            })
            .expect_err("7x12 must be rejected");
        assert!(matches!(err, CaptureError::SelectionTooSmall { .. }));
    }

    #[test]
    fn crops_negative_monitor_origin_and_encodes_valid_png() {
        let w = 20;
        let h = 20;
        let mut bgra = vec![0u8; w * h * 4];
        for px in bgra.as_chunks_mut::<4>().0 {
            px[0] = 10;
            px[1] = 20;
            px[2] = 30;
            px[3] = 255;
        }
        let capture = VirtualScreenCapture {
            origin_x: -100,
            origin_y: -50,
            width: w as i32,
            height: h as i32,
            bgra,
        };
        let cropped = capture
            .crop_to_png(ScreenRect {
                x: -95,
                y: -45,
                width: 10,
                height: 12,
            })
            .expect("valid 10x12 crop");
        assert_eq!(cropped.screen_rect.width, 10);
        assert_eq!(cropped.screen_rect.height, 12);

        let decoded = image::load_from_memory(&cropped.png_bytes)
            .expect("valid png")
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (10, 12));
        assert_eq!(decoded.get_pixel(0, 0).0, [30, 20, 10, 255]);
    }

    #[test]
    fn vision_jpeg_downscales_oversized_snips_and_emits_valid_jpeg() {
        let w = 1920u32;
        let h = 1080u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for (idx, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = (idx % 255) as u8;
            px[1] = 40;
            px[2] = 90;
            px[3] = 255;
        }
        let jpeg = encode_rgba_to_vision_jpeg(w, h, &rgba).expect("valid vision jpeg");
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]), "must be JPEG");
        let decoded = image::load_from_memory(&jpeg).expect("decodable jpeg");
        assert_eq!(decoded.width(), 1024);
        assert_eq!(decoded.height(), 576);

        let (ocr_jpeg, ow, oh) =
            encode_rgba_to_vision_jpeg_sized(w, h, &rgba, VISION_EDGE_OCR, VISION_QUALITY_OCR)
                .expect("valid ocr vision jpeg");
        assert!(ocr_jpeg.starts_with(&[0xFF, 0xD8, 0xFF]), "must be JPEG");
        assert_eq!((ow, oh), (1280, 720));
    }

    #[test]
    fn screen_rect_contains_point_uses_half_open_bounds() {
        let r = ScreenRect {
            x: 10,
            y: 20,
            width: 100,
            height: 50,
        };
        assert!(r.contains_point(10, 20));
        assert!(r.contains_point(109, 69));
        assert!(!r.contains_point(110, 20));
        assert!(!r.contains_point(10, 70));
        assert!(!r.contains_point(9, 20));
    }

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
