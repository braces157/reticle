#[cfg(test)]
mod hard_tests;
mod layout;
mod preprocess;
mod score;
#[cfg(test)]
pub(crate) mod tests;

use layout::{OcrWordBox, reconstruct_lines_from_words};
use preprocess::{ContrastMode, average_luma, preprocess_to_software_bitmap, scale_for_ocr};
pub use score::score_ocr_text;
pub(crate) use score::{is_cjk_char, is_cjk_punct};

use image::{ImageBuffer, ImageFormat, Rgba};
use std::ops::Deref;
use thiserror::Error;
use windows::Globalization::Language;
use windows::Graphics::Imaging::SoftwareBitmap;
use windows::Media::Ocr::OcrEngine;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

const MAX_OCR_DIM: u32 = 3600;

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
    let mut fallback = String::new();
    for line in lines {
        if let Ok(words) = line.Words() {
            for word in words {
                if let (Ok(text), Ok(rect)) = (word.Text(), word.BoundingRect()) {
                    let s = text.to_string_lossy();
                    if !s.trim().is_empty() && rect.Height > 0.0 {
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
        if word_boxes.is_empty()
            && let Ok(text) = line.Text()
        {
            let s = text.to_string_lossy();
            if !s.trim().is_empty() {
                if !fallback.is_empty() {
                    fallback.push('\n');
                }
                fallback.push_str(s.trim());
            }
        }
    }

    if !word_boxes.is_empty() {
        Ok(reconstruct_lines_from_words(word_boxes))
    } else {
        Ok(fallback)
    }
}

fn build_candidate_engines() -> Result<Vec<(String, OcrEngine)>, OcrError> {
    let mut engines = Vec::new();

    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        let tag = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|_| "profile".to_string());
        engines.push((tag, engine));
    }

    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        let mut fallback_langs: Vec<(String, Language)> = Vec::new();
        for lang in langs {
            let tag = lang
                .LanguageTag()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !tag.is_empty() && !engines.iter().any(|(known, _)| known == &tag) {
                fallback_langs.push((tag, lang));
            }
        }
        fallback_langs.sort_by_key(|(tag, _)| if tag.starts_with("en") { 0 } else { 1 });
        for (tag, lang) in fallback_langs.into_iter().take(6) {
            if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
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

type PassResult = Result<(String, usize), OcrError>;

fn best_dark_pass(engines: &[(String, OcrEngine)], raw: &[u8], w: u32, h: u32) -> PassResult {
    let stretched =
        || run_single_ocr_pass(engines, raw, w, h, ContrastMode::InvertPercentileStretch);
    let original = |engines: &[(String, OcrEngine)]| {
        run_single_ocr_pass(engines, raw, w, h, ContrastMode::None)
    };
    let (first, second) = if std::thread::available_parallelism().is_ok_and(|n| n.get() > 2) {
        // Concurrent RecognizeAsync calls require separate engines and COM initialization.
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                let _com = ComGuard::init_mta();
                stretched()
            });
            let second = scope.spawn(|| {
                let _com = ComGuard::init_mta();
                original(&build_candidate_engines()?)
            });
            let first = first
                .join()
                .map_err(|_| OcrError::WinRt("OCR pass 1 thread panicked".into()))?;
            let second = second
                .join()
                .map_err(|_| OcrError::WinRt("OCR pass 2 thread panicked".into()))?;
            Ok::<_, OcrError>((first, second))
        })?
    } else {
        (stretched(), original(engines))
    };
    match (first, second) {
        (Ok(a), Ok(b)) if b.1 > a.1 => Ok(b),
        (Ok(a), _) => Ok(a),
        (Err(_), Ok(b)) => Ok(b),
        (Err(e), Err(_)) => Err(e),
    }
}

fn run_single_ocr_pass(
    engines: &[(String, OcrEngine)],
    raw_rgba: &[u8],
    rw: u32,
    rh: u32,
    mode: ContrastMode,
) -> PassResult {
    let bmp = preprocess_to_software_bitmap(raw_rgba, rw, rh, mode)?;
    Ok(run_engines_best(engines, &bmp))
}

pub fn extract_text_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<String, OcrError> {
    if width == 0 || height == 0 {
        return Ok(String::new());
    }
    let img = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(width, height, rgba)
        .ok_or_else(|| OcrError::ImageDecode("invalid RGBA buffer dimensions".to_string()))?;
    extract_text_from_rgba_image(&img)
}

pub fn extract_text_from_png(png_bytes: &[u8]) -> Result<String, OcrError> {
    let decoded = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .map_err(|e| OcrError::ImageDecode(e.to_string()))?
        .into_rgba8();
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

    let upscaled = scale_for_ocr(decoded, engine_max_dim);
    let (raw_rgba, rw, rh) = match &upscaled {
        Some(img) => (img.as_raw().as_slice(), img.width(), img.height()),
        None => (decoded.as_raw().as_ref(), decoded.width(), decoded.height()),
    };

    let (mut best_text, mut best_score) = if is_dark_bg {
        best_dark_pass(&engines, raw_rgba, rw, rh)?
    } else {
        run_single_ocr_pass(&engines, raw_rgba, rw, rh, ContrastMode::None)?
    };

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
