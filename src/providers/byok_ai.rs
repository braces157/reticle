use crate::config::{AiProviderConfig, AiProviderKind};
use crate::http::{CancelToken, HttpClient, HttpRequest};
use crate::ocr;
use crate::providers::stream::{SseProviderKind, SseStreamConsumer, StreamStats};
use crate::providers::{
    AskAttachment, AskRequest, AskRole, DeltaCallback, SnipAction, SnipError, SnipInput,
    SnipOutput, SnipProvider,
};
use base64::Engine;
use serde_json::{json, Value};
use std::time::Instant;

const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
const GEMINI_API_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";

pub struct ByokAiProvider {
    http: HttpClient,
    config: AiProviderConfig,
}

impl ByokAiProvider {
    pub fn new(http: HttpClient, config: AiProviderConfig) -> Self {
        Self { http, config }
    }

    fn openai_base_url(&self) -> &str {
        self.config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_OPENAI_BASE_URL)
    }

    pub fn label(&self) -> String {
        match self.config.provider {
            AiProviderKind::Gemini => format!("Gemini ({})", self.config.effective_model()),
            AiProviderKind::OpenAi => {
                let vendor = if is_openrouter_base_url(self.openai_base_url()) {
                    "OpenRouter"
                } else {
                    "OpenAI"
                };
                format!("{vendor} ({})", self.config.effective_model())
            }
        }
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

    #[allow(clippy::too_many_arguments)]
    fn send_json_stream(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &Value,
        vendor: &str,
        kind: SseProviderKind,
        started: Instant,
        on_delta: Option<&DeltaCallback>,
        cancel: Option<&CancelToken>,
    ) -> Result<(String, u128, StreamStats), String> {
        let payload = serde_json::to_vec(body).map_err(|e| format!("JSON encode error: {e}"))?;
        let mut all_headers: Vec<(&str, &str)> = Vec::with_capacity(headers.len() + 1);
        all_headers.push(("Content-Type", "application/json"));
        all_headers.extend_from_slice(headers);

        if let Some(cb) = on_delta {
            let (status, _, (headers_ms, consumer, err_buf)) = self.http.send_stream_with_head(
                HttpRequest {
                    method: "POST",
                    url,
                    headers: &all_headers,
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
                let detail = extract_api_error(&text).unwrap_or_else(|| format!("HTTP {status}"));
                return Err(format!("{vendor} API error ({status}): {detail}"));
            }
            let (content, stats) = consumer
                .ok_or_else(|| format!("{vendor} stream failed to initialize ({status})"))?
                .finish()?;
            Ok((content, headers_ms, stats))
        } else {
            let (status, text) = self.http.post_bytes(url, &all_headers, &payload, cancel)?;
            let headers_ms = started.elapsed().as_millis();
            if !(200..300).contains(&status) {
                let detail = extract_api_error(&text).unwrap_or_else(|| format!("HTTP {status}"));
                return Err(format!("{vendor} API error ({status}): {detail}"));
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

    #[allow(clippy::too_many_arguments)]
    fn call_gemini_stream(
        &self,
        action: SnipAction,
        image_b64: &str,
        image_mime: &str,
        prompt: &str,
        started: Instant,
        on_delta: Option<&DeltaCallback>,
        cancel: Option<&CancelToken>,
    ) -> Result<(String, u128, StreamStats), String> {
        let model = self.config.effective_model();
        let streaming = on_delta.is_some();
        let url = if streaming {
            format!("{GEMINI_API_BASE_URL}/{model}:streamGenerateContent?alt=sse")
        } else {
            format!("{GEMINI_API_BASE_URL}/{model}:generateContent")
        };
        let body = build_gemini_request_body(model, action, prompt, image_b64, image_mime);
        self.send_json_stream(
            &url,
            &[("x-goog-api-key", self.config.api_key.trim())],
            &body,
            "Gemini",
            SseProviderKind::Gemini,
            started,
            on_delta,
            cancel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn call_openai_stream(
        &self,
        action: SnipAction,
        image_b64: &str,
        image_mime: &str,
        prompt: &str,
        started: Instant,
        on_delta: Option<&DeltaCallback>,
        cancel: Option<&CancelToken>,
    ) -> Result<(String, u128, StreamStats), String> {
        let base = self.openai_base_url();
        let is_openrouter = is_openrouter_base_url(base);
        let url = build_openai_completions_url(base);
        let streaming = on_delta.is_some();
        let body = build_openai_request_body(
            base,
            self.config.effective_model(),
            action,
            prompt,
            image_b64,
            image_mime,
            streaming,
        );
        let auth = format!("Bearer {}", self.config.api_key.trim());
        let mut headers = vec![("Authorization", auth.as_str())];
        if is_openrouter {
            headers.push(("HTTP-Referer", "https://github.com/braces157/reticle"));
            headers.push(("X-Title", "Reticle"));
        }
        let vendor = if is_openrouter { "OpenRouter" } else { "OpenAI" };
        self.send_json_stream(
            &url,
            &headers,
            &body,
            vendor,
            SseProviderKind::OpenAi,
            started,
            on_delta,
            cancel,
        )
    }

    fn run_request(
        &self,
        input: SnipInput,
        on_delta: Option<DeltaCallback>,
        cancel: Option<&CancelToken>,
    ) -> Result<SnipOutput, SnipError> {
        let started = Instant::now();
        let jpeg_bytes_len = input.image_bytes.len();
        let dims_label = input
            .image_dims
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_else(|| "unknown".to_string());
        let prompt = input
            .custom_prompt
            .clone()
            .unwrap_or_else(|| Self::build_prompt(input.action, &input.target_language));

        let precomputed_ocr = input
            .precomputed_ocr
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let ocr_handle = if precomputed_ocr.is_none() && input.image_mime == "image/png" {
            let ocr_png = input.image_bytes.clone();
            Some(std::thread::spawn(move || ocr::extract_text_from_png(&ocr_png)))
        } else {
            None
        };

        let image_b64 = if let Some(cached) = input.image_b64 {
            cached
        } else {
            std::sync::Arc::new(base64::engine::general_purpose::STANDARD.encode(&input.image_bytes))
        };
        let b64_len = image_b64.len();

        let ai_res = match self.config.provider {
            AiProviderKind::Gemini => self.call_gemini_stream(
                input.action,
                &image_b64,
                input.image_mime,
                &prompt,
                started,
                on_delta.as_ref(),
                cancel,
            ),
            AiProviderKind::OpenAi => self.call_openai_stream(
                input.action,
                &image_b64,
                input.image_mime,
                &prompt,
                started,
                on_delta.as_ref(),
                cancel,
            ),
        };

        let total_ms = started.elapsed().as_millis();
        match &ai_res {
            Ok((_, headers_ms, stats)) => {
                log::info!(
                    "[AI] action={:?} provider={} dims={} img={}KB b64={}KB headers={}ms ttft={}ms total={}ms sse={} chunks={} chars={} reasoning_chunks={} reasoning_chars={}",
                    input.action,
                    self.label(),
                    dims_label,
                    jpeg_bytes_len / 1024,
                    b64_len / 1024,
                    headers_ms,
                    stats.ttft_ms.unwrap_or(total_ms),
                    total_ms,
                    stats.is_sse,
                    stats.content_chunks,
                    stats.content_chars,
                    stats.reasoning_chunks,
                    stats.reasoning_chars,
                );
                if stats.reasoning_chunks > 0 {
                    log::warn!(
                        "[AI] model emitted {} hidden reasoning chunks ({} chars) before/during visible output; gateway may have ignored thinking-disable parameters",
                        stats.reasoning_chunks,
                        stats.reasoning_chars,
                    );
                }
            }
            Err(err) => {
                log::warn!(
                    "[AI] action={:?} provider={} dims={} img={}KB failed after {}ms: {err}",
                    input.action,
                    self.label(),
                    dims_label,
                    jpeg_bytes_len / 1024,
                    total_ms,
                );
            }
        }

        let ocr_text = if precomputed_ocr.is_some() {
            precomputed_ocr
        } else if let Some(handle) = ocr_handle {
            handle
                .join()
                .ok()
                .and_then(Result::ok)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        match ai_res {
            Ok((content, _, _)) => {
                let cleaned = if input.action == SnipAction::Ocr {
                    strip_outer_code_fence(&content)
                } else {
                    content.trim().to_string()
                };
                if cleaned.eq_ignore_ascii_case("NO_TEXT_DETECTED") && ocr_text.is_none() {
                    return Err(SnipError::NoTextDetected);
                }
                Ok(SnipOutput {
                    primary_text: cleaned,
                    original_text: ocr_text,
                    detected_language: None,
                    provider_label: self.label(),
                    warning: None,
                    is_markdown: input.action == SnipAction::ExplainCode,
                })
            }
            Err(err) => {
                if let Some(raw_ocr) = ocr_text {
                    Ok(SnipOutput {
                        primary_text: String::new(),
                        original_text: Some(raw_ocr),
                        detected_language: None,
                        provider_label: self.label(),
                        warning: Some(format!("{err}. Showing local OCR text below.")),
                        is_markdown: false,
                    })
                } else {
                    Err(SnipError::ProviderFailed(err))
                }
            }
        }
    }

    pub fn ask_streaming(
        &self,
        req: AskRequest,
        on_delta: DeltaCallback,
        cancel: Option<&CancelToken>,
    ) -> Result<(String, StreamStats), SnipError> {
        let started = Instant::now();
        let turn_count = req.turns.len();
        let res = match self.config.provider {
            AiProviderKind::Gemini => {
                let model = self.config.effective_model();
                let url = format!("{GEMINI_API_BASE_URL}/{model}:streamGenerateContent?alt=sse");
                let body = build_gemini_ask_body(model, &req);
                self.send_json_stream(
                    &url,
                    &[("x-goog-api-key", self.config.api_key.trim())],
                    &body,
                    "Gemini",
                    SseProviderKind::Gemini,
                    started,
                    Some(&on_delta),
                    cancel,
                )
            }
            AiProviderKind::OpenAi => {
                let base = self.openai_base_url();
                let is_openrouter = is_openrouter_base_url(base);
                let url = build_openai_completions_url(base);
                let body = build_openai_ask_body(base, self.config.effective_model(), &req, true);
                let auth = format!("Bearer {}", self.config.api_key.trim());
                let mut headers = vec![("Authorization", auth.as_str())];
                if is_openrouter {
                    headers.push(("HTTP-Referer", "https://github.com/braces157/reticle"));
                    headers.push(("X-Title", "Reticle"));
                }
                let vendor = if is_openrouter { "OpenRouter" } else { "OpenAI" };
                self.send_json_stream(
                    &url,
                    &headers,
                    &body,
                    vendor,
                    SseProviderKind::OpenAi,
                    started,
                    Some(&on_delta),
                    cancel,
                )
            }
        };

        let total_ms = started.elapsed().as_millis();
        match res {
            Ok((content, headers_ms, stats)) => {
                log::info!(
                    "[AI] action=QuickAsk provider={} turns={} headers={}ms ttft={}ms total={}ms sse={} chunks={} chars={} reasoning_chunks={} reasoning_chars={}",
                    self.label(),
                    turn_count,
                    headers_ms,
                    stats.ttft_ms.unwrap_or(total_ms),
                    total_ms,
                    stats.is_sse,
                    stats.content_chunks,
                    stats.content_chars,
                    stats.reasoning_chunks,
                    stats.reasoning_chars,
                );
                Ok((content.trim().to_string(), stats))
            }
            Err(err) => {
                log::warn!(
                    "[AI] action=QuickAsk provider={} turns={} failed after {}ms: {err}",
                    self.label(),
                    turn_count,
                    total_ms,
                );
                Err(SnipError::ProviderFailed(err))
            }
        }
    }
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
    let root: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid Gemini JSON: {e}"))?;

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

    let trimmed = out.trim();
    if trimmed.is_empty() {
        return Err("Gemini returned an empty response".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn parse_openai_response(raw: &str) -> Result<String, String> {
    let root: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid OpenAI JSON: {e}"))?;

    let content = root
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .ok_or_else(|| "OpenAI response contained no choice message content".to_string())?;

    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return Err("unexpected OpenAI message content type".to_string()),
    };

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("OpenAI returned an empty response".to_string());
    }
    Ok(trimmed.to_string())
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

fn base_url_host(base_url: &str) -> String {
    let lowered = base_url.trim().to_ascii_lowercase();
    let after_scheme = lowered
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(lowered.as_str());
    after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_string()
}

fn is_openrouter_base_url(base_url: &str) -> bool {
    let host = base_url_host(base_url);
    host == "openrouter.ai" || host.ends_with(".openrouter.ai")
}

fn is_official_openai_base_url(base_url: &str) -> bool {
    let host = base_url_host(base_url);
    host == "openai.com" || host.ends_with(".openai.com")
}

fn action_max_tokens(action: SnipAction) -> u32 {
    match action {
        SnipAction::ExplainCode => 768,
        SnipAction::Translate => 2048,
        SnipAction::Ocr => 4096,
    }
}

fn action_temperature(action: SnipAction) -> f32 {
    match action {
        SnipAction::Ocr => 0.0,
        SnipAction::Translate => 0.1,
        SnipAction::ExplainCode => 0.2,
    }
}

fn build_gemini_request_body(
    model: &str,
    action: SnipAction,
    prompt: &str,
    image_b64: &str,
    image_mime: &str,
) -> Value {
    let model_lower = model.trim().to_ascii_lowercase();
    let mut gen_cfg = json!({
        "temperature": action_temperature(action),
        "maxOutputTokens": action_max_tokens(action),
    });
    if let Some(obj) = gen_cfg.as_object_mut() {
        if model_lower.contains("2.5-flash") {
            obj.insert("thinkingConfig".to_string(), json!({ "thinkingBudget": 0 }));
        } else if model_lower.contains("2.5-pro") {
            obj.insert("thinkingConfig".to_string(), json!({ "thinkingBudget": 128 }));
        }
    }
    json!({
        "contents": [{
            "parts": [
                { "text": prompt },
                {
                    "inline_data": {
                        "mime_type": image_mime,
                        "data": image_b64
                    }
                }
            ]
        }],
        "generationConfig": gen_cfg
    })
}

fn build_openai_request_body(
    base_url: &str,
    model: &str,
    action: SnipAction,
    prompt: &str,
    image_b64: &str,
    image_mime: &str,
    stream: bool,
) -> Value {
    let data_uri = format!("data:{image_mime};base64,{image_b64}");
    let is_custom_gateway =
        !is_openrouter_base_url(base_url) && !is_official_openai_base_url(base_url);
    // Hybrid reasoning models behind custom gateways (e.g. Hunyuan Hy4 / Qwen3 on Magpie)
    // often ignore JSON `enable_thinking` on vision requests, but honor the `/no_think` tag.
    let prompt_text = if is_custom_gateway {
        format!("{prompt}\n/no_think")
    } else {
        prompt.to_string()
    };
    let mut body = json!({
        "model": model,
        "stream": stream,
        "temperature": action_temperature(action),
        "max_tokens": action_max_tokens(action),
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": prompt_text },
                {
                    "type": "image_url",
                    "image_url": { "url": data_uri }
                }
            ]
        }]
    });

    if let Some(obj) = body.as_object_mut() {
        if is_openrouter_base_url(base_url) {
            obj.insert("reasoning".to_string(), json!({ "enabled": false }));
        } else if is_custom_gateway {
            obj.insert("enable_thinking".to_string(), Value::Bool(false));
        }
    }

    body
}

pub fn default_ask_system_prompt(target_language: &str) -> String {
    format!(
        "You are Reticle, a fast, concise technical assistant. Answer in `{target_language}` using GitHub-flavored Markdown.\n\
         Lead with the direct answer. Use short bullets, inline `code`, and fenced code blocks when helpful. \
         Avoid filler, preambles, or repeating the user's question."
    )
}

fn format_turn_text(text: &str, attachment: Option<&AskAttachment>) -> String {
    match attachment {
        Some(AskAttachment::Text { content, label }) => {
            format!("<attached_context label=\"{label}\">\n{content}\n</attached_context>\n\n{text}")
        }
        _ => text.to_string(),
    }
}

pub fn build_gemini_ask_body(model: &str, req: &AskRequest) -> Value {
    let model_lower = model.trim().to_ascii_lowercase();
    let mut gen_cfg = json!({
        "temperature": req.temperature,
        "maxOutputTokens": req.max_tokens,
    });
    if let Some(obj) = gen_cfg.as_object_mut() {
        if model_lower.contains("2.5-flash") {
            obj.insert("thinkingConfig".to_string(), json!({ "thinkingBudget": 0 }));
        } else if model_lower.contains("2.5-pro") {
            obj.insert("thinkingConfig".to_string(), json!({ "thinkingBudget": 128 }));
        }
    }

    let contents: Vec<Value> = req
        .turns
        .iter()
        .map(|turn| {
            let role = match turn.role {
                AskRole::User => "user",
                AskRole::Assistant => "model",
            };
            let text = format_turn_text(&turn.text, turn.attachment.as_ref());
            let mut parts = vec![json!({ "text": text })];
            if let Some(AskAttachment::Image { b64, mime, .. }) = &turn.attachment {
                parts.push(json!({
                    "inline_data": {
                        "mime_type": mime,
                        "data": b64.as_str()
                    }
                }));
            }
            json!({
                "role": role,
                "parts": parts,
            })
        })
        .collect();

    let mut body = json!({
        "contents": contents,
        "generationConfig": gen_cfg,
    });
    if !req.system_prompt.trim().is_empty()
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert(
            "systemInstruction".to_string(),
            json!({
                "parts": [{ "text": req.system_prompt }]
            }),
        );
    }
    body
}

pub fn build_openai_ask_body(
    base_url: &str,
    model: &str,
    req: &AskRequest,
    stream: bool,
) -> Value {
    let is_custom_gateway =
        !is_openrouter_base_url(base_url) && !is_official_openai_base_url(base_url);
    let last_user_idx = req
        .turns
        .iter()
        .rposition(|t| t.role == AskRole::User);

    let mut messages = Vec::with_capacity(req.turns.len() + 1);
    if !req.system_prompt.trim().is_empty() {
        messages.push(json!({
            "role": "system",
            "content": req.system_prompt,
        }));
    }

    for (idx, turn) in req.turns.iter().enumerate() {
        let role = match turn.role {
            AskRole::User => "user",
            AskRole::Assistant => "assistant",
        };
        let mut text = format_turn_text(&turn.text, turn.attachment.as_ref());
        if is_custom_gateway && Some(idx) == last_user_idx {
            text.push_str("\n/no_think");
        }
        let content = match &turn.attachment {
            Some(AskAttachment::Image { b64, mime, .. }) => {
                let data_uri = format!("data:{mime};base64,{b64}");
                json!([
                    { "type": "text", "text": text },
                    { "type": "image_url", "image_url": { "url": data_uri } }
                ])
            }
            _ => Value::String(text),
        };
        messages.push(json!({
            "role": role,
            "content": content,
        }));
    }

    let mut body = json!({
        "model": model,
        "stream": stream,
        "temperature": req.temperature,
        "max_tokens": req.max_tokens,
        "messages": messages,
    });
    if let Some(obj) = body.as_object_mut() {
        if is_openrouter_base_url(base_url) {
            obj.insert("reasoning".to_string(), json!({ "enabled": false }));
        } else if is_custom_gateway {
            obj.insert("enable_thinking".to_string(), Value::Bool(false));
        }
    }
    body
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
mod tests {
    use super::*;

    #[test]
    fn parses_gemini_candidates_text() {
        let raw = r####"{
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "hidden chain of thought", "thought": true },
                        { "text": "### Summary\nThis function sorts numbers." },
                        { "text": "```rust\nfn main() {}\n```" }
                    ]
                }
            }]
        }"####;
        let parsed = parse_gemini_response(raw).expect("parse gemini");
        assert!(!parsed.contains("hidden chain of thought"));
        assert!(parsed.contains("This function sorts numbers."));
        assert!(parsed.contains("```rust"));
    }

    #[test]
    fn parses_openai_string_and_array_content() {
        let raw_str = r#"{
            "choices": [{
                "message": { "role": "assistant", "content": "Translated text" }
            }]
        }"#;
        assert_eq!(parse_openai_response(raw_str).expect("str"), "Translated text");

        let raw_arr = r#"{
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": [
                        { "type": "text", "text": "Line 1" },
                        { "type": "text", "text": "Line 2" }
                    ]
                }
            }]
        }"#;
        assert_eq!(parse_openai_response(raw_arr).expect("arr"), "Line 1\nLine 2");
    }

    #[test]
    fn extracts_provider_error_messages() {
        let gemini_err = r#"{ "error": { "code": 400, "message": "API key not valid." } }"#;
        assert_eq!(
            extract_api_error(gemini_err).as_deref(),
            Some("API key not valid.")
        );
        let openai_err = r#"{ "error": { "message": "Incorrect API key provided" } }"#;
        assert_eq!(
            extract_api_error(openai_err).as_deref(),
            Some("Incorrect API key provided")
        );
    }

    #[test]
    fn disables_reasoning_for_openrouter_and_thinking_for_custom_gateways() {
        let openrouter_body = build_openai_request_body(
            "https://openrouter.ai/api/v1",
            "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free",
            SnipAction::Translate,
            "Translate this",
            "AAAA",
            "image/jpeg",
            true,
        );
        assert_eq!(openrouter_body["reasoning"]["enabled"], Value::Bool(false));
        assert!(openrouter_body.get("enable_thinking").is_none());
        assert_eq!(openrouter_body["stream"], Value::Bool(true));
        assert_eq!(openrouter_body["max_tokens"], json!(2048));
        assert!(openrouter_body["messages"][0]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));

        let openai_body = build_openai_request_body(
            DEFAULT_OPENAI_BASE_URL,
            "gpt-4o-mini",
            SnipAction::ExplainCode,
            "Translate this",
            "AAAA",
            "image/png",
            false,
        );
        assert!(openai_body.get("reasoning").is_none());
        assert!(openai_body.get("enable_thinking").is_none());
        assert_eq!(openai_body["stream"], Value::Bool(false));
        assert_eq!(openai_body["max_tokens"], json!(768));

        let custom_body = build_openai_request_body(
            "http://127.0.0.1:3425/v1",
            "workbuddy-ai/hy4flash-free",
            SnipAction::Ocr,
            "Translate this",
            "AAAA",
            "image/png",
            true,
        );
        assert!(custom_body.get("reasoning").is_none());
        assert_eq!(custom_body["enable_thinking"], Value::Bool(false));
        assert_eq!(custom_body["max_tokens"], json!(4096));
        assert_eq!(
            custom_body["messages"][0]["content"][0]["text"],
            Value::String("Translate this\n/no_think".to_string())
        );
        assert_eq!(
            openai_body["messages"][0]["content"][0]["text"],
            Value::String("Translate this".to_string())
        );

        let gemini_flash = build_gemini_request_body(
            "gemini-2.5-flash",
            SnipAction::ExplainCode,
            "Explain",
            "AAAA",
            "image/jpeg",
        );
        assert_eq!(
            gemini_flash["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            json!(0)
        );
        assert_eq!(gemini_flash["generationConfig"]["maxOutputTokens"], json!(768));

        let gemini_20 = build_gemini_request_body(
            "gemini-2.0-flash",
            SnipAction::Translate,
            "Translate",
            "AAAA",
            "image/jpeg",
        );
        assert!(gemini_20["generationConfig"].get("thinkingConfig").is_none());

        assert!(!is_openrouter_base_url("https://example.com/openrouter.ai/v1"));
        assert!(is_openrouter_base_url("https://api.openrouter.ai/v1"));
        assert!(is_official_openai_base_url("https://api.openai.com/v1"));
        assert!(!is_official_openai_base_url("http://127.0.0.1:3425/v1"));
        assert_eq!(
            build_openai_completions_url("https://openrouter.ai/api/v1/"),
            "https://openrouter.ai/api/v1/chat/completions"
        );
        assert_eq!(
            build_openai_completions_url("https://openrouter.ai/api/v1/chat/completions"),
            "https://openrouter.ai/api/v1/chat/completions"
        );
    }

    #[test]
    fn strip_outer_code_fence_removes_markdown_wrapper_preserving_indent() {
        let wrapped = "```rust\n    pub fn demo() {\n        println!(\"ok\");\n    }\n```";
        assert_eq!(
            strip_outer_code_fence(wrapped),
            "    pub fn demo() {\n        println!(\"ok\");\n    }"
        );
        assert_eq!(strip_outer_code_fence("plain text"), "plain text");
    }

    #[test]
    fn ask_payloads_handle_text_only_multi_turn_and_image_attachments() {
        use crate::providers::AskTurn;
        use std::sync::Arc;

        let single = AskRequest {
            system_prompt: "Be concise.".to_string(),
            turns: vec![AskTurn {
                role: AskRole::User,
                text: "explain what test() does".to_string(),
                attachment: None,
            }],
            max_tokens: 1024,
            temperature: 0.3,
        };

        let gemini_single = build_gemini_ask_body("gemini-2.5-flash", &single);
        assert_eq!(
            gemini_single["systemInstruction"]["parts"][0]["text"],
            json!("Be concise.")
        );
        assert_eq!(gemini_single["contents"][0]["role"], json!("user"));
        assert_eq!(gemini_single["contents"][0]["parts"].as_array().unwrap().len(), 1);
        assert!(!gemini_single.to_string().contains("inline_data"));
        assert_eq!(
            gemini_single["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            json!(0)
        );

        let openai_single =
            build_openai_ask_body(DEFAULT_OPENAI_BASE_URL, "gpt-4o-mini", &single, true);
        assert_eq!(openai_single["messages"][0]["role"], json!("system"));
        assert_eq!(openai_single["messages"][1]["role"], json!("user"));
        assert_eq!(
            openai_single["messages"][1]["content"],
            json!("explain what test() does")
        );
        assert!(!openai_single.to_string().contains("image_url"));

        let multi = AskRequest {
            system_prompt: "Be concise.".to_string(),
            turns: vec![
                AskTurn {
                    role: AskRole::User,
                    text: "What does this snippet do?".to_string(),
                    attachment: Some(AskAttachment::Text {
                        content: "fn test() -> i32 { 42 }".to_string(),
                        label: "Clipboard text".to_string(),
                    }),
                },
                AskTurn {
                    role: AskRole::Assistant,
                    text: "It returns `42`.".to_string(),
                    attachment: None,
                },
                AskTurn {
                    role: AskRole::User,
                    text: "Now inspect this screenshot.".to_string(),
                    attachment: Some(AskAttachment::Image {
                        b64: Arc::new("AAAA".to_string()),
                        mime: "image/jpeg",
                        label: "Snip (200×100)".to_string(),
                    }),
                },
            ],
            max_tokens: 1536,
            temperature: 0.2,
        };

        let gemini_multi = build_gemini_ask_body("gemini-2.5-pro", &multi);
        assert_eq!(gemini_multi["contents"][0]["role"], json!("user"));
        assert_eq!(gemini_multi["contents"][1]["role"], json!("model"));
        assert_eq!(gemini_multi["contents"][2]["role"], json!("user"));
        assert!(gemini_multi["contents"][0]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("<attached_context label=\"Clipboard text\">"));
        assert_eq!(gemini_multi["contents"][0]["parts"].as_array().unwrap().len(), 1);
        assert_eq!(gemini_multi["contents"][1]["parts"].as_array().unwrap().len(), 1);
        assert_eq!(gemini_multi["contents"][2]["parts"].as_array().unwrap().len(), 2);
        assert_eq!(
            gemini_multi["contents"][2]["parts"][1]["inline_data"]["data"],
            json!("AAAA")
        );

        let openrouter_multi = build_openai_ask_body(
            "https://openrouter.ai/api/v1",
            "openai/gpt-4o-mini",
            &multi,
            true,
        );
        assert_eq!(openrouter_multi["reasoning"]["enabled"], json!(false));
        assert_eq!(openrouter_multi["messages"][1]["role"], json!("user"));
        assert!(openrouter_multi["messages"][1]["content"].is_string());
        assert_eq!(openrouter_multi["messages"][2]["role"], json!("assistant"));
        assert!(openrouter_multi["messages"][2]["content"].is_string());
        assert_eq!(openrouter_multi["messages"][3]["role"], json!("user"));
        assert_eq!(
            openrouter_multi["messages"][3]["content"][1]["image_url"]["url"],
            json!("data:image/jpeg;base64,AAAA")
        );

        let custom_multi = build_openai_ask_body(
            "http://127.0.0.1:3425/v1",
            "custom/model",
            &multi,
            true,
        );
        assert_eq!(custom_multi["enable_thinking"], json!(false));
        assert!(custom_multi["messages"][3]["content"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("\n/no_think"));
    }

    #[test]
    fn ask_streaming_receives_deltas_and_abort_cancels_cleanly() {
        use crate::providers::AskTurn;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{mpsc, Arc, Mutex};
        use std::time::Duration;

        // 1) Normal streaming completion
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock sse");
        let addr = listener.local_addr().expect("addr");
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"world!\"}}]}\n\n",
                    "data: [DONE]\n\n"
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let provider = ByokAiProvider::new(
            crate::providers::build_http_client(None),
            AiProviderConfig {
                provider: AiProviderKind::OpenAi,
                api_key: "test-key".to_string(),
                model: "test-model".to_string(),
                base_url: Some(format!("http://{addr}/v1")),
            },
        );
        let req = AskRequest {
            system_prompt: "Be concise.".to_string(),
            turns: vec![AskTurn {
                role: AskRole::User,
                text: "Say hi".to_string(),
                attachment: None,
            }],
            max_tokens: 128,
            temperature: 0.1,
        };
        let chunks = Arc::new(Mutex::new(Vec::<String>::new()));
        let chunks_cb = Arc::clone(&chunks);
        let on_delta: DeltaCallback = Arc::new(move |delta: &str| {
            chunks_cb.lock().unwrap().push(delta.to_string());
        });

        let (text, stats) = provider
            .ask_streaming(req.clone(), on_delta, None)
            .expect("stream succeeds");
        server.join().expect("server thread");
        assert_eq!(text, "Hello world!");
        assert!(stats.is_sse);
        assert_eq!(*chunks.lock().unwrap(), vec!["Hello ", "world!"]);

        // 2) Mid-stream cancellation via CancelToken::abort()
        let hang_listener = TcpListener::bind("127.0.0.1:0").expect("bind slow sse");
        let hang_addr = hang_listener.local_addr().expect("hang addr");
        let (first_chunk_tx, first_chunk_rx) = mpsc::channel::<()>();
        let first_chunk_tx = Arc::new(Mutex::new(Some(first_chunk_tx)));

        let _hang_server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = hang_listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
                let _ = stream.write_all(headers.as_bytes());
                let chunk1 = "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n";
                let framed = format!("{:x}\r\n{}\r\n", chunk1.len(), chunk1);
                let _ = stream.write_all(framed.as_bytes());
                let _ = stream.flush();
                std::thread::sleep(Duration::from_secs(5));
            }
        });

        let slow_provider = ByokAiProvider::new(
            crate::providers::build_http_client(None),
            AiProviderConfig {
                provider: AiProviderKind::OpenAi,
                api_key: "test-key".to_string(),
                model: "test-model".to_string(),
                base_url: Some(format!("http://{hang_addr}/v1")),
            },
        );
        let cancel = CancelToken::new();
        let cancel_bg = cancel.clone();
        let notify_tx = Arc::clone(&first_chunk_tx);
        let handle = std::thread::spawn(move || {
            let cb: DeltaCallback = Arc::new(move |_| {
                if let Some(tx) = notify_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
            });
            slow_provider.ask_streaming(req, cb, Some(&cancel_bg))
        });

        first_chunk_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first chunk arrives promptly");
        let abort_t0 = Instant::now();
        cancel.abort();
        let res = handle.join().expect("thread exits cleanly");
        assert!(abort_t0.elapsed() < Duration::from_secs(1), "abort must resolve immediately");
        assert!(res.is_err());
    }
}
