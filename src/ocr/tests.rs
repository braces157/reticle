use super::*;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_QUALITY,
    DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW,
    FF_SWISS, FW_BOLD, FW_NORMAL, FillRect, GetDC, GetDIBits, HGDIOBJ, OUT_DEFAULT_PRECIS,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::core::{PCWSTR, w};

#[allow(clippy::too_many_arguments)]
fn render_styled_png(
    text: &str,
    width: i32,
    height: i32,
    font_height: i32,
    font_name: PCWSTR,
    bg_bgr: u32,
    fg_bgr: u32,
    bold: bool,
) -> Vec<u8> {
    // SAFETY: Renders text onto an offscreen DIB for testing Windows.Media.Ocr.
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmp = CreateCompatibleBitmap(screen_dc, width, height);
        let prev_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));

        let bg = CreateSolidBrush(COLORREF(bg_bgr));
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let _ = FillRect(mem_dc, &rect, bg);

        let font = CreateFontW(
            -font_height,
            0,
            0,
            0,
            if bold { FW_BOLD.0 } else { FW_NORMAL.0 } as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            FF_SWISS.0 as u32,
            font_name,
        );
        let prev_font = SelectObject(mem_dc, HGDIOBJ(font.0));
        let _ = SetBkMode(mem_dc, TRANSPARENT);
        let _ = SetTextColor(mem_dc, COLORREF(fg_bgr));

        if !text.is_empty() {
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut wide,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
        let _ = GetDIBits(
            mem_dc,
            bmp,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        let _ = SelectObject(mem_dc, prev_font);
        let _ = SelectObject(mem_dc, prev_bmp);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = DeleteObject(HGDIOBJ(bg.0));
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        for px in bgra.as_chunks_mut::<4>().0 {
            *px = crate::capture::swap_red_blue_opaque(*px);
        }
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&bgra, width as u32, height as u32, ExtendedColorType::Rgba8)
            .expect("encode test png");
        png
    }
}

pub(crate) fn render_text_png(text: &str, width: i32, height: i32) -> Vec<u8> {
    render_styled_png(
        text,
        width,
        height,
        36,
        w!("Segoe UI"),
        0x00FFFFFF,
        0x00000000,
        true,
    )
}

#[test]
fn score_ocr_text_prefers_clean_multilingual_text_over_noise() {
    assert!(score_ocr_text("我叫长安") > score_ocr_text("... ---"));
    assert!(score_ocr_text("我叫长安 Chinese") > score_ocr_text("Chinese"));
    assert!(score_ocr_text("Xin chào thế giới") > score_ocr_text("|||"));
    assert_eq!(score_ocr_text("   ...   "), 0);
    let garbled_cjk_on_rust_code = "/ / / Semantic p ill- colors 、 for e a c h smart-format m 0 d e ．\n\
             PUb fn format—badge—palette(kind ： Option<SmartFormatKind>) 一 > （ COIO 「 52\n\
             match kind 还\n\
             Some(SmartFormatKind ： :C0de | SmartFormatKind · :Json\n\
             C0t0r32 ： :from-rgb(24, 2 的 38 ） ，";
    let clean_en_rust_code = "/// Semantic pill colors (fill, stroke, text, dot) for each smart-format mode.\n\
             pub fn format_badge_palette(kind: Option<SmartFormatKind>) -> (Color32, Color32)\n\
             match kind {\n\
             Some(SmartFormatKind::Code | SmartFormatKind::Json) => (\n\
             Color32::from_rgb(24, 20, 38),";
    assert!(
        score_ocr_text(clean_en_rust_code) > score_ocr_text(garbled_cjk_on_rust_code),
        "clean en-US code OCR must beat zh-Hans hallucinated output"
    );
}

#[test]
fn windows_ocr_extracts_rendered_text_and_handles_blank_image() {
    let blank_png = render_text_png("", 240, 80);
    let blank_text = extract_text_from_png(&blank_png).expect("ocr on blank png");
    assert!(
        blank_text.trim().is_empty(),
        "expected empty OCR result on blank image, got: {blank_text:?}"
    );

    let text_png = render_text_png("Hello World 2026", 480, 120);
    let extracted = extract_text_from_png(&text_png).expect("ocr on rendered text");
    let lower = extracted.to_ascii_lowercase();
    assert!(
        lower.contains("hello") && lower.contains("world"),
        "expected Windows.Media.Ocr to extract 'Hello World', got: {extracted:?}"
    );
}

pub(super) fn has_cjk_ocr_pack() -> bool {
    let _com = ComGuard::init_mta();
    OcrEngine::AvailableRecognizerLanguages()
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|lang| lang.LanguageTag().ok())
        .any(|tag| {
            let t = tag.to_string_lossy().to_ascii_lowercase();
            t.starts_with("zh") || t.starts_with("ja") || t.starts_with("ko")
        })
}

#[test]
fn windows_ocr_extracts_small_dark_mode_chinese_spotify_style() {
    if !has_cjk_ocr_pack() {
        // Skip CJK-specific glyph assertions on en-US-only CI runners without Chinese OCR packs.
        return;
    }
    let dark_zh_png = render_styled_png(
        "我叫长安，你叫故里",
        220,
        34,
        14,
        w!("Microsoft YaHei"),
        0x00121212,
        0x00B8B8B8,
        false,
    );
    let extracted = extract_text_from_png(&dark_zh_png).expect("ocr on dark-mode chinese");
    let has_chinese = extracted
        .chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    assert!(
        has_chinese,
        "expected Windows.Media.Ocr (zh-Hans-CN) to detect small dark-mode Chinese text, got: {extracted:?}"
    );

    let faint_zh_png = render_styled_png(
        "欧阳尚尚",
        92,
        24,
        13,
        w!("Microsoft YaHei"),
        0x00181818,
        0x00787878,
        false,
    );
    let extracted2 = extract_text_from_png(&faint_zh_png).expect("ocr on faint 4-char chinese");
    let has_chinese2 = extracted2
        .chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    assert!(
        has_chinese2,
        "expected Windows.Media.Ocr to detect faint 4-char Spotify Chinese '欧阳尚尚', got: {extracted2:?}"
    );
}

#[test]
fn real_png_fixture_dark_ui_code_card_extracts_full_text() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("dark_ui_code_card.png");
    let bytes = std::fs::read(&path).expect("read tests/fixtures/dark_ui_code_card.png");
    let text = extract_text_from_png(&bytes).expect("OCR dark_ui_code_card.png");
    let lower = text.to_ascii_lowercase();
    assert!(
        lower.contains("reticle") && lower.contains("windows") && lower.contains("cargo"),
        "expected full dark-mode UI + code pill text from fixture, got: {text:?}"
    );
}

#[test]
fn real_png_fixture_light_doc_checklist_extracts_all_lines() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("light_doc_checklist.png");
    let bytes = std::fs::read(&path).expect("read tests/fixtures/light_doc_checklist.png");
    let text = extract_text_from_png(&bytes).expect("OCR light_doc_checklist.png");
    let lower = text.to_ascii_lowercase();
    assert!(
        lower.contains("release checklist")
            && lower.contains("dwm")
            && lower.contains("side-docked")
            && lower.contains("upscaling"),
        "expected all checklist lines from light_doc_checklist.png, got: {text:?}"
    );
}

#[test]
fn real_png_fixture_dark_ui_cjk_card_extracts_multilingual_text() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("dark_ui_cjk_card.png");
    let bytes = std::fs::read(&path).expect("read tests/fixtures/dark_ui_cjk_card.png");
    let text = extract_text_from_png(&bytes).expect("OCR dark_ui_cjk_card.png");
    let lower = text.to_ascii_lowercase();
    assert!(
        lower.contains("midnight") && lower.contains("2026"),
        "expected Latin subtitle from dark_ui_cjk_card.png, got: {text:?}"
    );
    if has_cjk_ocr_pack() {
        assert!(
            text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
            "expected Chinese glyphs from dark_ui_cjk_card.png when CJK OCR pack is installed, got: {text:?}"
        );
    }
}

#[test]
fn real_png_fixture_annotation_composite_and_reencode_roundtrip() {
    use crate::capture::{CroppedImage, ScreenRect};
    use crate::snip::annotate::{AnnotationDoc, AnnotationOp, PALETTE, StrokeSize};
    use crate::snip::raster::composite_annotations;
    use crate::snip::state::ScreenPt;

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("dark_ui_code_card.png");
    let bytes = std::fs::read(&path).expect("read fixture png");
    let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
        .expect("decode fixture png")
        .into_rgba8();
    let (w, h) = decoded.dimensions();

    let mut cropped = CroppedImage {
        width: w,
        height: h,
        rgba: decoded.into_raw(),
        screen_rect: ScreenRect {
            x: 0,
            y: 0,
            width: w as i32,
            height: h as i32,
        },
    };

    let mut doc = AnnotationDoc::default();
    doc.push(AnnotationOp::Rect {
        from: ScreenPt { x: 40, y: 40 },
        to: ScreenPt { x: 360, y: 120 },
        color: PALETTE[0],
        stroke_px: StrokeSize::Medium.stroke_px(),
    });
    doc.push(AnnotationOp::Mosaic {
        rect: ScreenRect {
            x: 52,
            y: 194,
            width: 188,
            height: 44,
        },
        block_size: 10,
    });

    let before = cropped.rgba.clone();
    composite_annotations(&mut cropped, &doc);
    assert_ne!(
        cropped.rgba, before,
        "compositing annotations onto real PNG fixture must mutate pixels"
    );

    let reencoded = cropped
        .to_captured_region()
        .expect("re-encode annotated png");
    let verified = image::load_from_memory_with_format(&reencoded.png_bytes, ImageFormat::Png)
        .expect("re-decode annotated png")
        .into_rgba8();
    assert_eq!(verified.dimensions(), (w, h));
}
