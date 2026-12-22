#[cfg(test)]
#[path = "ocr_hard_tests.rs"]
mod hard_tests;

use image::imageops::FilterType;
use image::{ImageBuffer, ImageFormat, Rgba};
use std::ops::Deref;
use thiserror::Error;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

const MAX_OCR_DIM: u32 = 3600;
const OCR_BORDER_PAD: u32 = 40;

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("failed to decode cropped PNG for OCR: {0}")]
    ImageDecode(String),
    #[error("no Windows OCR language packs are installed on this machine")]
    NoRecognizerAvailable,
    #[error("Windows.Media.Ocr failed: {0}")]
    WinRt(String),
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init_mta() -> Self {
        // SAFETY: Standard WinRT/COM thread initialization; paired with CoUninitialize only if S_OK/S_FALSE.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Matches a successful CoInitializeEx on the same thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct OcrWordBox {
    pub(super) text: String,
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) height: f32,
}

/// Reconstructs true visual lines from `OcrWord` bounding rectangles so multi-column UIs,
/// terminal logs (`timestamp | LEVEL | message`), tables, and indented code stay on their
/// exact horizontal rows instead of being split vertically into columns by `OcrResult::Lines()`.
pub(super) fn reconstruct_lines_from_words(mut words: Vec<OcrWordBox>) -> String {
    if words.is_empty() {
        return String::new();
    }
    words.sort_by(|a, b| {
        let ay = a.y + a.height * 0.5;
        let by = b.y + b.height * 0.5;
        ay.total_cmp(&by).then_with(|| a.x.total_cmp(&b.x))
    });

    struct Row {
        cy_sum: f32,
        h_sum: f32,
        words: Vec<OcrWordBox>,
    }

    let mut rows: Vec<Row> = Vec::new();
    for w in words {
        let w_cy = w.y + w.height * 0.5;
        let mut best_row: Option<usize> = None;
        let mut best_dist = f32::MAX;
        for (idx, row) in rows.iter().enumerate() {
            let count = row.words.len() as f32;
            let row_cy = row.cy_sum / count;
            let row_h = (row.h_sum / count).max(10.0);
            let tol = (row_h * 0.52).max(6.0);
            let dist = (w_cy - row_cy).abs();
            if dist <= tol && dist < best_dist {
                best_dist = dist;
                best_row = Some(idx);
            }
        }
        if let Some(idx) = best_row {
            let row = &mut rows[idx];
            row.cy_sum += w_cy;
            row.h_sum += w.height;
            row.words.push(w);
        } else {
            rows.push(Row {
                cy_sum: w_cy,
                h_sum: w.height,
                words: vec![w],
            });
        }
    }

    rows.sort_by(|a, b| {
        let ay = a.cy_sum / a.words.len() as f32;
        let by = b.cy_sum / b.words.len() as f32;
        ay.total_cmp(&by)
    });

    let mut lines_out = Vec::with_capacity(rows.len());
    for mut row in rows {
        row.words.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut line = String::new();
        let mut prev_right: Option<f32> = None;
        let mut prev_h: f32 = 12.0;

        for word in row.words {
            let tok = fix_slashed_zero_artifacts(word.text.trim());
            if tok.is_empty() {
                continue;
            }
            if !line.is_empty() {
                let prev_ch = line.chars().last();
                let next_ch = tok.chars().next();
                let prev_cjk = prev_ch.is_some_and(is_cjk_or_kana_hangul);
                let next_cjk = next_ch.is_some_and(is_cjk_or_kana_hangul);
                let gap = prev_right.map(|r| word.x - r).unwrap_or(f32::MAX);
                let ref_h = prev_h.max(word.height).max(10.0);

                // Omit artificial spaces when Windows OCR splits a single token across tight
                // punctuation (`.`, `:`, `_`, `/`, `(`), Rust `::` paths, dotted identifiers, or
                // split uppercase letters (`OC` + `R`).
                let tight_punct = gap <= ref_h * 0.24
                    && (prev_ch.is_some_and(|c| matches!(c, '.' | ':' | '_' | '/' | '(' | '['))
                        || next_ch.is_some_and(|c| {
                            matches!(c, '.' | ':' | '_' | ')' | ']' | ',' | ';')
                        }));
                let tight_split_caps = gap <= ref_h * 0.14
                    && prev_ch.is_some_and(|c| c.is_ascii_uppercase())
                    && next_ch.is_some_and(|c| c.is_ascii_uppercase());
                let double_colon = prev_ch == Some(':') && next_ch == Some(':');
                let after_double_colon = line.ends_with("::")
                    && gap <= ref_h * 0.55
                    && next_ch.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                let dotted_ident = gap <= ref_h * 0.50
                    && ((prev_ch == Some('.') && next_ch.is_some_and(|c| c.is_ascii_lowercase()))
                        || (next_ch == Some('.')
                            && prev_ch.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')));

                let omit_space = (prev_cjk && next_cjk)
                    || tight_punct
                    || tight_split_caps
                    || double_colon
                    || after_double_colon
                    || dotted_ident;
                if !omit_space {
                    line.push(' ');
                }
            }
            line.push_str(&tok);
            prev_right = Some(word.x + word.width);
            prev_h = word.height;
        }
        if !line.is_empty() {
            lines_out.push(line);
        }
    }
    lines_out.join("\n")
}

/// Repairs Consolas/monospace slashed-zero `0` misrecognized by Windows OCR as `Ø` (`U+00D8`)
/// when adjacent to ASCII digits or `=`/`-` (e.g., `396Ø` -> `3960`, `exit=Ø` -> `exit=0`),
/// while preserving real Nordic words like `Øslo`.
pub(super) fn fix_slashed_zero_artifacts(tok: &str) -> String {
    if !tok.contains('Ø') && !tok.contains('ø') {
        return tok.to_string();
    }
    let chars: Vec<char> = tok.chars().collect();
    let mut out = String::with_capacity(tok.len());
    for (i, &ch) in chars.iter().enumerate() {
        if matches!(ch, 'Ø' | 'ø') {
            let prev = i.checked_sub(1).and_then(|p| chars.get(p)).copied();
            let next = chars.get(i + 1).copied();
            let numeric_ctx = prev
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '=' | '-' | '(' | ':' | ','))
                || next.is_some_and(|c| c.is_ascii_digit() || matches!(c, ')' | ',' | ';' | '%'));
            if numeric_ctx {
                out.push('0');
                continue;
            }
        }
        out.push(ch);
    }
    out
}

fn recognize_with_engine(engine: &OcrEngine, bitmap: &SoftwareBitmap) -> Result<String, OcrError> {
    let async_op = engine
        .RecognizeAsync(bitmap)
        .map_err(|e| OcrError::WinRt(format!("OcrEngine::RecognizeAsync: {e}")))?;
    let result = async_op
        .join()
        .map_err(|e| OcrError::WinRt(format!("OcrResult::join: {e}")))?;

    let lines = result
        .Lines()
        .map_err(|e| OcrError::WinRt(format!("OcrResult::Lines: {e}")))?;

    let mut word_boxes = Vec::new();
    let mut fallback_lines = Vec::new();
    for line in lines {
        if let Ok(words) = line.Words() {
            for word in words {
                if let (Ok(text), Ok(rect)) = (word.Text(), word.BoundingRect()) {
                    let s = text.to_string_lossy().trim().to_string();
                    if !s.is_empty() && rect.Height > 0.0 {
                        word_boxes.push(OcrWordBox {
                            text: s,
                            x: rect.X,
                            y: rect.Y,
                            width: rect.Width.max(0.0),
                            height: rect.Height,
                        });
                    }
                }
            }
        }
        if let Ok(text) = line.Text() {
            let s = text.to_string_lossy().trim().to_string();
            if !s.is_empty() {
                fallback_lines.push(s);
            }
        }
    }

    if !word_boxes.is_empty() {
        Ok(reconstruct_lines_from_words(word_boxes))
    } else {
        Ok(fallback_lines.join("\n"))
    }
}

fn is_cjk_or_kana_hangul(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF
    )
}

fn is_fullwidth_cjk_punct(ch: char) -> bool {
    matches!(
        ch,
        '：' | '，' | '。' | '！' | '？' | '；' | '、' | '（' | '）' | '「' | '」' | '『' | '』'
            | '【' | '】' | '．' | '—' | '〔' | '〕'
    )
}

/// Scores OCR output quality so multi-language Windows OCR picks the cleanest script match.
/// Rewards genuine multi-character CJK/non-ASCII text while heavily penalizing CJK recognizer
/// hallucinations (stray CJK chars, fullwidth punctuation `：）（．`, and spaced-out single-letter
/// fragments like `e a c h` or `m 0 d e`) on English/code screenshots.
pub fn score_ocr_text(text: &str) -> usize {
    let mut ascii_alpha = 0usize;
    let mut non_ascii_alpha = 0usize;
    let mut cjk_alpha = 0usize;
    let mut cjk_adjacent_pairs = 0usize;
    let mut fullwidth_punct = 0usize;
    let mut digits = 0usize;
    let mut prev_was_cjk = false;

    for ch in text.chars() {
        if is_cjk_or_kana_hangul(ch) {
            cjk_alpha += 1;
            non_ascii_alpha += 1;
            if prev_was_cjk {
                cjk_adjacent_pairs += 1;
            }
            prev_was_cjk = true;
        } else {
            if ch.is_alphabetic() {
                if ch.is_ascii() {
                    ascii_alpha += 1;
                } else {
                    non_ascii_alpha += 1;
                }
            } else if ch.is_ascii_digit() {
                digits += 1;
            } else if is_fullwidth_cjk_punct(ch) {
                fullwidth_punct += 1;
            }
            if !ch.is_whitespace() {
                prev_was_cjk = false;
            }
        }
    }

    let total_alpha = ascii_alpha + non_ascii_alpha;
    if total_alpha == 0 && digits == 0 {
        return 0;
    }

    // Genuine CJK/multilingual content has either adjacent CJK clusters (even across Windows OCR
    // single spaces) or meaningful CJK density, rather than 1-3 stray glyphs in 98% ASCII code.
    let genuine_cjk = cjk_alpha >= 2 && (cjk_adjacent_pairs >= 1 || cjk_alpha * 10 >= total_alpha);
    let latin_dominant = ascii_alpha >= 12 && ascii_alpha * 10 >= total_alpha * 8;

    let mut score: isize = (ascii_alpha as isize) * 2 + (digits as isize);

    let non_cjk_non_ascii = non_ascii_alpha.saturating_sub(cjk_alpha);
    score += (non_cjk_non_ascii as isize) * 5;

    if genuine_cjk && !latin_dominant {
        score += (cjk_alpha as isize) * 6;
    } else if genuine_cjk {
        score += (cjk_alpha as isize) * 5;
    } else if latin_dominant {
        // Isolated stray CJK glyphs (like `还`, `的`) inside English/code are hallucinations.
        score -= (cjk_alpha as isize) * 10;
    } else {
        score += (cjk_alpha as isize) * 4;
    }

    // Fullwidth CJK punctuation (`：`, `）`, `．`, `「`) inside Latin-dominant text is strong noise.
    if latin_dominant && !genuine_cjk {
        score -= (fullwidth_punct as isize) * 12;
    }

    let mut single_ascii_run = 0usize;
    for tok in text.split_whitespace() {
        let len = tok.chars().count();
        let all_ascii_alnum = tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if all_ascii_alnum && len >= 3 {
            score += 2;
            single_ascii_run = 0;
        } else if len == 1 && tok.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '/') {
            single_ascii_run += 1;
            if single_ascii_run >= 2 {
                score -= 5;
            }
        } else {
            single_ascii_run = 0;
        }
    }

    score.max(0) as usize
}

fn average_luma(raw: &[u8]) -> f32 {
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
enum ContrastMode {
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

/// Computes the upscale factor once so dark-mode passes share a single Catmull-Rom resize.
fn scale_for_ocr<C: Deref<Target = [u8]>>(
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

/// Fuses contrast stretch / Otsu binarization, 40px quiet-zone padding, and RGBA->BGRA conversion
/// into a single direct-to-BGRA allocation using integer luma + 256-entry LUT.
fn preprocess_to_software_bitmap(
    raw_rgba: &[u8],
    rw: u32,
    rh: u32,
    mode: ContrastMode,
) -> Result<SoftwareBitmap, OcrError> {
    let pad = OCR_BORDER_PAD as usize;
    let rw_u = rw as usize;
    let rh_u = rh as usize;
    let out_w = rw_u + pad * 2;
    let out_h = rh_u + pad * 2;

    let fill_bgra = match mode {
        ContrastMode::None if raw_rgba.len() >= 4 => [raw_rgba[2], raw_rgba[1], raw_rgba[0], 255],
        _ => [255u8, 255, 255, 255],
    };
    let mut bgra = vec![0u8; out_w * out_h * 4];
    for px in bgra.as_chunks_mut::<4>().0 {
        *px = fill_bgra;
    }

    match mode {
        ContrastMode::None => {
            for y in 0..rh_u {
                let src_row = &raw_rgba[y * rw_u * 4..(y + 1) * rw_u * 4];
                let dst_start = ((y + pad) * out_w + pad) * 4;
                let dst_row = &mut bgra[dst_start..dst_start + rw_u * 4];
                for (s, d) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
        }
        ContrastMode::InvertPercentileStretch | ContrastMode::BinarizeOtsu { .. } => {
            let total = (rw_u * rh_u) as u64;
            let mut luma_buf = Vec::with_capacity(rw_u * rh_u);
            let mut hist = [0u32; 256];
            let invert = !matches!(mode, ContrastMode::BinarizeOtsu { invert: false });
            for px in raw_rgba.as_chunks::<4>().0 {
                let v = if invert {
                    255 - dark_syntax_luma(px[0], px[1], px[2])
                } else {
                    rgb_luma(px[0], px[1], px[2])
                };
                luma_buf.push(v);
                hist[v as usize] += 1;
            }

            let mut lut = [0u8; 256];
            match mode {
                ContrastMode::InvertPercentileStretch => {
                    // Use 1st..98th percentile so stray 1px window borders don't defeat stretching.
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
                    for (v, out_v) in lut.iter_mut().enumerate() {
                        *out_v = if span > 16 {
                            (((v as u8).saturating_sub(lo) as u32 * 255) / span as u32).min(255)
                                as u8
                        } else {
                            v as u8
                        };
                    }
                }
                ContrastMode::BinarizeOtsu { .. } => {
                    let threshold = otsu_threshold(&hist, total);
                    for (v, out_v) in lut.iter_mut().enumerate() {
                        *out_v = if (v as u8) < threshold { 0 } else { 255 };
                    }
                }
                ContrastMode::None => unreachable!(),
            }

            for y in 0..rh_u {
                let src_row = &luma_buf[y * rw_u..(y + 1) * rw_u];
                let dst_start = ((y + pad) * out_w + pad) * 4;
                let dst_row = &mut bgra[dst_start..dst_start + rw_u * 4];
                for (&v, d) in src_row.iter().zip(dst_row.as_chunks_mut::<4>().0.iter_mut()) {
                    let g = lut[v as usize];
                    d[0] = g;
                    d[1] = g;
                    d[2] = g;
                    d[3] = 255;
                }
            }
        }
    }

    let writer =
        DataWriter::new().map_err(|e| OcrError::WinRt(format!("DataWriter::new: {e}")))?;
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

fn build_candidate_engines() -> Result<Vec<(String, OcrEngine)>, OcrError> {
    let mut engines = Vec::new();
    let mut seen_tags = std::collections::HashSet::new();

    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        let tag = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|_| "profile".to_string());
        seen_tags.insert(tag.clone());
        engines.push((tag, engine));
    }

    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        let mut fallback_langs: Vec<(String, Language)> = Vec::new();
        for lang in langs {
            let tag = lang
                .LanguageTag()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !tag.is_empty() && !seen_tags.contains(&tag) {
                fallback_langs.push((tag, lang));
            }
        }
        fallback_langs.sort_by_key(|(tag, _)| if tag.starts_with("en") { 0 } else { 1 });
        for (tag, lang) in fallback_langs.into_iter().take(6) {
            if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                seen_tags.insert(tag.clone());
                engines.push((tag, engine));
            }
        }
    }

    if engines.is_empty() {
        return Err(OcrError::NoRecognizerAvailable);
    }
    Ok(engines)
}

fn run_engines_best(engines: &[(String, OcrEngine)], bitmap: &SoftwareBitmap) -> (String, usize) {
    let mut best_text = String::new();
    let mut best_score = 0usize;

    for (tag, engine) in engines {
        match recognize_with_engine(engine, bitmap) {
            Ok(text) => {
                let score = score_ocr_text(&text);
                if score > best_score || (best_text.is_empty() && !text.is_empty()) {
                    best_score = score;
                    best_text = text;
                }
            }
            Err(err) => {
                log::warn!("Windows OCR recognizer '{tag}' failed: {err}");
            }
        }
    }
    (best_text, best_score)
}

fn run_single_ocr_pass(
    engines: &[(String, OcrEngine)],
    raw_rgba: &[u8],
    rw: u32,
    rh: u32,
    mode: ContrastMode,
) -> Result<(String, usize), OcrError> {
    let _com = ComGuard::init_mta();
    let bmp = preprocess_to_software_bitmap(raw_rgba, rw, rh, mode)?;
    Ok(run_engines_best(engines, &bmp))
}

/// Extract text directly from raw RGBA pixels without any PNG encode/decode or buffer clone.
pub fn extract_text_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<String, OcrError> {
    if width == 0 || height == 0 {
        return Ok(String::new());
    }
    let img = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(width, height, rgba)
        .ok_or_else(|| OcrError::ImageDecode("invalid RGBA buffer dimensions".to_string()))?;
    extract_text_from_rgba_image(&img)
}

/// Extract text from cropped PNG bytes using Windows built-in offline `Windows.Media.Ocr`.
pub fn extract_text_from_png(png_bytes: &[u8]) -> Result<String, OcrError> {
    let decoded = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .map_err(|e| OcrError::ImageDecode(e.to_string()))?
        .to_rgba8();
    extract_text_from_rgba_image(&decoded)
}

fn extract_text_from_rgba_image<C: Deref<Target = [u8]>>(
    decoded: &ImageBuffer<Rgba<u8>, C>,
) -> Result<String, OcrError> {
    let started = std::time::Instant::now();
    let _com = ComGuard::init_mta();

    if decoded.width() == 0 || decoded.height() == 0 {
        return Ok(String::new());
    }

    let engine_max_dim = OcrEngine::MaxImageDimension()
        .ok()
        .filter(|&d| d >= 512)
        .unwrap_or(MAX_OCR_DIM)
        .min(MAX_OCR_DIM);
    let engines = build_candidate_engines()?;
    let is_dark_bg = average_luma(decoded.as_raw()) < 126.0;

    // Upscale ONCE and reuse the resized buffer across dark-mode and Otsu fallback passes.
    let upscaled = scale_for_ocr(decoded, engine_max_dim);
    let (raw_rgba, rw, rh) = match &upscaled {
        Some(img) => (img.as_raw().as_slice(), img.width(), img.height()),
        None => (decoded.as_raw().as_ref(), decoded.width(), decoded.height()),
    };

    let (mut best_text, mut best_score) = if is_dark_bg {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        if cores <= 2 {
            // Avoid 2-thread WinRT contention and double peak RAM on 1-2 core CPUs while
            // running the exact same two passes for identical recall.
            let r1 = run_single_ocr_pass(
                &engines,
                raw_rgba,
                rw,
                rh,
                ContrastMode::InvertPercentileStretch,
            );
            let r2 = run_single_ocr_pass(&engines, raw_rgba, rw, rh, ContrastMode::None);
            match (r1, r2) {
                (Ok((t1, s1)), Ok((t2, s2))) => if s2 > s1 { (t2, s2) } else { (t1, s1) },
                (Ok(ok), Err(_)) | (Err(_), Ok(ok)) => ok,
                (Err(err), Err(_)) => return Err(err),
            }
        } else {
            // Each concurrent thread uses its own OcrEngine instances because WinRT
            // OcrEngine::RecognizeAsync is not re-entrant across simultaneous calls.
            std::thread::scope(|s| {
                let h1 = s.spawn(|| {
                    run_single_ocr_pass(
                        &engines,
                        raw_rgba,
                        rw,
                        rh,
                        ContrastMode::InvertPercentileStretch,
                    )
                });
                let h2 = s.spawn(|| {
                    let _com = ComGuard::init_mta();
                    let pass2_engines = build_candidate_engines()?;
                    run_single_ocr_pass(&pass2_engines, raw_rgba, rw, rh, ContrastMode::None)
                });
                let r1 = h1
                    .join()
                    .map_err(|_| OcrError::WinRt("OCR pass 1 thread panicked".to_string()))?;
                let r2 = h2
                    .join()
                    .map_err(|_| OcrError::WinRt("OCR pass 2 thread panicked".to_string()))?;
                match (r1, r2) {
                    (Ok((t1, s1)), Ok((t2, s2))) => Ok(if s2 > s1 { (t2, s2) } else { (t1, s1) }),
                    (Ok(ok), Err(_)) | (Err(_), Ok(ok)) => Ok(ok),
                    (Err(err), Err(_)) => Err(err),
                }
            })?
        }
    } else {
        run_single_ocr_pass(&engines, raw_rgba, rw, rh, ContrastMode::None)?
    };

    // Pass 3: If low-contrast tiny text still yielded little/no text, run Otsu binarized fallback.
    if best_score < 12 {
        let (otsu_text, otsu_score) = run_single_ocr_pass(
            &engines,
            raw_rgba,
            rw,
            rh,
            ContrastMode::BinarizeOtsu { invert: is_dark_bg },
        )?;
        if otsu_score > best_score {
            best_text = otsu_text;
            best_score = otsu_score;
        }
    }

    log::info!(
        "OCR finished (dark_bg={is_dark_bg}, engines={}, score={best_score}, chars={}, elapsed={}ms)",
        engines.len(),
        best_text.chars().count(),
        started.elapsed().as_millis(),
    );
    Ok(best_text)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush, DeleteDC,
        DeleteObject, DrawTextW, FillRect, GetDC, GetDIBits, ReleaseDC, SelectObject, SetBkMode,
        SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
        DEFAULT_QUALITY, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD,
        FW_NORMAL, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
    };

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

            let mut rgba = Vec::with_capacity(bgra.len());
            for px in bgra.as_chunks::<4>().0 {
                rgba.push(px[2]);
                rgba.push(px[1]);
                rgba.push(px[0]);
                rgba.push(255);
            }
            let mut png = Vec::new();
            PngEncoder::new(&mut png)
                .write_image(&rgba, width as u32, height as u32, ExtendedColorType::Rgba8)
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
        let garbled_cjk_on_rust_code =
            "/ / / Semantic p ill- colors 、 for e a c h smart-format m 0 d e ．\n\
             PUb fn format—badge—palette(kind ： Option<SmartFormatKind>) 一 > （ COIO 「 52\n\
             match kind 还\n\
             Some(SmartFormatKind ： :C0de | SmartFormatKind · :Json\n\
             C0t0r32 ： :from-rgb(24, 2 的 38 ） ，";
        let clean_en_rust_code =
            "/// Semantic pill colors (fill, stroke, text, dot) for each smart-format mode.\n\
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
        let has_chinese = extracted.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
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
        let has_chinese2 = extracted2.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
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
        use crate::snip::annotate::{AnnotationDoc, AnnotationOp, StrokeSize, PALETTE};
        use crate::snip::raster::composite_annotations;
        use crate::snip::state::ScreenPt;

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("dark_ui_code_card.png");
        let bytes = std::fs::read(&path).expect("read fixture png");
        let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
            .expect("decode fixture png")
            .to_rgba8();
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

        let reencoded = cropped.to_captured_region().expect("re-encode annotated png");
        let verified = image::load_from_memory_with_format(&reencoded.png_bytes, ImageFormat::Png)
            .expect("re-decode annotated png")
            .to_rgba8();
        assert_eq!(verified.dimensions(), (w, h));
    }
}
