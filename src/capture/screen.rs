use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::{FilterType, resize};
use image::{ExtendedColorType, ImageBuffer, ImageEncoder, Rgba};
use thiserror::Error;

pub const MIN_SNIP_SIZE: i32 = 8;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("virtual screen has invalid dimensions ({width}x{height})")]
    InvalidScreenBounds { width: i32, height: i32 },
    #[error("Win32 GDI call failed ({call}): {detail}")]
    GdiFailed { call: &'static str, detail: String },
    #[error(
        "selection too small ({width}x{height} px; minimum {MIN_SNIP_SIZE}x{MIN_SNIP_SIZE} px)"
    )]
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
    let encoder =
        PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Fast, PngFilterType::Sub);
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
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4));
    if expected_len != Some(rgba.len()) {
        return Err(CaptureError::PngEncode(
            "invalid RGBA buffer length".to_string(),
        ));
    }
    let src = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(width, height, rgba)
        .ok_or_else(|| CaptureError::PngEncode("invalid RGBA buffer length".to_string()))?;
    let (enc_w, enc_h, resized) = if width > max_edge || height > max_edge {
        let scale = (max_edge as f32 / width.max(height) as f32).min(1.0);
        let target_w = ((width as f32 * scale).round() as u32).max(1);
        let target_h = ((height as f32 * scale).round() as u32).max(1);
        (
            target_w,
            target_h,
            Some(resize(&src, target_w, target_h, FilterType::Triangle)),
        )
    } else {
        (width, height, None)
    };

    let mut jpeg_bytes = Vec::with_capacity((enc_w as usize * enc_h as usize) / 4);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
    if let Some(ref resized) = resized {
        encoder.encode_image(resized)
    } else {
        encoder.encode_image(&src)
    }
    .map_err(|e| CaptureError::PngEncode(format!("JPEG encode failed: {e}")))?;
    Ok((jpeg_bytes, enc_w, enc_h))
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub struct CapturedRegion {
    pub png_bytes: Vec<u8>,
    pub screen_rect: ScreenRect,
}

/// `bounds` minus `holes`, as rectangles that do not overlap.
pub(super) fn subtract_rects(bounds: ScreenRect, holes: &[ScreenRect]) -> Vec<ScreenRect> {
    holes.iter().fold(vec![bounds], |regions, hole| {
        regions
            .into_iter()
            .flat_map(|region| {
                let cut = hole.clamp_to(region);
                let pieces = if cut.width == 0 || cut.height == 0 {
                    vec![region]
                } else {
                    // Above, below, left and right of the cut.
                    let rect = ScreenRect::from_points;
                    vec![
                        rect(region.x, region.y, region.right(), cut.y),
                        rect(region.x, cut.bottom(), region.right(), region.bottom()),
                        rect(region.x, cut.y, cut.x, cut.bottom()),
                        rect(cut.right(), cut.y, region.right(), cut.bottom()),
                    ]
                };
                pieces.into_iter().filter(|r| r.width > 0 && r.height > 0)
            })
            .collect()
    })
}

/// Copies `tile`, the BGRA pixels of `rect`, into `bgra`, which covers `bounds`.
pub(super) fn copy_tile(bgra: &mut [u8], bounds: ScreenRect, rect: ScreenRect, tile: &[u8]) {
    let shared = rect.clamp_to(bounds);
    let row_len = shared.width as usize * 4;
    for row in 0..shared.height {
        let offset = |of: ScreenRect| {
            ((shared.y - of.y + row) as usize * of.width as usize + (shared.x - of.x) as usize) * 4
        };
        let (from, to) = (offset(rect), offset(bounds));
        if let (Some(src), Some(dst)) = (
            tile.get(from..from + row_len),
            bgra.get_mut(to..to + row_len),
        ) {
            dst.copy_from_slice(src);
        }
    }
}

pub(crate) fn swap_red_blue_opaque([r, g, b, _]: [u8; 4]) -> [u8; 4] {
    [b, g, r, 255]
}

fn to_color32(&[b, g, r, _]: &[u8; 4]) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

fn desktop_pixels(src: &[[u8; 4]], width: usize) -> Vec<egui::Color32> {
    const PARALLEL_THRESHOLD: usize = 512 * 1024;
    const MIN_BAND_PIXELS: usize = 128 * 1024;
    let workers = if src.len() >= PARALLEL_THRESHOLD {
        let max_bands = (src.len() / MIN_BAND_PIXELS).min(8);
        std::thread::available_parallelism().map_or(1, |n| n.get().min(max_bands))
    } else {
        1
    };
    if workers <= 1 || width == 0 {
        return src.iter().map(to_color32).collect();
    }

    let band_size = src.len().div_ceil(width).div_ceil(workers) * width;
    let mut pixels = Vec::with_capacity(src.len());
    let dst = &mut pixels.spare_capacity_mut()[..src.len()];
    let convert = |input: &[[u8; 4]], output: &mut [std::mem::MaybeUninit<egui::Color32>]| {
        for (pixel, slot) in input.iter().zip(output) {
            slot.write(to_color32(pixel));
        }
    };
    let mut spawn_failed = false;
    std::thread::scope(|scope| {
        let mut bands = src.chunks(band_size).zip(dst.chunks_mut(band_size));
        let Some((first, output)) = bands.next() else {
            return;
        };
        for (input, output) in bands {
            if std::thread::Builder::new()
                .spawn_scoped(scope, move || convert(input, output))
                .is_err()
            {
                spawn_failed = true;
                break;
            }
        }
        if !spawn_failed {
            convert(first, output);
        }
    });
    if spawn_failed {
        return src.iter().map(to_color32).collect();
    }
    // SAFETY: Both slices have equal length and identical chunk boundaries.
    // `spawn_failed` is false, so every worker joined before exposing the initialized pixels.
    unsafe {
        pixels.set_len(src.len());
    }
    pixels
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

    pub fn to_color_image(&self) -> egui::ColorImage {
        let size = [self.width as usize, self.height as usize];
        egui::ColorImage::new(size, desktop_pixels(self.bgra.as_chunks::<4>().0, size[0]))
    }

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

        let mut rgba = Vec::with_capacity(crop_w * crop_h);
        let pixels = self.bgra.as_chunks::<4>().0;
        for row in pixels.chunks_exact(full_w).skip(rel_y).take(crop_h) {
            rgba.extend(
                row[rel_x..rel_x + crop_w]
                    .iter()
                    .copied()
                    .map(swap_red_blue_opaque),
            );
        }
        Ok(CroppedImage {
            width: crop_w as u32,
            height: crop_h as u32,
            rgba: rgba.into_flattened(),
            screen_rect: clamped,
        })
    }

    #[cfg(test)]
    pub fn crop_to_png(&self, screen_rect: ScreenRect) -> Result<CapturedRegion, CaptureError> {
        self.crop_to_rgba(screen_rect)?.to_captured_region()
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
    fn subtracting_rects_covers_every_other_pixel_exactly_once() {
        let rect = |x, y, width, height| ScreenRect {
            x,
            y,
            width,
            height,
        };
        let inside = |r: &ScreenRect, x, y| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        let bounds = rect(-4, 0, 12, 10);
        for holes in [
            vec![],
            vec![rect(0, 0, 8, 8)],
            vec![rect(-4, 0, 4, 10), rect(0, 0, 8, 8)],
            vec![rect(-2, 2, 4, 4), rect(0, 4, 5, 5)],
            vec![rect(-10, -10, 40, 40)],
            vec![rect(20, 20, 5, 5)],
        ] {
            let regions = subtract_rects(bounds, &holes);
            assert!(regions.iter().all(|r| r.clamp_to(bounds) == *r));
            for y in bounds.y..bounds.bottom() {
                for x in bounds.x..bounds.right() {
                    let copies = regions.iter().filter(|r| inside(r, x, y)).count();
                    let in_hole = holes.iter().any(|hole| inside(hole, x, y));
                    assert_eq!(copies, usize::from(!in_hole), "({x}, {y}) with {holes:?}");
                }
            }
        }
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
    fn large_desktop_preserves_every_pixel_across_uneven_bands() {
        let (width, height) = (1027, 517);
        let bgra = (0..width * height)
            .flat_map(|i| [i as u8, (i >> 8) as u8, (i >> 16) as u8, 17])
            .collect();
        let capture = VirtualScreenCapture {
            origin_x: -800,
            origin_y: 0,
            width,
            height,
            bgra,
        };
        let image = capture.to_color_image();
        assert_eq!(image.size, [1027, 517]);
        assert_eq!(image.pixels.len(), 1027 * 517);
        for (i, pixel) in image.pixels.iter().enumerate() {
            assert_eq!(
                pixel.to_array(),
                [(i >> 16) as u8, (i >> 8) as u8, i as u8, 255]
            );
        }
    }

    #[test]
    fn unscaled_jpeg_matches_direct_rgb_encoding() {
        let rgba = [4, 2, 99, 0, 77, 200, 10, 255];
        let mut expected = Vec::new();
        JpegEncoder::new_with_quality(&mut expected, 93)
            .encode(&[4, 2, 99, 77, 200, 10], 2, 1, ExtendedColorType::Rgb8)
            .unwrap();
        assert_eq!(
            encode_rgba_to_vision_jpeg_sized(2, 1, &rgba, 8, 93).unwrap(),
            (expected, 2, 1)
        );

        let big_rgba: Vec<u8> = (0..16)
            .flat_map(|i| {
                [
                    (i * 15) as u8,
                    (i * 9) as u8,
                    (255 - i * 10) as u8,
                    (i * 16) as u8,
                ]
            })
            .collect();
        let src = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(4, 4, &big_rgba).unwrap();
        let resized = resize(&src, 2, 2, FilterType::Triangle);
        let resized_rgb: Vec<u8> = resized
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|px| &px[..3])
            .copied()
            .collect();
        let mut expected_resized = Vec::new();
        JpegEncoder::new_with_quality(&mut expected_resized, 88)
            .encode(&resized_rgb, 2, 2, ExtendedColorType::Rgb8)
            .unwrap();
        assert_eq!(
            encode_rgba_to_vision_jpeg_sized(4, 4, &big_rgba, 2, 88).unwrap(),
            (expected_resized, 2, 2)
        );
        let mut oversized = rgba.to_vec();
        oversized.extend_from_slice(&[0; 4]);
        assert!(encode_rgba_to_vision_jpeg_sized(2, 1, &oversized, 8, 93).is_err());
    }
}
