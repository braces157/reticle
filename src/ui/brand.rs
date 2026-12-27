use egui::{ColorImage, Context, IconData, TextureHandle, TextureOptions};
use tray_icon::Icon;

const APP_ICON_64_PNG: &[u8] =
    include_bytes!("../../assets/brand/variants/reticle-symbol-app-icon-64.png");

const BG_OBSIDIAN: [f32; 3] = [6.0, 6.0, 7.0]; // #060607
const BORDER_RIM: [f32; 3] = [38.0, 38.0, 44.0]; // #26262C
const OPTICAL_INK: [f32; 3] = [245.0, 245.0, 247.0]; // #F5F5F7
const LEICA_VERMILION: [f32; 3] = [255.0, 77.0, 46.0]; // #FF4D2E

fn in_rounded_rect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

/// Evaluates the small-size optical cut (`assets/brand/masters/reticle-symbol-small-dark.svg`)
/// on the canonical `[0, 256]` canvas.
fn sample_snipped_aperture_small(sx: f32, sy: f32) -> Option<[f32; 3]> {
    let in_base_outer = in_rounded_rect(sx, sy, 16.0, 42.0, 214.0, 240.0, 20.0);
    let in_base_cut = sx > 115.0 && sy < 141.0;
    let base_r2 = (sx - 115.0).powi(2) + (sy - 141.0).powi(2);
    let in_base = in_base_outer && !in_base_cut && base_r2 >= 52.0 * 52.0;

    let in_lifted_box = (141.0..=240.0).contains(&sx) && (16.0..=115.0).contains(&sy);
    let in_lifted_tr =
        !(sx > 220.0 && sy < 36.0) || (sx - 220.0).powi(2) + (sy - 36.0).powi(2) <= 20.0 * 20.0;
    let lifted_r2 = (sx - 141.0).powi(2) + (sy - 115.0).powi(2);
    let in_lifted = in_lifted_box && in_lifted_tr && lifted_r2 >= 52.0 * 52.0;

    if in_lifted {
        Some(LEICA_VERMILION)
    } else if in_base {
        Some(OPTICAL_INK)
    } else {
        None
    }
}

/// Renders the Obsidian squircle tile + Snipped Aperture mark at `size x size` RGBA with 4x4 supersampling.
pub fn render_app_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as usize;
    let sf = size as f32;
    let mut rgba = vec![0u8; s * s * 4];

    for py in 0..s {
        for px in 0..s {
            let mut r_sum = 0.0_f32;
            let mut g_sum = 0.0_f32;
            let mut b_sum = 0.0_f32;
            let mut a_sum = 0.0_f32;

            for sy_i in 0..4 {
                for sx_i in 0..4 {
                    let x = ((px as f32 + (sx_i as f32 + 0.5) * 0.25) / sf) * 256.0;
                    let y = ((py as f32 + (sy_i as f32 + 0.5) * 0.25) / sf) * 256.0;

                    if !in_rounded_rect(x, y, 8.0, 8.0, 248.0, 248.0, 52.0) {
                        continue;
                    }

                    let mut rgb = if !in_rounded_rect(x, y, 16.0, 16.0, 240.0, 240.0, 44.0) {
                        BORDER_RIM
                    } else {
                        BG_OBSIDIAN
                    };

                    // Map [44, 212] tile interior onto the small-size optical cut [16, 240]
                    let sx = 16.0 + (x - 44.0) * (224.0 / 168.0);
                    let sy = 16.0 + (y - 44.0) * (224.0 / 168.0);
                    if let Some(mark) = sample_snipped_aperture_small(sx, sy) {
                        rgb = mark;
                    }

                    r_sum += rgb[0];
                    g_sum += rgb[1];
                    b_sum += rgb[2];
                    a_sum += 1.0;
                }
            }

            let idx = (py * s + px) * 4;
            if a_sum > 0.0 {
                rgba[idx] = (r_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (g_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (b_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = ((a_sum / 16.0) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    rgba
}

/// Renders the transparent Snipped Aperture small-size mark (`#F5F5F7` + `#FF4D2E`) for dark UI headers.
pub fn render_symbol_mark_rgba(size: u32) -> Vec<u8> {
    let s = size as usize;
    let sf = size as f32;
    let mut rgba = vec![0u8; s * s * 4];

    for py in 0..s {
        for px in 0..s {
            let mut r_sum = 0.0_f32;
            let mut g_sum = 0.0_f32;
            let mut b_sum = 0.0_f32;
            let mut a_sum = 0.0_f32;

            for sy_i in 0..4 {
                for sx_i in 0..4 {
                    let sx = 12.0 + ((px as f32 + (sx_i as f32 + 0.5) * 0.25) / sf) * 232.0;
                    let sy = 12.0 + ((py as f32 + (sy_i as f32 + 0.5) * 0.25) / sf) * 232.0;
                    if let Some(rgb) = sample_snipped_aperture_small(sx, sy) {
                        r_sum += rgb[0];
                        g_sum += rgb[1];
                        b_sum += rgb[2];
                        a_sum += 1.0;
                    }
                }
            }

            let idx = (py * s + px) * 4;
            if a_sum > 0.0 {
                rgba[idx] = (r_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (g_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (b_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = ((a_sum / 16.0) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    rgba
}

/// Generates a crisp 32x32 RGBA Reticle tray icon (matte obsidian squircle + Snipped Aperture).
pub fn build_tray_icon() -> Icon {
    let rgba = render_app_icon_rgba(32);
    Icon::from_rgba(rgba, 32, 32).expect("32x32 RGBA tray icon is valid")
}

/// Builds the 64x64 RGBA window/viewport icon directly from the official brand asset PNG.
pub fn build_window_icon() -> IconData {
    match image::load_from_memory(APP_ICON_64_PNG) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (width, height) = rgba.dimensions();
            IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        }
        Err(_) => IconData {
            rgba: render_app_icon_rgba(64),
            width: 64,
            height: 64,
        },
    }
}

/// Returns a cached 64x64 transparent Snipped Aperture texture for crisp HiDPI rendering in popup headers.
pub fn header_mark_texture(ctx: &Context) -> TextureHandle {
    let id = egui::Id::unique("reticle_brand_header_mark");
    if let Some(handle) = ctx.data_mut(|d| d.get_temp::<TextureHandle>(id)) {
        return handle;
    }

    let size = 64u32;
    let rgba = render_symbol_mark_rgba(size);
    let image = ColorImage::from_rgba_unmultiplied([size as usize, size as usize], &rgba);
    let handle = ctx.load_texture("reticle_brand_header_mark", image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    handle
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_decodes_official_64px_brand_asset() {
        let icon = build_window_icon();
        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        let has_vermilion = icon
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 230 && px[1] < 100 && px[2] < 70 && px[3] > 200);
        assert!(
            has_vermilion,
            "window icon must include Leica Vermilion accent"
        );
    }

    #[test]
    fn symbol_mark_contains_optical_ink_vermilion_and_transparent_corners() {
        let rgba = render_symbol_mark_rgba(64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert_eq!(rgba[3], 0, "top-left corner should be transparent");
        let has_ink = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 235 && px[1] > 235 && px[2] > 235 && px[3] > 220);
        let has_vermilion = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 235 && px[1] < 95 && px[2] < 65 && px[3] > 220);
        assert!(has_ink, "symbol mark must include Optical Ink base");
        assert!(
            has_vermilion,
            "symbol mark must include Leica Vermilion quadrant"
        );
    }

    #[test]
    fn tray_icon_builds_cleanly() {
        let _icon = build_tray_icon();
    }
}
