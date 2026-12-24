use crate::config::{AiProviderConfig, AiProviderKind};
use crate::http::{CancelToken, HttpClient, HttpRequest};
use crate::ocr;
use crate::providers::stream::{SseProviderKind, SseStreamConsumer, StreamStats};
use crate::providers::{
    AskRequest, DeltaCallback, SnipAction, SnipError, SnipInput, SnipOutput, SnipProvider,
};
mod payload;
use base64::Engine;
use payload::{
    OpenAiGateway, build_gemini_ask_body, build_gemini_request_body, build_openai_ask_body,
    build_openai_request_body,
};
use serde_json::Value;
use std::time::Instant;

const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
const GEMINI_API_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";

pub struct ByokAiProvider {
    http: HttpClient,
    config: AiProviderConfig,
    gateway: OpenAiGateway,
}

struct JsonStreamSpec<'a> {
    body: Value,
    started: Instant,
    on_delta: Option<&'a DeltaCallback>,
    cancel: Option<&'a CancelToken>,
}

type StreamResult = Result<(String, u128, StreamStats), String>;

impl ByokAiProvider {
    pub fn new(http: HttpClient, config: AiProviderConfig) -> Self {
        let gateway = OpenAiGateway::parse(Self::openai_base_url(&config));
        Self {
            http,
            config,
            gateway,
        }
    }

    fn openai_base_url(config: &AiProviderConfig) -> &str {
        config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_OPENAI_BASE_URL)
    }

    pub fn label(&self) -> String {
        let vendor = match self.config.provider {
            AiProviderKind::Gemini => "Gemini",
            AiProviderKind::OpenAi => self.gateway.vendor(),
        };
        format!("{vendor} ({})", self.config.effective_model())
    }

    fn build_prompt(action: SnipAction, target_language: &str) -> String {
        match action {
            SnipAction::Translate => format!(
                "Translate all visible text in the image cleanly into `{target_language}`. \
                 Output only the translation, preserving layout/lists/code identifiers. \
                 If there is no readable text, reply exactly `NO_TEXT_DETECTED`."
            ),
            SnipAction::ExplainCode => format!(
                "Explain this screenshot of code or technical output concisely in `{target_language}` (GitHub-flavored Markdown, under ~120 words). \
                 Do NOT restate syntax line-by-line or retype the screenshot:\n\
                 - **What it does**: 1 plain-English sentence on purpose and effect.\n\
                 - **How it works**: 2–4 short bullets on key steps/symbols in inline `code`.\n\
                 - **Watch out for**: 1 short bullet on a real bug/gotcha (omit if none).\n\
                 If there is no readable code or technical text in the image, reply exactly `NO_TEXT_DETECTED`."
            ),
            SnipAction::Ocr => {
                "Transcribe all visible text and code from this image verbatim. \
                 Preserve exact characters, capitalization, underscores, punctuation, symbols, indentation, and line breaks. \
                 Output ONLY the raw transcribed text with no markdown code fences (no ```), no commentary, and no explanation. \
                 If there is no readable text at all, reply exactly `NO_TEXT_DETECTED`."
                    .to_string()
            }
        }
    }

    fn send_json_stream(&self, spec: JsonStreamSpec<'_>) -> StreamResult {
        let JsonStreamSpec {
            body,
            started,
            on_delta,
            cancel,
        } = spec;
        let key = self.config.api_key.trim();
        let auth;
        let (url, headers, vendor, kind) = match self.config.provider {
            AiProviderKind::Gemini => {
                let model = self.config.effective_model();
                let method = if on_delta.is_some() {
                    "streamGenerateContent?alt=sse"
                } else {
                    "generateContent"
                };
                (
                    format!("{GEMINI_API_BASE_URL}/{model}:{method}"),
                    vec![
                        ("Content-Type", "application/json"),
                        ("x-goog-api-key", key),
                    ],
                    "Gemini",
                    SseProviderKind::Gemini,
                )
            }
            AiProviderKind::OpenAi => {
                auth = format!("Bearer {key}");
                (
                    build_openai_completions_url(Self::openai_base_url(&self.config)),
                    self.gateway.headers(&auth),
                    self.gateway.vendor(),
                    SseProviderKind::OpenAi,
                )
            }
        };
        let payload = serde_json::to_vec(&body).map_err(|e| format!("JSON encode error: {e}"))?;
        drop(body);
        let api_error = |status, text: &str| {
            let detail = extract_api_error(text).unwrap_or_else(|| format!("HTTP {status}"));
            format!("{vendor} API error ({status}): {detail}")
        };

        if let Some(cb) = on_delta {
            let (status, _, (headers_ms, consumer, err_buf)) = self.http.send_stream_with_head(
                HttpRequest {
                    method: "POST",
                    url: &url,
                    headers: &headers,
                    body: &payload,
                    cancel,
                },
                |st, ct| {
                    let hms = started.elapsed().as_millis();
                    let c = (200..300)
                        .contains(&st)
                        .then(|| SseStreamConsumer::new(ct, kind, started, cb.as_ref()));
                    (hms, c, Vec::<u8>::new())
                },
                |(_, consumer, err_buf), chunk| {
                    if let Some(c) = consumer.as_mut() {
                        c.push_chunk(chunk)
                    } else {
                        err_buf.extend_from_slice(chunk);
                        Ok(())
                    }
                },
            )?;
            if !(200..300).contains(&status) {
                let text = String::from_utf8_lossy(&err_buf);
                return Err(api_error(status, &text));
            }
            let (content, stats) = consumer
                .ok_or_else(|| format!("{vendor} stream failed to initialize ({status})"))?
                .finish()?;
            Ok((content, headers_ms, stats))
        } else {
            let (status, text) = self.http.post_bytes(&url, &headers, &payload, cancel)?;
            let headers_ms = started.elapsed().as_millis();
            if !(200..300).contains(&status) {
                return Err(api_error(status, &text));
            }
            let content = match kind {
                SseProviderKind::Gemini => parse_gemini_response(&text)?,
                SseProviderKind::OpenAi => parse_openai_response(&text)?,
            };
            let stats = StreamStats {
                ttft_ms: Some(started.elapsed().as_millis()),
                content_chunks: 1,
                content_chars: content.chars().count(),
                ..Default::default()
            };
            Ok((content, headers_ms, stats))
        }
    }

    fn run_request(
        &self,
        input: SnipInput,
        on_delta: Option<DeltaCallback>,
        cancel: Option<&CancelToken>,
    ) -> Result<SnipOutput, SnipError> {
        let started = Instant::now();
        let image_len = input.image_bytes_len.unwrap_or(input.image_bytes.len());
        let prompt = input
            .custom_prompt
            .unwrap_or_else(|| Self::build_prompt(input.action, &input.target_language));
        let precomputed = input
            .precomputed_ocr
            .map(trim_owned)
            .filter(|s| !s.is_empty());
        let image = input.image_b64.unwrap_or_else(|| {
            std::sync::Arc::new(
                base64::engine::general_purpose::STANDARD.encode(&input.image_bytes),
            )
        });
        let ocr_handle = (precomputed.is_none() && input.image_mime == "image/png")
            .then(|| std::thread::spawn(move || ocr::extract_text_from_png(&input.image_bytes)));

        let model = self.config.effective_model();
        let body = match self.config.provider {
            AiProviderKind::Gemini => {
                build_gemini_request_body(model, input.action, &prompt, &image, input.image_mime)
            }
            AiProviderKind::OpenAi => build_openai_request_body(
                self.gateway,
                model,
                input.action,
                prompt,
                &image,
                input.image_mime,
                on_delta.is_some(),
            ),
        };
        let b64_len = image.len();
        drop(image);
        let result = self.send_json_stream(JsonStreamSpec {
            body,
            started,
            on_delta: on_delta.as_ref(),
            cancel,
        });
        let label = self.label();
        let dims = input
            .image_dims
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_else(|| "unknown".to_string());
        log_request(
            format_args!(
                "action={:?} provider={label} dims={dims} img={}KB b64={}KB",
                input.action,
                image_len / 1024,
                b64_len / 1024
            ),
            started,
            &result,
        );
        if let Ok((_, _, stats)) = &result
            && stats.reasoning_chunks > 0
        {
            log::warn!(
                "[AI] model emitted {} hidden reasoning chunks ({} chars) before/during visible output; gateway may have ignored thinking-disable parameters",
                stats.reasoning_chunks,
                stats.reasoning_chars,
            );
        }
        let ocr_text = precomputed.or_else(|| {
            ocr_handle?
                .join()
                .ok()?
                .ok()
                .map(trim_owned)
                .filter(|s| !s.is_empty())
        });
        finish_vision(input.action, label, result, ocr_text)
    }

    pub fn ask_streaming(
        &self,
        req: AskRequest,
        on_delta: DeltaCallback,
        cancel: Option<&CancelToken>,
    ) -> Result<(String, StreamStats), SnipError> {
        let started = Instant::now();
        let model = self.config.effective_model();
        let body = match self.config.provider {
            AiProviderKind::Gemini => build_gemini_ask_body(model, &req),
            AiProviderKind::OpenAi => build_openai_ask_body(self.gateway, model, &req, true),
        };
        let result = self.send_json_stream(JsonStreamSpec {
            body,
            started,
            on_delta: Some(&on_delta),
            cancel,
        });
        log_request(
            format_args!(
                "action=QuickAsk provider={} turns={}",
                self.label(),
                req.turns.len()
            ),
            started,
            &result,
        );
        result
            .map(|(content, _, stats)| (trim_owned(content), stats))
            .map_err(SnipError::ProviderFailed)
    }
}

fn log_request(context: std::fmt::Arguments<'_>, started: Instant, result: &StreamResult) {
    let total_ms = started.elapsed().as_millis();
    match result {
        Ok((_, headers_ms, stats)) => log::info!(
            "[AI] {context} headers={headers_ms}ms ttft={}ms total={total_ms}ms sse={} chunks={} chars={} reasoning_chunks={} reasoning_chars={}",
            stats.ttft_ms.unwrap_or(total_ms),
            stats.is_sse,
            stats.content_chunks,
            stats.content_chars,
            stats.reasoning_chunks,
            stats.reasoning_chars,
        ),
        Err(err) => log::warn!("[AI] {context} failed after {total_ms}ms: {err}"),
    }
}

fn finish_vision(
    action: SnipAction,
    provider_label: String,
    ai_res: StreamResult,
    ocr_text: Option<String>,
) -> Result<SnipOutput, SnipError> {
    match ai_res {
        Ok((content, _, _)) => {
            let cleaned = if action == SnipAction::Ocr {
                strip_outer_code_fence(&content)
            } else {
                trim_owned(content)
            };
            if cleaned.trim().eq_ignore_ascii_case("NO_TEXT_DETECTED") {
                if action != SnipAction::Ocr
                    && let Some(raw_ocr) = ocr_text
                {
                    return Ok(SnipOutput {
                        primary_text: String::new(),
                        original_text: Some(raw_ocr),
                        detected_language: None,
                        provider_label,
                        warning: Some(
                            "Vision model detected no text. Showing local OCR text below."
                                .to_string(),
                        ),
                        is_markdown: false,
                    });
                }
                return Err(SnipError::NoTextDetected);
            }
            Ok(SnipOutput {
                primary_text: cleaned,
                original_text: ocr_text,
                detected_language: None,
                provider_label,
                warning: None,
                is_markdown: action == SnipAction::ExplainCode,
            })
        }
        Err(err) => {
            if let Some(raw_ocr) = ocr_text {
                Ok(SnipOutput {
                    primary_text: String::new(),
                    original_text: Some(raw_ocr),
                    detected_language: None,
                    provider_label,
                    warning: Some(format!("{err}. Showing local OCR text below.")),
                    is_markdown: false,
                })
            } else {
                Err(SnipError::ProviderFailed(err))
            }
        }
    }
}

fn trim_owned(mut text: String) -> String {
    text.truncate(text.trim_end().len());
    let leading = text.len() - text.trim_start().len();
    if leading > 0 {
        text.drain(..leading);
    }
    text
}

impl SnipProvider for ByokAiProvider {
    fn name(&self) -> &'static str {
        match self.config.provider {
            AiProviderKind::Gemini => "Gemini Vision",
            AiProviderKind::OpenAi => "OpenAI Vision",
        }
    }

    fn process(
        &self,
        input: SnipInput,
        cancel: Option<&CancelToken>,
    ) -> Result<SnipOutput, SnipError> {
        self.run_request(input, None, cancel)
    }

    fn process_streaming(
        &self,
        input: SnipInput,
        on_delta: DeltaCallback,
        cancel: Option<&CancelToken>,
    ) -> Result<SnipOutput, SnipError> {
        self.run_request(input, Some(on_delta), cancel)
    }
}

pub fn parse_gemini_response(raw: &str) -> Result<String, String> {
    let root: Value = serde_json::from_str(raw).map_err(|e| format!("invalid Gemini JSON: {e}"))?;

    let parts = root
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .ok_or_else(|| "Gemini response contained no candidate text parts".to_string())?;

    let mut out = String::new();
    for part in parts {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
        }
    }

    let trimmed = trim_owned(out);
    if trimmed.is_empty() {
        return Err("Gemini returned an empty response".to_string());
    }
    Ok(trimmed)
}

pub fn parse_openai_response(raw: &str) -> Result<String, String> {
    let mut root: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid OpenAI JSON: {e}"))?;

    let content = root
        .pointer_mut("/choices/0/message/content")
        .ok_or_else(|| "OpenAI response contained no choice message content".to_string())?;

    let text = match content {
        Value::String(s) => std::mem::take(s),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return Err("unexpected OpenAI message content type".to_string()),
    };

    let trimmed = trim_owned(text);
    if trimmed.is_empty() {
        return Err("OpenAI returned an empty response".to_string());
    }
    Ok(trimmed)
}

pub fn extract_api_error_from_value(root: &Value) -> Option<String> {
    root.get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn extract_api_error(raw: &str) -> Option<String> {
    let root: Value = serde_json::from_str(raw).ok()?;
    extract_api_error_from_value(&root)
}

fn build_openai_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

pub fn default_ask_system_prompt(target_language: &str) -> String {
    format!(
        "You are Reticle, a fast, concise technical assistant. Answer in `{target_language}` using GitHub-flavored Markdown.\n\
         Lead with the direct answer. Use short bullets, inline `code`, and fenced code blocks when helpful. \
         Avoid filler, preambles, or repeating the user's question."
    )
}

/// Strips an accidental outer Markdown code fence (` ```lang\n...\n``` `) if an LLM
/// wraps verbatim Vision OCR output despite instructions.
pub fn strip_outer_code_fence(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed.to_string();
    };
    let Some(first_nl) = rest.find('\n') else {
        return trimmed.to_string();
    };
    let after_open = &rest[first_nl + 1..];
    if let Some(body) = after_open.strip_suffix("```") {
        body.trim_end_matches(['\r', '\n']).to_string()
    } else {
        // Streaming partial fence before closing ``` arrives
        after_open.to_string()
    }
}

#[cfg(test)]
mod tests;
