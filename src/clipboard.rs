use crate::capture::swap_red_blue_opaque;
use std::path::Path;
use std::ptr::copy_nonoverlapping;
use std::thread;
use std::time::Duration;
use thiserror::Error;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::core::w;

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
    let owner_hwnd = crate::ui::window::find_own_window_by_title("Reticle");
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
        let effect_fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        let hdrop = alloc_hglobal_bytes(&dropfiles)?;
        let heffect = if effect_fmt != 0 {
            match alloc_hglobal_bytes(&drop_effect) {
                Ok(h) => Some(h),
                Err(err) => {
                    let _ = GlobalFree(Some(hdrop));
                    return Err(err);
                }
            }
        } else {
            None
        };

        if let Err(err) = EmptyClipboard() {
            let _ = GlobalFree(Some(hdrop));
            if let Some(h) = heffect {
                let _ = GlobalFree(Some(h));
            }
            return Err(format!("EmptyClipboard: {err}"));
        }

        if let Err(err) = set_clipboard_data_no_empty(CF_HDROP, hdrop) {
            if let Some(h) = heffect {
                let _ = GlobalFree(Some(h));
            }
            return Err(err);
        }

        if let Some(h) = heffect {
            set_clipboard_data_no_empty(effect_fmt, h)?;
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

fn write_clipboard(format: u32, len: usize, write: impl Fn(*mut u8)) -> Result<(), ClipboardError> {
    // SAFETY: The allocation is locked until the writer returns. Ownership passes to
    // Windows only on successful SetClipboardData, otherwise we free the allocation.
    with_open_clipboard(|| unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, len).map_err(|e| format!("GlobalAlloc: {e}"))?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("GlobalLock returned null".to_string());
        }
        write(ptr.cast());
        let _ = GlobalUnlock(hmem);
        set_clipboard_hglobal(format, hmem)
    })
}

pub fn copy_text(text: &str) -> Result<(), ClipboardError> {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * std::mem::size_of::<u16>();

    // SAFETY: The destination has byte_len bytes and does not overlap the source.
    write_clipboard(CF_UNICODETEXT, byte_len, |ptr| unsafe {
        copy_nonoverlapping(utf16.as_ptr().cast(), ptr, byte_len);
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
    // SAFETY: We write one header followed by exactly width * height four-byte pixels.
    write_clipboard(CF_DIB, hdr_size + expected_len, |ptr| unsafe {
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: width as i32,
            biHeight: height as i32, // Bottom-up DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: expected_len as u32,
            ..Default::default()
        };
        copy_nonoverlapping(&hdr as *const BITMAPINFOHEADER as *const u8, ptr, hdr_size);

        let mut dst = ptr.add(hdr_size).cast::<[u8; 4]>();
        for row in rgba.as_chunks::<4>().0.chunks_exact(width).rev() {
            for &pixel in row {
                dst.write(swap_red_blue_opaque(pixel));
                dst = dst.add(1);
            }
        }
    })
}

enum DibFormat {
    Bgr24,
    Bgra32,
    Bitfields([u32; 3]),
}

impl DibFormat {
    fn bitfields(bytes: &[u8]) -> Option<Self> {
        let fields = bytes.first_chunk::<12>()?.as_chunks::<4>().0;
        let masks = [fields[0], fields[1], fields[2]].map(u32::from_le_bytes);
        if masks == [0x00FF_0000, 0x0000_FF00, 0x0000_00FF] {
            return Some(Self::Bgra32);
        }
        // DIB color masks must be contiguous and disjoint.
        let mut used = 0;
        for mask in masks {
            if mask == 0
                || mask & used != 0
                || mask.count_ones() + mask.leading_zeros() + mask.trailing_zeros() != 32
            {
                return None;
            }
            used |= mask;
        }
        Some(Self::Bitfields(masks))
    }

    fn append_row(&self, row: &[u8], out: &mut Vec<[u8; 4]>) {
        match self {
            Self::Bgr24 => out.extend(
                row.as_chunks::<3>()
                    .0
                    .iter()
                    .map(|&[b, g, r]| [r, g, b, 255]),
            ),
            Self::Bgra32 => out.extend(
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(swap_red_blue_opaque),
            ),
            Self::Bitfields(masks) => out.extend(row.as_chunks::<4>().0.iter().map(|&bytes| {
                let pixel = u32::from_le_bytes(bytes);
                let [r, g, b] = masks.map(|mask| extract_bitfield_channel(pixel, mask));
                [r, g, b, 255]
            })),
        }
    }
}

fn extract_bitfield_channel(pixel: u32, mask: u32) -> u8 {
    let shift = mask.trailing_zeros();
    let max = (mask >> shift) as u64;
    let value = ((pixel & mask) >> shift) as u64;
    ((value * 255 + max / 2) / max) as u8
}

struct DibHeader<'a> {
    width: usize,
    height: usize,
    top_down: bool,
    format: DibFormat,
    row_bytes: usize,
    stride: usize,
    pixels: &'a [u8],
}

impl<'a> DibHeader<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        const BASE: usize = size_of::<BITMAPINFOHEADER>();
        let header = bytes.get(..BASE)?;
        // SAFETY: The complete fixed-size header contains only integers and may be unaligned.
        let hdr = unsafe { header.as_ptr().cast::<BITMAPINFOHEADER>().read_unaligned() };
        let mut offset = hdr.biSize as usize;
        if !(BASE..=bytes.len()).contains(&offset)
            || hdr.biWidth <= 0
            || hdr.biHeight == 0
            || hdr.biPlanes != 1
        {
            return None;
        }

        let format = match (hdr.biBitCount, hdr.biCompression) {
            (24, c) if c == BI_RGB.0 => DibFormat::Bgr24,
            (32, c) if c == BI_RGB.0 => DibFormat::Bgra32,
            (32, c) if c == BI_BITFIELDS.0 => {
                // BITMAPINFOHEADER appends masks. Larger headers embed them at the same offset.
                if offset == BASE {
                    offset += 12;
                }
                DibFormat::bitfields(bytes.get(BASE..offset)?)?
            }
            _ => return None,
        };
        let width = hdr.biWidth as usize;
        let height = hdr.biHeight.unsigned_abs() as usize;
        let row_bytes = width.checked_mul(usize::from(hdr.biBitCount / 8))?;
        let stride = row_bytes.div_ceil(4).checked_mul(4)?;
        let palette_bytes = (hdr.biClrUsed as usize).checked_mul(4)?;
        let start = offset.checked_add(palette_bytes)?;
        let end = start.checked_add(stride.checked_mul(height)?)?;
        let pixels = bytes.get(start..end)?;
        Some(Self {
            width,
            height,
            top_down: hdr.biHeight < 0,
            format,
            row_bytes,
            stride,
            pixels,
        })
    }
}

fn decode_dib_bytes(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let dib = DibHeader::parse(bytes)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(dib.width.checked_mul(dib.height)?)
        .ok()?;
    let mut rows = dib.pixels.chunks_exact(dib.stride);
    for _ in 0..dib.height {
        let row = if dib.top_down {
            rows.next()?
        } else {
            rows.next_back()?
        };
        dib.format.append_row(&row[..dib.row_bytes], &mut rgba);
    }
    Some((dib.width as u32, dib.height as u32, rgba.into_flattened()))
}

fn read_format<T>(format: u32, decode: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    // SAFETY: The clipboard stays open and the HGLOBAL stays locked for the entire
    // decode. The returned value cannot borrow from the locked allocation.
    unsafe {
        IsClipboardFormatAvailable(format).ok()?;
        let hmem = HGLOBAL(GetClipboardData(format).ok()?.0);
        let len = GlobalSize(hmem);
        if len == 0 || len > isize::MAX as usize {
            return None;
        }
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            return None;
        }
        let result = decode(std::slice::from_raw_parts(ptr.cast(), len));
        let _ = GlobalUnlock(hmem);
        result
    }
}

fn decode_text(bytes: &[u8]) -> Option<ClipboardContent> {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .take_while(|&unit| unit != 0);
    let text: String = char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    (!text.trim().is_empty()).then_some(ClipboardContent::Text(text))
}

pub fn read_clipboard_content() -> Result<Option<ClipboardContent>, ClipboardError> {
    with_open_clipboard(|| {
        if let Some(text) = read_format(CF_UNICODETEXT, decode_text) {
            return Ok(Some(text));
        }
        for format in [CF_DIBV5, CF_DIB] {
            if let Some((width, height, rgba)) = read_format(format, decode_dib_bytes) {
                return Ok(Some(ClipboardContent::Image {
                    width,
                    height,
                    rgba,
                }));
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

    fn dib(width: i32, height: i32, bits: u16, compression: u32) -> Vec<u8> {
        let mut bytes = vec![0; 40];
        bytes[..4].copy_from_slice(&40u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&width.to_le_bytes());
        bytes[8..12].copy_from_slice(&height.to_le_bytes());
        bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&bits.to_le_bytes());
        bytes[16..20].copy_from_slice(&compression.to_le_bytes());
        bytes
    }

    #[test]
    fn decodes_bottom_up_32bit_and_24bit_dibs_accurately() {
        let expected = [3, 2, 1, 255, 6, 5, 4, 255, 30, 20, 10, 255, 60, 50, 40, 255];
        let mut bgra = dib(2, 2, 32, BI_RGB.0);
        bgra.extend([10, 20, 30, 0, 40, 50, 60, 0, 1, 2, 3, 0, 4, 5, 6, 0]);
        let mut bgr = dib(2, 2, 24, BI_RGB.0);
        bgr.extend([10, 20, 30, 40, 50, 60, 99, 99, 1, 2, 3, 4, 5, 6, 99, 99]);
        for bytes in [bgra, bgr] {
            let (w, h, rgba) = decode_dib_bytes(&bytes).expect("valid DIB");
            assert_eq!((w, h), (2, 2));
            assert_eq!(rgba, expected);
        }
    }

    #[test]
    fn decodes_bitfields_dib_with_rgba_channel_masks() {
        for size in [40u32, 108, 124] {
            let mut buf = dib(1, -2, 32, BI_BITFIELDS.0);
            buf[..4].copy_from_slice(&size.to_le_bytes());
            buf[32..36].copy_from_slice(&1u32.to_le_bytes());
            buf.extend(
                [0xff, 0xff00, 0xff0000u32]
                    .into_iter()
                    .flat_map(u32::to_le_bytes),
            );
            buf.resize((size as usize).max(52) + 4, 0);
            buf.extend([200, 100, 50, 0, 1, 2, 3, 17]);
            let (w, h, rgba) = decode_dib_bytes(&buf).expect("valid BI_BITFIELDS DIB");
            assert_eq!((w, h), (1, 2));
            assert_eq!(rgba, [200, 100, 50, 255, 1, 2, 3, 255]);
        }
    }

    #[test]
    fn validates_bitfield_ranges_and_scales_nonstandard_channels() {
        let mut bytes = dib(1, 1, 32, BI_BITFIELDS.0);
        bytes.extend(
            [0xf800, 0x07e0, 0x001f, 0xfc00u32]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        assert_eq!(decode_dib_bytes(&bytes).unwrap().2, [255, 130, 0, 255]);
        for len in 0..bytes.len() {
            assert!(decode_dib_bytes(&bytes[..len]).is_none());
        }
        for invalid in [0u32, 0x07e0, 0x5000] {
            bytes[40..44].copy_from_slice(&invalid.to_le_bytes());
            assert!(decode_dib_bytes(&bytes).is_none());
        }
    }

    #[test]
    fn rejects_invalid_dib_metadata_before_allocating() {
        for mut bytes in [
            dib(-1, 1, 32, BI_RGB.0),
            dib(1, 0, 24, BI_RGB.0),
            dib(i32::MAX, i32::MIN, 32, BI_RGB.0),
            dib(1, 1, 16, BI_RGB.0),
            dib(1, 1, 24, BI_BITFIELDS.0),
            dib(1, 1, 32, 99),
        ] {
            bytes.resize(64, 0);
            assert!(DibHeader::parse(&bytes).is_none());
        }
        let mut bytes = dib(1, 1, 24, BI_RGB.0);
        bytes.extend([1, 2, 3]);
        assert!(DibHeader::parse(&bytes).is_none());
        bytes.push(0);
        for size in [0u32, 39, 45, u32::MAX] {
            bytes[..4].copy_from_slice(&size.to_le_bytes());
            assert!(DibHeader::parse(&bytes).is_none());
        }
    }

    #[test]
    fn unicode_text_stops_at_nul_and_replaces_unpaired_surrogates() {
        let mut bytes: Vec<_> = [0xd83d, 0xde00, 0xd800, 0, 65u16]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        bytes.push(0xff);
        assert_eq!(
            decode_text(&bytes),
            Some(ClipboardContent::Text("😀�".into()))
        );
        assert_eq!(decode_text(&[32, 0, 0, 0, 65, 0]), None);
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
