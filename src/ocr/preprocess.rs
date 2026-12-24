use super::OcrError;
use image::imageops::FilterType;
use image::{ImageBuffer, Rgba};
use std::ops::Deref;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Storage::Streams::DataWriter;

const OCR_BORDER_PAD: u32 = 40;

pub(super) fn average_luma(raw: &[u8]) -> f32 {
    let chunks = raw.as_chunks::<4>().0;
    if chunks.is_empty() {
        return 255.0;
    }
    let step = (chunks.len() / 2048).max(1);
    let mut sum = 0u64;
    let mut count = 0u64;
    for px in chunks.iter().step_by(step) {
        sum += rgb_luma(px[0], px[1], px[2]) as u64;
        count += 1;
    }
    sum as f32 / count as f32
}

#[derive(Clone, Copy)]
pub(super) enum ContrastMode {
    None,
    InvertPercentileStretch,
    BinarizeOtsu { invert: bool },
}

#[inline(always)]
fn rgb_luma(r: u8, g: u8, b: u8) -> u8 {
    ((77 * r as u32 + 150 * g as u32 + 29 * b as u32) >> 8) as u8
}

/// Chroma-aware luminance for dark backgrounds: averages standard luma with `max(R, G, B)`
/// so syntax-colored blue/violet/red/orange tokens stay bright and crisp after inversion.
#[inline(always)]
fn dark_syntax_luma(r: u8, g: u8, b: u8) -> u8 {
    ((rgb_luma(r, g, b) as u16 + r.max(g).max(b) as u16) >> 1) as u8
}

fn otsu_threshold(hist: &[u32; 256], total: u64) -> u8 {
    if total == 0 {
        return 128;
    }
    let sum_all: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, &c)| (i as f64) * (c as f64))
        .sum();
    let (mut sum_bg, mut weight_bg, mut max_var, mut best_t) = (0.0f64, 0u64, -1.0f64, 128u8);
    for (t, &count) in hist.iter().enumerate() {
        weight_bg += count as u64;
        if weight_bg == 0 {
            continue;
        }
        let weight_fg = total - weight_bg;
        if weight_fg == 0 {
            break;
        }
        sum_bg += (t as f64) * (count as f64);
        let diff = sum_bg / (weight_bg as f64) - (sum_all - sum_bg) / (weight_fg as f64);
        let between_var = (weight_bg as f64) * (weight_fg as f64) * diff * diff;
        if between_var > max_var {
            max_var = between_var;
            best_t = t as u8;
        }
    }
    best_t
}

pub(super) fn scale_for_ocr<C: Deref<Target = [u8]>>(
    src: &ImageBuffer<Rgba<u8>, C>,
    max_dim: u32,
) -> Option<ImageBuffer<Rgba<u8>, Vec<u8>>> {
    let (w, h) = src.dimensions();
    let desired = if h < 48 || w < 140 {
        4u32
    } else if h < 90 || w < 240 {
        3u32
    } else if h < 1400 && w < 1800 {
        2u32
    } else {
        1u32
    };
    let usable_max = max_dim.saturating_sub(OCR_BORDER_PAD * 2).max(256);
    let mut scale = desired;
    while scale > 1 && (w * scale > usable_max || h * scale > usable_max) {
        scale -= 1;
    }
    (scale > 1).then(|| image::imageops::resize(src, w * scale, h * scale, FilterType::CatmullRom))
}

fn stretch_lut(hist: &[u32; 256], total: u64) -> [u8; 256] {
    // Ignore thin window borders by stretching the 1st to 98th percentiles.
    let lo_target = (total / 100).max(1);
    let hi_target = ((total * 98) / 100).max(lo_target);
    let (mut acc, mut lo, mut hi) = (0u64, 0u8, 255u8);
    for (v, &c) in hist.iter().enumerate() {
        acc += c as u64;
        if acc >= lo_target && lo == 0 {
            lo = v as u8;
        }
        if acc >= hi_target {
            hi = v as u8;
            break;
        }
    }
    let span = hi.saturating_sub(lo);
    std::array::from_fn(|v| {
        if span > 16 {
            (((v as u8).saturating_sub(lo) as u32 * 255) / span as u32).min(255) as u8
        } else {
            v as u8
        }
    })
}

fn padded_bgra<T>(
    pixels: &[T],
    width: usize,
    border: [u8; 4],
    convert: impl Fn(&T) -> [u8; 4],
) -> Vec<u8> {
    let rows = pixels.chunks_exact(width);
    let pad = OCR_BORDER_PAD as usize;
    let stride = width + 2 * pad;
    let mut out = Vec::with_capacity(stride * (rows.len() + 2 * pad));
    out.resize(pad * stride, border);
    for row in rows {
        out.resize(out.len() + pad, border);
        out.extend(row.iter().map(&convert));
        out.resize(out.len() + pad, border);
    }
    out.resize(out.len() + pad * stride, border);
    out.into_flattened()
}

fn build_preprocessed_bgra(raw_rgba: &[u8], rw: u32, rh: u32, mode: ContrastMode) -> Vec<u8> {
    let width = rw as usize;
    let height = rh as usize;
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let pixels = &raw_rgba.as_chunks::<4>().0[..width * height];
    if let ContrastMode::None = mode {
        let bgra = |px: &[u8; 4]| crate::capture::swap_red_blue_opaque(*px);
        return padded_bgra(pixels, width, pixels.first().map_or([255; 4], bgra), bgra);
    }

    let invert = !matches!(mode, ContrastMode::BinarizeOtsu { invert: false });
    let mut hist = [0u32; 256];
    let luma: Vec<u8> = pixels
        .iter()
        .map(|&[r, g, b, _]| {
            let v = if invert {
                255 - dark_syntax_luma(r, g, b)
            } else {
                rgb_luma(r, g, b)
            };
            hist[v as usize] += 1;
            v
        })
        .collect();
    let total = pixels.len() as u64;
    let lut = if let ContrastMode::BinarizeOtsu { .. } = mode {
        let threshold = otsu_threshold(&hist, total);
        std::array::from_fn(|v| if (v as u8) < threshold { 0 } else { 255 })
    } else {
        stretch_lut(&hist, total)
    };
    padded_bgra(&luma, width, [255; 4], |&v| {
        let g = lut[v as usize];
        [g, g, g, 255]
    })
}

pub(super) fn preprocess_to_software_bitmap(
    raw_rgba: &[u8],
    rw: u32,
    rh: u32,
    mode: ContrastMode,
) -> Result<SoftwareBitmap, OcrError> {
    let bgra = build_preprocessed_bgra(raw_rgba, rw, rh, mode);
    let out_w = rw + 2 * OCR_BORDER_PAD;
    let out_h = rh + 2 * OCR_BORDER_PAD;
    let writer = DataWriter::new().map_err(|e| OcrError::WinRt(format!("DataWriter::new: {e}")))?;
    writer
        .WriteBytes(&bgra)
        .map_err(|e| OcrError::WinRt(format!("DataWriter::WriteBytes: {e}")))?;
    let buffer = writer
        .DetachBuffer()
        .map_err(|e| OcrError::WinRt(format!("DataWriter::DetachBuffer: {e}")))?;
    SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        out_w as i32,
        out_h as i32,
    )
    .map_err(|e| OcrError::WinRt(format!("SoftwareBitmap::CreateCopyFromBuffer: {e}")))
}

#[test]
fn exact_bgra_pixels_and_quiet_zone_for_every_pass() {
    assert!(build_preprocessed_bgra(&[], 0, 0, ContrastMode::None).is_empty());
    let rgba = [
        255, 0, 0, 7, 20, 20, 20, 0, 100, 100, 100, 255, 220, 220, 220, 88,
    ];
    let gray = |v| [v, v, v, 255];
    for (mode, border, interior) in [
        (
            ContrastMode::None,
            [0, 0, 255, 255],
            [[0, 0, 255, 255], gray(20), gray(100), gray(220)],
        ),
        (
            ContrastMode::InvertPercentileStretch,
            [255; 4],
            [116, 255, 255, 0].map(gray),
        ),
        (
            ContrastMode::BinarizeOtsu { invert: false },
            [255; 4],
            [0, 0, 255, 255].map(gray),
        ),
        (
            ContrastMode::BinarizeOtsu { invert: true },
            [255; 4],
            [255, 255, 255, 0].map(gray),
        ),
    ] {
        let mut expected = vec![border; 82 * 82];
        expected[40 * 82 + 40..40 * 82 + 42].copy_from_slice(&interior[..2]);
        expected[41 * 82 + 40..41 * 82 + 42].copy_from_slice(&interior[2..]);
        let actual = build_preprocessed_bgra(&rgba, 2, 2, mode);
        assert_eq!(actual.len(), expected.len() * 4);
        for (i, (&pixel, want)) in actual.as_chunks::<4>().0.iter().zip(expected).enumerate() {
            assert_eq!(pixel, want, "pixel {i}");
        }
    }
}
