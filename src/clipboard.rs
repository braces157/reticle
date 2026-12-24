use std::path::Path;
use std::ptr::copy_nonoverlapping;
use std::thread;
use std::time::Duration;
use thiserror::Error;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_BITFIELDS, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

const CLIPBOARD_RETRIES: usize = 3;
const CLIPBOARD_BACKOFF: Duration = Duration::from_millis(25);
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
const DROPEFFECT_COPY: u32 = 1;

#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("invalid image buffer ({width}x{height}, {actual_len} bytes; expected {expected_len})")]
    InvalidImageBuffer {
        width: usize,
        height: usize,
        actual_len: usize,
        expected_len: usize,
    },
    #[error("Windows clipboard is busy or unavailable: {0}")]
    AccessFailed(String),
}

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: Always paired with a successful `OpenClipboard(...)`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn with_open_clipboard<T, F>(mut op: F) -> Result<T, ClipboardError>
where
    F: FnMut() -> Result<T, String>,
{
    // SAFETY: Read-only lookup of our own uniquely titled root viewport HWND.
    let owner_hwnd = unsafe {
        FindWindowW(None, w!("Reticle"))
            .ok()
            .filter(|h| !h.is_invalid())
    };
    let mut last_err = None;
    for attempt in 0..CLIPBOARD_RETRIES {
        // SAFETY: Standard Win32 clipboard lock scoped to `ClipboardGuard`.
        let open_res = unsafe { OpenClipboard(owner_hwnd) };
        match open_res {
            Ok(()) => {
                let _guard = ClipboardGuard;
                match op() {
                    Ok(v) => return Ok(v),
                    Err(err) => last_err = Some(err),
                }
            }
            Err(err) => {
                last_err = Some(err.to_string());
            }
        }
        if attempt + 1 < CLIPBOARD_RETRIES {
            thread::sleep(CLIPBOARD_BACKOFF);
        }
    }
    Err(ClipboardError::AccessFailed(
        last_err.unwrap_or_else(|| "unknown clipboard error".to_string()),
    ))
}

fn alloc_hglobal_bytes(bytes: &[u8]) -> Result<HGLOBAL, String> {
    // SAFETY: `bytes` is a valid slice and `hmem` is freed on `GlobalLock` failure.
    unsafe {
        let hmem =
            GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| format!("GlobalAlloc: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("GlobalLock returned null".to_string());
        }
        copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(hmem);
        Ok(hmem)
    }
}

fn set_clipboard_data_no_empty(format: u32, hmem: HGLOBAL) -> Result<(), String> {
    // SAFETY: Caller holds open clipboard lock, already emptied it, and owns `hmem`
    // until `SetClipboardData` succeeds.
    unsafe {
        match SetClipboardData(format, Some(HANDLE(hmem.0))) {
            Ok(_) => Ok(()),
            Err(err) => {
                let _ = GlobalFree(Some(hmem));
                Err(format!("SetClipboardData({format}): {err}"))
            }
        }
    }
}

fn set_clipboard_hglobal(format: u32, hmem: HGLOBAL) -> Result<(), String> {
    // SAFETY: Caller holds open clipboard lock and owns `hmem` until `SetClipboardData` succeeds.
    unsafe {
        let _ = EmptyClipboard();
    }
    set_clipboard_data_no_empty(format, hmem)
}

/// Strips Windows extended-length verbatim path prefixes (`\\?\UNC\` -> `\\`, `\\?\` -> ``)
/// so Explorer, Discord, Slack, and other shell targets accept pasted paths cleanly.
pub(crate) fn strip_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    }
}

/// Builds a `CF_HDROP` payload: 20-byte `DROPFILES` header (`pFiles = 20`, `fWide = 1`)
/// followed by NUL-terminated UTF-16LE paths and a final terminating NUL code unit.
pub(crate) fn build_dropfiles_bytes(paths: &[&Path]) -> Vec<u8> {
    const DROPFILES_HEADER_LEN: u32 = 20;
    let mut out = Vec::with_capacity(DROPFILES_HEADER_LEN as usize + paths.len() * 64 + 2);
    out.extend_from_slice(&DROPFILES_HEADER_LEN.to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0i32.to_le_bytes()); // fNC
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide (UTF-16LE)
    for path in paths {
        let normalized = strip_verbatim_prefix(path);
        for unit in normalized.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn copy_file_path(path: &Path) -> Result<(), ClipboardError> {
    let dropfiles = build_dropfiles_bytes(&[path]);
    let drop_effect = DROPEFFECT_COPY.to_le_bytes();

    with_open_clipboard(|| unsafe {
        EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
        let hdrop = alloc_hglobal_bytes(&dropfiles)?;
        set_clipboard_data_no_empty(CF_HDROP, hdrop)?;

        let effect_fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if effect_fmt != 0 {
            let heffect = alloc_hglobal_bytes(&drop_effect)?;
            set_clipboard_data_no_empty(effect_fmt, heffect)?;
        }
        Ok(())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardContent {
    Text(String),
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

pub fn copy_text(text: &str) -> Result<(), ClipboardError> {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * std::mem::size_of::<u16>();

    with_open_clipboard(|| unsafe {
        let hmem =
            GlobalAlloc(GMEM_MOVEABLE, byte_len).map_err(|e| format!("GlobalAlloc: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("GlobalLock returned null".to_string());
        }
        copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
        let _ = GlobalUnlock(hmem);
        set_clipboard_hglobal(CF_UNICODETEXT, hmem)
    })
}

pub fn copy_rgba_image(width: usize, height: usize, rgba: &[u8]) -> Result<(), ClipboardError> {
    let expected_len = width.saturating_mul(height).saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() != expected_len {
        return Err(ClipboardError::InvalidImageBuffer {
            width,
            height,
            actual_len: rgba.len(),
            expected_len,
        });
    }

    let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let row_bytes = width * 4;
    let total_bytes = hdr_size + row_bytes * height;

    with_open_clipboard(|| unsafe {
        let hmem =
            GlobalAlloc(GMEM_MOVEABLE, total_bytes).map_err(|e| format!("GlobalAlloc: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("GlobalLock returned null".to_string());
        }

        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: width as i32,
            biHeight: height as i32, // Bottom-up DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: (row_bytes * height) as u32,
            ..Default::default()
        };
        copy_nonoverlapping(&hdr as *const BITMAPINFOHEADER as *const u8, ptr, hdr_size);

        let dst_pixels = ptr.add(hdr_size);
        for dst_row in 0..height {
            let src_row = height - 1 - dst_row;
            let src_slice = &rgba[src_row * row_bytes..(src_row + 1) * row_bytes];
            let dst_slice = std::slice::from_raw_parts_mut(
                dst_pixels.add(dst_row * row_bytes),
                row_bytes,
            );
            for (s, d) in src_slice
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_slice.as_chunks_mut::<4>().0.iter_mut())
            {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        let _ = GlobalUnlock(hmem);
        set_clipboard_hglobal(CF_DIB, hmem)
    })
}

fn extract_bitfield_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let shifted_mask = mask >> shift;
    let val = (pixel & mask) >> shift;
    if shifted_mask == 0xFF {
        val as u8
    } else {
        ((val.saturating_mul(255) + shifted_mask / 2) / shifted_mask).min(255) as u8
    }
}

fn decode_dib_bytes(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let min_hdr = std::mem::size_of::<BITMAPINFOHEADER>();
    if bytes.len() < min_hdr {
        return None;
    }
    // SAFETY: `bytes.len() >= size_of::<BITMAPINFOHEADER>()` and `read_unaligned` handles alignment.
    let hdr = unsafe { std::ptr::read_unaligned(bytes.as_ptr() as *const BITMAPINFOHEADER) };
    let hdr_size = hdr.biSize as usize;
    if hdr_size < min_hdr || hdr_size > bytes.len() {
        return None;
    }
    let width = hdr.biWidth;
    let raw_height = hdr.biHeight;
    if width <= 0 || raw_height == 0 {
        return None;
    }
    let w = width as usize;
    let h = raw_height.unsigned_abs() as usize;
    let top_down = raw_height < 0;
    let bpp = hdr.biBitCount;
    if bpp != 32 && bpp != 24 {
        return None;
    }
    if hdr.biCompression != BI_RGB.0 && hdr.biCompression != BI_BITFIELDS.0 {
        return None;
    }
    if bpp == 24 && hdr.biCompression == BI_BITFIELDS.0 {
        return None;
    }

    // Standard BITMAPINFOHEADER (40 bytes) with BI_BITFIELDS appends 12 bytes of channel masks.
    // BITMAPV4HEADER / BITMAPV5HEADER embed those masks at byte offsets 40..52 inside the header.
    let extra_masks = if hdr.biCompression == BI_BITFIELDS.0 && hdr_size == min_hdr {
        12
    } else {
        0
    };
    let custom_masks = if hdr.biCompression == BI_BITFIELDS.0 {
        if (hdr_size > min_hdr && hdr_size < min_hdr + 12) || bytes.len() < min_hdr + 12 {
            return None;
        }
        let r_mask = u32::from_le_bytes(bytes[min_hdr..min_hdr + 4].try_into().ok()?);
        let g_mask = u32::from_le_bytes(bytes[min_hdr + 4..min_hdr + 8].try_into().ok()?);
        let b_mask = u32::from_le_bytes(bytes[min_hdr + 8..min_hdr + 12].try_into().ok()?);
        if (r_mask, g_mask, b_mask) == (0x00FF_0000, 0x0000_FF00, 0x0000_00FF) {
            None
        } else {
            Some((r_mask, g_mask, b_mask))
        }
    } else {
        None
    };

    let palette_bytes = (hdr.biClrUsed as usize).saturating_mul(4);
    let pixel_offset = hdr_size.checked_add(extra_masks)?.checked_add(palette_bytes)?;
    let bytes_per_px = (bpp / 8) as usize;
    let src_stride = (w * bytes_per_px).div_ceil(4) * 4;
    let needed = pixel_offset.checked_add(src_stride.checked_mul(h)?)?;
    if bytes.len() < needed {
        return None;
    }

    let pixels = &bytes[pixel_offset..];
    let mut rgba = vec![0u8; w * h * 4];
    for dst_row in 0..h {
        let src_row = if top_down { dst_row } else { h - 1 - dst_row };
        let src = &pixels[src_row * src_stride..src_row * src_stride + w * bytes_per_px];
        let dst = &mut rgba[dst_row * w * 4..(dst_row + 1) * w * 4];
        if bpp == 32 {
            if let Some((r_mask, g_mask, b_mask)) = custom_masks {
                for (s, d) in src
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                {
                    let px = u32::from_le_bytes(*s);
                    d[0] = extract_bitfield_channel(px, r_mask);
                    d[1] = extract_bitfield_channel(px, g_mask);
                    d[2] = extract_bitfield_channel(px, b_mask);
                    d[3] = 255;
                }
            } else {
                for (s, d) in src
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
        } else {
            for (s, d) in src
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0.iter_mut())
            {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
    }
    Some((w as u32, h as u32, rgba))
}

pub fn read_clipboard_content() -> Result<Option<ClipboardContent>, ClipboardError> {
    with_open_clipboard(|| unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok()
            && let Ok(handle) = GetClipboardData(CF_UNICODETEXT)
        {
            let hmem = HGLOBAL(handle.0);
            let byte_len = GlobalSize(hmem);
            let ptr = GlobalLock(hmem) as *const u16;
            if !ptr.is_null() && byte_len >= 2 {
                let max_u16 = byte_len / 2;
                let slice = std::slice::from_raw_parts(ptr, max_u16);
                let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(max_u16);
                let text = String::from_utf16_lossy(&slice[..nul_pos]);
                let _ = GlobalUnlock(hmem);
                if !text.trim().is_empty() {
                    return Ok(Some(ClipboardContent::Text(text)));
                }
            } else if !ptr.is_null() {
                let _ = GlobalUnlock(hmem);
            }
        }

        for fmt in [CF_DIBV5, CF_DIB] {
            if IsClipboardFormatAvailable(fmt).is_ok()
                && let Ok(handle) = GetClipboardData(fmt)
            {
                let hmem = HGLOBAL(handle.0);
                let byte_len = GlobalSize(hmem);
                let ptr = GlobalLock(hmem) as *const u8;
                if !ptr.is_null() && byte_len > 0 {
                    let slice = std::slice::from_raw_parts(ptr, byte_len);
                    let decoded = decode_dib_bytes(slice);
                    let _ = GlobalUnlock(hmem);
                    if let Some((width, height, rgba)) = decoded {
                        return Ok(Some(ClipboardContent::Image {
                            width,
                            height,
                            rgba,
                        }));
                    }
                } else if !ptr.is_null() {
                    let _ = GlobalUnlock(hmem);
                }
            }
        }

        Ok(None)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_or_mismatched_image_buffers() {
        let err = copy_rgba_image(0, 10, &[]).expect_err("zero width must fail");
        assert!(matches!(err, ClipboardError::InvalidImageBuffer { .. }));

        let err2 = copy_rgba_image(4, 4, &[0u8; 10]).expect_err("short buffer must fail");
        assert!(matches!(
            err2,
            ClipboardError::InvalidImageBuffer {
                width: 4,
                height: 4,
                actual_len: 10,
                expected_len: 64
            }
        ));
    }

    #[test]
    fn decodes_bottom_up_32bit_and_24bit_dibs_accurately() {
        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: 2,
            biHeight: 2, // bottom-up
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut buf = vec![0u8; hdr_size + 16];
        unsafe {
            copy_nonoverlapping(&hdr as *const BITMAPINFOHEADER as *const u8, buf.as_mut_ptr(), hdr_size);
        }
        // Bottom row (row 1): blue=(10,20,30) in BGRA -> RGBA=(30,20,10,255)
        buf[hdr_size..hdr_size + 8].copy_from_slice(&[10, 20, 30, 0, 40, 50, 60, 0]);
        // Top row (row 0): BGRA=(1,2,3) -> RGBA=(3,2,1,255)
        buf[hdr_size + 8..hdr_size + 16].copy_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);

        let (w, h, rgba) = decode_dib_bytes(&buf).expect("valid 32-bit DIB");
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[0..4], &[3, 2, 1, 255]);
        assert_eq!(&rgba[8..12], &[30, 20, 10, 255]);
    }

    #[test]
    fn decodes_bitfields_dib_with_rgba_channel_masks() {
        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: 1,
            biHeight: -1, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_BITFIELDS.0,
            ..Default::default()
        };
        let mut buf = vec![0u8; hdr_size + 12 + 4];
        unsafe {
            copy_nonoverlapping(
                &hdr as *const BITMAPINFOHEADER as *const u8,
                buf.as_mut_ptr(),
                hdr_size,
            );
        }
        // RGBA masks: R=0x000000FF, G=0x0000FF00, B=0x00FF0000
        buf[hdr_size..hdr_size + 4].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        buf[hdr_size + 4..hdr_size + 8].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        buf[hdr_size + 8..hdr_size + 12].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        // Pixel bytes in RGBA order: R=200, G=100, B=50, A=0
        buf[hdr_size + 12..hdr_size + 16].copy_from_slice(&[200, 100, 50, 0]);

        let (w, h, rgba) = decode_dib_bytes(&buf).expect("valid BI_BITFIELDS DIB");
        assert_eq!((w, h), (1, 1));
        assert_eq!(&rgba, &[200, 100, 50, 255]);
    }

    #[test]
    fn strip_verbatim_prefix_normalizes_local_and_unc_paths() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"C:\Videos\clip.mp4")),
            r"C:\Videos\clip.mp4"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Videos\clip.mp4")),
            r"C:\Videos\clip.mp4"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\clip.mp4")),
            r"\\server\share\clip.mp4"
        );
    }

    #[test]
    fn build_dropfiles_bytes_matches_utf16_dropfiles_layout() {
        let path = Path::new(r"\\?\C:\Clips\demo.mp4");
        let bytes = build_dropfiles_bytes(&[path]);

        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 20);
        assert_eq!(i32::from_le_bytes(bytes[4..8].try_into().unwrap()), 0);
        assert_eq!(i32::from_le_bytes(bytes[8..12].try_into().unwrap()), 0);
        assert_eq!(i32::from_le_bytes(bytes[12..16].try_into().unwrap()), 0);
        assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);

        let mut expected_payload: Vec<u16> = r"C:\Clips\demo.mp4".encode_utf16().collect();
        expected_payload.push(0); // path terminator
        expected_payload.push(0); // list terminator (double-NUL)

        let payload_u16: Vec<u16> = bytes[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes(*chunk))
            .collect();
        assert_eq!(bytes.len(), 20 + expected_payload.len() * 2);
        assert_eq!(payload_u16, expected_payload);
    }
}
