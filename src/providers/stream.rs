use crate::providers::byok_ai::{
    extract_api_error_from_value, parse_gemini_response, parse_openai_response,
};
use serde_json::Value;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SseProviderKind {
    OpenAi,
    Gemini,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StreamStats {
    pub ttft_ms: Option<u128>,
    pub reasoning_chunks: usize,
    pub reasoning_chars: usize,
    pub content_chunks: usize,
    pub content_chars: usize,
    pub is_sse: bool,
}

#[derive(Debug, Default)]
struct SseDelta {
    content: Option<String>,
    reasoning_chars: usize,
}

/// Incremental SSE line decoder safe across arbitrary chunk boundaries (including split UTF-8).
#[derive(Default)]
pub struct SseLineDecoder {
    buf: Vec<u8>,
}

impl SseLineDecoder {
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut raw: Vec<u8> = self.buf.drain(..=pos).collect();
            if raw.last() == Some(&b'\n') {
                raw.pop();
            }
            if raw.last() == Some(&b'\r') {
                raw.pop();
            }
            lines.push(String::from_utf8_lossy(&raw).into_owned());
        }
        lines
    }

    pub fn finish(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        let mut raw = std::mem::take(&mut self.buf);
        if raw.last() == Some(&b'\r') {
            raw.pop();
        }
        Some(String::from_utf8_lossy(&raw).into_owned())
    }
}

fn extract_value_text_len(val: &Value) -> usize {
    if let Some(s) = val.as_str() {
        return s.chars().count();
    }
    if let Some(parts) = val.as_array() {
        return parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .map(|s| s.chars().count())
            .sum();
    }
    0
}

/// Parses one `data:` payload line from an OpenAI / OpenRouter SSE stream.
/// Returns `Ok(Some(text))` for token deltas, `Ok(None)` for metadata / `[DONE]`,
/// or `Err(msg)` if the stream carries an inline JSON error object.
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_openai_sse_data(data: &str) -> Result<Option<String>, String> {
    parse_openai_sse_chunk(data).map(|d| d.content)
}

fn parse_openai_sse_chunk(data: &str) -> Result<SseDelta, String> {
    let trimmed = data.trim();
    if trimmed.is_empty() || trimmed == "[DONE]" {
        return Ok(SseDelta::default());
    }
    let root: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("invalid OpenAI SSE chunk: {e}"))?;
    if let Some(err) = extract_api_error_from_value(&root) {
        return Err(err);
    }

    let Some(delta) = root
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("delta"))
    else {
        return Ok(SseDelta::default());
    };

    let reasoning_chars = delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .map(extract_value_text_len)
        .unwrap_or(0);

    let content = match delta.get("content") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for part in parts {
                if let Some(t) = part.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
            (!out.is_empty()).then_some(out)
        }
        _ => None,
    };

    Ok(SseDelta {
        content,
        reasoning_chars,
    })
}

/// Parses one `data:` payload line from a Gemini `:streamGenerateContent?alt=sse` stream.
#[cfg(test)]
#[allow(dead_code)]
pub fn parse_gemini_sse_data(data: &str) -> Result<Option<String>, String> {
    parse_gemini_sse_chunk(data).map(|d| d.content)
}

fn parse_gemini_sse_chunk(data: &str) -> Result<SseDelta, String> {
    let trimmed = data.trim();
    if trimmed.is_empty() || trimmed == "[DONE]" {
        return Ok(SseDelta::default());
    }
    let root: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("invalid Gemini SSE chunk: {e}"))?;
    if let Some(err) = extract_api_error_from_value(&root) {
        return Err(err);
    }

    let mut out = String::new();
    let mut reasoning_chars = 0usize;
    if let Some(parts) = root
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|cand| cand.get("content"))
        .and_then(|content| content.get("parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let Some(t) = part.get("text").and_then(Value::as_str) else {
                continue;
            };
            if part.get("thought").and_then(Value::as_bool) == Some(true) {
                reasoning_chars += t.chars().count();
                continue;
            }
            out.push_str(t);
        }
    }
    Ok(SseDelta {
        content: (!out.is_empty()).then_some(out),
        reasoning_chars,
    })
}

/// Incremental SSE/JSON stream consumer for blocking WinHTTP chunk callbacks.
pub struct SseStreamConsumer<'a> {
    kind: SseProviderKind,
    started: Instant,
    on_delta: &'a (dyn Fn(&str) + Send + Sync),
    is_json: bool,
    json_buf: Vec<u8>,
    decoder: SseLineDecoder,
    accumulated: String,
    raw_fallback: String,
    saw_sse_data: bool,
    stats: StreamStats,
}

impl<'a> SseStreamConsumer<'a> {
    pub fn new(
        content_type: &str,
        kind: SseProviderKind,
        started: Instant,
        on_delta: &'a (dyn Fn(&str) + Send + Sync),
    ) -> Self {
        let lower = content_type.to_ascii_lowercase();
        let is_json = lower.contains("application/json") && !lower.contains("text/event-stream");
        Self {
            kind,
            started,
            on_delta,
            is_json,
            json_buf: Vec::new(),
            decoder: SseLineDecoder::default(),
            accumulated: String::new(),
            raw_fallback: String::new(),
            saw_sse_data: false,
            stats: StreamStats::default(),
        }
    }

    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<(), String> {
        if self.is_json {
            self.json_buf.extend_from_slice(chunk);
            return Ok(());
        }
        let mut emit = |piece: &str| (self.on_delta)(piece);
        for line in self.decoder.push_bytes(chunk) {
            process_sse_line(
                &line,
                self.kind,
                self.started,
                &mut emit,
                &mut self.accumulated,
                &mut self.raw_fallback,
                &mut self.saw_sse_data,
                &mut self.stats,
            )?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<(String, StreamStats), String> {
        if self.is_json {
            let text = String::from_utf8_lossy(&self.json_buf);
            let parsed = match self.kind {
                SseProviderKind::OpenAi => parse_openai_response(&text)?,
                SseProviderKind::Gemini => parse_gemini_response(&text)?,
            };
            if !parsed.is_empty() {
                self.stats.ttft_ms = Some(self.started.elapsed().as_millis());
                self.stats.content_chunks = 1;
                self.stats.content_chars = parsed.chars().count();
                (self.on_delta)(&parsed);
            }
            return Ok((parsed, self.stats));
        }

        if let Some(tail) = self.decoder.finish() {
            let mut emit = |piece: &str| (self.on_delta)(piece);
            process_sse_line(
                &tail,
                self.kind,
                self.started,
                &mut emit,
                &mut self.accumulated,
                &mut self.raw_fallback,
                &mut self.saw_sse_data,
                &mut self.stats,
            )?;
        }

        self.stats.is_sse = self.saw_sse_data;
        if !self.accumulated.is_empty() {
            return Ok((self.accumulated, self.stats));
        }

        if !self.saw_sse_data && !self.raw_fallback.trim().is_empty() {
            let parsed = match self.kind {
                SseProviderKind::OpenAi => parse_openai_response(&self.raw_fallback)?,
                SseProviderKind::Gemini => parse_gemini_response(&self.raw_fallback)?,
            };
            if !parsed.is_empty() {
                self.stats.ttft_ms = Some(self.started.elapsed().as_millis());
                self.stats.content_chunks = 1;
                self.stats.content_chars = parsed.chars().count();
                (self.on_delta)(&parsed);
            }
            return Ok((parsed, self.stats));
        }

        Err("AI stream ended without text content".to_string())
    }
}

#[allow(clippy::too_many_arguments)]
fn process_sse_line(
    line: &str,
    kind: SseProviderKind,
    started: Instant,
    on_delta: &mut dyn FnMut(&str),
    accumulated: &mut String,
    raw_fallback: &mut String,
    saw_sse_data: &mut bool,
    stats: &mut StreamStats,
) -> Result<(), String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        // Blank separator or SSE keepalive comment (e.g. `: OPENROUTER PROCESSING`)
        return Ok(());
    }

    if let Some(data) = trimmed.strip_prefix("data:") {
        *saw_sse_data = true;
        let delta = match kind {
            SseProviderKind::OpenAi => parse_openai_sse_chunk(data)?,
            SseProviderKind::Gemini => parse_gemini_sse_chunk(data)?,
        };
        if delta.reasoning_chars > 0 {
            stats.reasoning_chunks += 1;
            stats.reasoning_chars += delta.reasoning_chars;
        }
        if let Some(piece) = delta.content {
            if stats.ttft_ms.is_none() {
                stats.ttft_ms = Some(started.elapsed().as_millis());
            }
            stats.content_chunks += 1;
            stats.content_chars += piece.chars().count();
            accumulated.push_str(&piece);
            on_delta(&piece);
        }
    } else if !*saw_sse_data {
        raw_fallback.push_str(line);
        raw_fallback.push('\n');
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_handles_split_chunks_crlf_and_utf8() {
        let mut dec = SseLineDecoder::default();
        let payload = "data: {\"choices\":[{\"delta\":{\"content\":\"Xin chào\"}}]}\r\n\r\n";
        let bytes = payload.as_bytes();
        let mid = bytes.len() / 2;

        let l1 = dec.push_bytes(&bytes[..mid]);
        let l2 = dec.push_bytes(&bytes[mid..]);
        let all: Vec<String> = l1.into_iter().chain(l2).collect();
        assert_eq!(all.len(), 2);
        let delta = parse_openai_sse_data(all[0].strip_prefix("data:").unwrap())
            .expect("valid sse")
            .expect("has delta");
        assert_eq!(delta, "Xin chào");
    }

    #[test]
    fn openai_sse_ignores_keepalive_comments_and_done_marker() {
        let mut acc = String::new();
        let mut fallback = String::new();
        let mut saw_sse = false;
        let mut stats = StreamStats::default();
        let mut chunks = Vec::new();
        let started = Instant::now();
        let mut push_line = |line: &str| {
            let mut collect = |d: &str| chunks.push(d.to_string());
            process_sse_line(
                line,
                SseProviderKind::OpenAi,
                started,
                &mut collect,
                &mut acc,
                &mut fallback,
                &mut saw_sse,
                &mut stats,
            )
        };

        push_line(": OPENROUTER PROCESSING").unwrap();
        push_line(r#"data: {"choices":[{"delta":{"role":"assistant"}}]}"#).unwrap();
        push_line(r#"data: {"choices":[{"delta":{"reasoning_content":"hidden thought"}}]}"#).unwrap();
        push_line(r#"data: {"choices":[{"delta":{"content":"Hello "}}]}"#).unwrap();
        push_line(r#"data: {"choices":[{"delta":{"content":"world"}}]}"#).unwrap();
        push_line("data: [DONE]").unwrap();

        assert!(saw_sse);
        assert_eq!(acc, "Hello world");
        assert_eq!(chunks, vec!["Hello ", "world"]);
        assert_eq!(stats.reasoning_chunks, 1);
        assert_eq!(stats.reasoning_chars, "hidden thought".chars().count());
        assert_eq!(stats.content_chunks, 2);
        assert!(stats.ttft_ms.is_some());
    }

    #[test]
    fn openai_sse_surfaces_inline_error_object() {
        let err = parse_openai_sse_data(r#"{"error":{"message":"Rate limit exceeded"}}"#)
            .expect_err("must surface inline SSE error");
        assert!(err.contains("Rate limit exceeded"));
    }

    #[test]
    fn gemini_sse_extracts_candidate_parts_and_skips_thoughts() {
        let payload = r#"{"candidates":[{"content":{"parts":[{"text":"internal plan","thought":true},{"text":"Step 1: "},{"text":"parse input"}]}}]}"#;
        let chunk = parse_gemini_sse_chunk(payload).expect("valid gemini sse");
        assert_eq!(chunk.content.as_deref(), Some("Step 1: parse input"));
        assert_eq!(chunk.reasoning_chars, "internal plan".chars().count());
    }
}
