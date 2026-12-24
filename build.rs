use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/brand/variants/reticle-symbol-app-icon-64.png");
    println!("cargo:rerun-if-changed=assets/brand/variants/reticle-symbol-app-icon-256.png");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("reticle_icon.res");

    let png_64 = read_asset(
        &manifest_dir,
        "assets/brand/variants/reticle-symbol-app-icon-64.png",
    );
    let png_256 = read_asset(
        &manifest_dir,
        "assets/brand/variants/reticle-symbol-app-icon-256.png",
    );

    let frames: Vec<IconFrame> = vec![
        IconFrame::dib(16, render_app_icon_rgba(16)),
        IconFrame::dib(32, render_app_icon_rgba(32)),
        IconFrame::dib(48, render_app_icon_rgba(48)),
        IconFrame::png(64, png_64),
        IconFrame::png(256, png_256),
    ];

    let res_bytes = build_win32_icon_res(&frames);
    fs::write(&res_path, res_bytes).expect("write reticle_icon.res");

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
    // Delay-load Media Foundation DLLs so Reticle still launches cleanly for screenshots/OCR
    // on Windows N editions without the Media Feature Pack installed.
    println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
    println!("cargo:rustc-link-arg=/DELAYLOAD:mfreadwrite.dll");
    println!("cargo:rustc-link-lib=delayimp");
}

fn read_asset(manifest_dir: &Path, rel: &str) -> Vec<u8> {
    let path = manifest_dir.join(rel);
    fs::read(&path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

struct IconFrame {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl IconFrame {
    fn png(size: u32, png_bytes: Vec<u8>) -> Self {
        Self {
            width: size,
            height: size,
            data: png_bytes,
        }
    }

    /// Encodes a 32-bit BGRA bottom-up DIB (`BITMAPINFOHEADER` + pixels + AND mask)
    /// for maximum compatibility with Windows Explorer, Taskbar, and Startup Apps.
    fn dib(size: u32, rgba: Vec<u8>) -> Self {
        let w = size as usize;
        let h = size as usize;
        let and_stride = (w.div_ceil(32)) * 4;
        let pixel_bytes = w * h * 4;
        let and_bytes = and_stride * h;
        let mut out = Vec::with_capacity(40 + pixel_bytes + and_bytes);

        // BITMAPINFOHEADER (40 bytes)
        out.extend_from_slice(&40u32.to_le_bytes()); // biSize
        out.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
        out.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
        out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
        out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
        out.extend_from_slice(&((pixel_bytes + and_bytes) as u32).to_le_bytes()); // biSizeImage
        out.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
        out.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
        out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
        out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

        // Bottom-up BGRA pixels
        for y in (0..h).rev() {
            for x in 0..w {
                let i = (y * w + x) * 4;
                out.push(rgba[i + 2]);
                out.push(rgba[i + 1]);
                out.push(rgba[i]);
                out.push(rgba[i + 3]);
            }
        }

        // 1-bpp AND mask (1 = transparent where alpha == 0)
        for y in (0..h).rev() {
            let row_start = out.len();
            out.resize(row_start + and_stride, 0);
            for x in 0..w {
                let alpha = rgba[(y * w + x) * 4 + 3];
                if alpha == 0 {
                    out[row_start + (x / 8)] |= 0x80 >> (x % 8);
                }
            }
        }

        Self {
            width: size,
            height: size,
            data: out,
        }
    }
}

/// Renders the official Reticle Obsidian tile + Snipped Aperture small-size optical cut
/// (`assets/brand/masters/reticle-symbol-small-dark.svg`) with 4x4 supersampling.
fn render_app_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as usize;
    let sf = size as f32;
    let mut rgba = vec![0u8; s * s * 4];

    let bg = [6.0_f32, 6.0, 7.0]; // #060607 Obsidian
    let border = [38.0_f32, 38.0, 44.0]; // #26262C hairline rim
    let ink = [245.0_f32, 245.0, 247.0]; // #F5F5F7 Optical Ink
    let vermilion = [255.0_f32, 77.0, 46.0]; // #FF4D2E Leica Vermilion

    let in_rounded_rect = |x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32| -> bool {
        if x < x0 || x > x1 || y < y0 || y > y1 {
            return false;
        }
        let cx = x.clamp(x0 + r, x1 - r);
        let cy = y.clamp(y0 + r, y1 - r);
        let dx = x - cx;
        let dy = y - cy;
        dx * dx + dy * dy <= r * r
    };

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

                    let mut rgb = if !in_rounded_rect(x, y, 14.0, 14.0, 242.0, 242.0, 46.0) {
                        border
                    } else {
                        bg
                    };

                    // Map [42, 214] tile interior onto the small-size optical cut [16, 240]
                    let sx = 16.0 + (x - 42.0) * (224.0 / 172.0);
                    let sy = 16.0 + (y - 42.0) * (224.0 / 172.0);

                    let in_base_outer = in_rounded_rect(sx, sy, 16.0, 42.0, 214.0, 240.0, 20.0);
                    let in_base_cut = sx > 115.0 && sy < 141.0;
                    let base_r2 = (sx - 115.0).powi(2) + (sy - 141.0).powi(2);
                    let in_base = in_base_outer && !in_base_cut && base_r2 >= 52.0 * 52.0;

                    let in_lifted_box =
                        (141.0..=240.0).contains(&sx) && (16.0..=115.0).contains(&sy);
                    let in_lifted_tr = !(sx > 220.0 && sy < 36.0)
                        || (sx - 220.0).powi(2) + (sy - 36.0).powi(2) <= 20.0 * 20.0;
                    let lifted_r2 = (sx - 141.0).powi(2) + (sy - 115.0).powi(2);
                    let in_lifted = in_lifted_box && in_lifted_tr && lifted_r2 >= 52.0 * 52.0;

                    if in_lifted {
                        rgb = vermilion;
                    } else if in_base {
                        rgb = ink;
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

/// Builds a standard 32-bit Win32 `.res` file containing `RT_ICON` entries (IDs 1..=N)
/// and one `RT_GROUP_ICON` entry (ID 1) accepted directly by MSVC `link.exe`.
fn build_win32_icon_res(frames: &[IconFrame]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;

    let mut res = Vec::new();
    // 32-byte Win32 .res signature (null resource header)
    write_res_entry(&mut res, 0, 0, &[]);

    for (idx, frame) in frames.iter().enumerate() {
        let icon_id = (idx + 1) as u16;
        write_res_entry(&mut res, RT_ICON, icon_id, &frame.data);
    }

    // GRPICONDIR (6 bytes) + N * GRPICONDIRENTRY (14 bytes each)
    let mut group = Vec::with_capacity(6 + frames.len() * 14);
    group.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group.extend_from_slice(&1u16.to_le_bytes()); // idType = 1 (icon)
    group.extend_from_slice(&(frames.len() as u16).to_le_bytes()); // idCount
    for (idx, frame) in frames.iter().enumerate() {
        let w = if frame.width >= 256 { 0u8 } else { frame.width as u8 };
        let h = if frame.height >= 256 { 0u8 } else { frame.height as u8 };
        group.push(w); // bWidth
        group.push(h); // bHeight
        group.push(0); // bColorCount
        group.push(0); // bReserved
        group.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        group.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        group.extend_from_slice(&(frame.data.len() as u32).to_le_bytes()); // dwBytesInRes
        group.extend_from_slice(&((idx + 1) as u16).to_le_bytes()); // nId
    }

    write_res_entry(&mut res, RT_GROUP_ICON, 1, &group);
    res
}

fn write_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    // RESOURCEHEADER with numeric type (0xFFFF, type) and numeric name (0xFFFF, id) = 32 bytes
    const HEADER_SIZE: u32 = 32;
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&HEADER_SIZE.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Type prefix
    out.extend_from_slice(&res_type.to_le_bytes()); // Type ordinal
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Name prefix
    out.extend_from_slice(&res_id.to_le_bytes()); // Name ordinal
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags (MOVEABLE | PURE | DISCARDABLE)
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
