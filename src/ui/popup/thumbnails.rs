use super::QuickAskPreview;
use crate::capture::CroppedImage;
use egui::{Color32, ColorImage, TextureOptions};

fn downsample_rgba_box2x2(
    rgba: &[u8],
    stride: usize,
    [x, y]: [usize; 2],
    [width, height]: [usize; 2],
    [dw, dh]: [usize; 2],
) -> ColorImage {
    let mut pixels = Vec::with_capacity(dw * dh);
    for dy in 0..dh {
        let sy0 = y + dy * height / dh;
        let sy1 = y + (dy * 2 + 1) * height / (dh * 2);
        for dx in 0..dw {
            let sx0 = x + dx * width / dw;
            let sx1 = x + (dx * 2 + 1) * width / (dw * 2);
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for (sy, sx) in [(sy0, sx0), (sy0, sx1), (sy1, sx0), (sy1, sx1)] {
                let i = (sy * stride + sx) * 4;
                r += rgba[i] as u32;
                g += rgba[i + 1] as u32;
                b += rgba[i + 2] as u32;
            }
            pixels.push(Color32::from_rgb(
                (r >> 2) as u8,
                (g >> 2) as u8,
                (b >> 2) as u8,
            ));
        }
    }
    ColorImage::new([dw, dh], pixels)
}

fn valid_rgba(w: usize, h: usize, rgba: &[u8]) -> bool {
    w != 0 && h != 0 && w.checked_mul(h).is_some_and(|n| n <= rgba.len() / 4)
}

pub(super) fn build_toast_thumbnail(
    ctx: &egui::Context,
    cropped: &CroppedImage,
) -> egui::TextureHandle {
    let w = cropped.width as usize;
    let h = cropped.height as usize;
    let image = if valid_rgba(w, h, &cropped.rgba) {
        let crop_w = w.min((h * 74 / 46).max(1));
        let crop_h = h.min((w * 46 / 74).max(1));
        downsample_rgba_box2x2(
            &cropped.rgba,
            w,
            [(w - crop_w) / 2, (h - crop_h) / 2],
            [crop_w, crop_h],
            [148, 92],
        )
    } else {
        ColorImage::filled([148, 92], Color32::from_rgb(24, 24, 24))
    };
    ctx.load_texture("toast-copy-thumb", image, TextureOptions::LINEAR)
}

pub(crate) fn build_quick_ask_preview(
    ctx: &egui::Context,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> QuickAskPreview {
    const MAX_W: usize = 360;
    const MAX_H: usize = 128;

    let w = width as usize;
    let h = height as usize;

    let image = if valid_rgba(w, h, rgba) {
        let scale = (MAX_W as f32 / w as f32)
            .min(MAX_H as f32 / h as f32)
            .min(1.0);
        let dw = ((w as f32 * scale).round() as usize).clamp(1, MAX_W);
        let dh = ((h as f32 * scale).round() as usize).clamp(1, MAX_H);

        downsample_rgba_box2x2(rgba, w, [0, 0], [w, h], [dw, dh])
    } else {
        ColorImage::filled([32, 24], Color32::from_rgb(24, 24, 28))
    };
    QuickAskPreview {
        texture: ctx.load_texture("quick-ask-preview", image, TextureOptions::LINEAR),
        dims: (width, height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_only_the_center_crop_and_averages_four_rgb_values() {
        let pixels = [255, 0, 4, 255, 255, 8, 13, 255];
        let rgba: Vec<_> = pixels.into_iter().flat_map(|v| [v, 20, 50, 0]).collect();
        let image = downsample_rgba_box2x2(&rgba, 4, [1, 0], [2, 2], [1, 1]);
        assert_eq!(image.pixels, [Color32::from_rgb(6, 20, 50)]);
        let full = downsample_rgba_box2x2(&rgba, 4, [0, 0], [4, 2], [4, 2]);
        assert_eq!(full.pixels, pixels.map(|v| Color32::from_rgb(v, 20, 50)));
    }
}
