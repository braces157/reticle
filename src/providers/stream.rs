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

#[derive(Default)]
pub struct SseLineDecoder {
    buf: Vec<u8>,
}

impl SseLineDecoder {
    fn push_bytes(
        &mut self,
        chunk: &[u8],
        mut emit: impl FnMut(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        let start = self.buf.len();
        self.buf.extend_from_slice(chunk);
        let mut consumed = 0;
        for (i, &byte) in chunk.iter().enumerate() {
            if byte == b'\n' {
                let end = start + i;
                let line = &self.buf[consumed..end];
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                emit(&String::from_utf8_lossy(line))?;
                consumed = end + 1;
            }
        }
        self.buf.drain(..consumed);
        Ok(())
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

fn parse_openai_sse_chunk(data: &str) -> Result<SseDelta, String> {
    let trimmed = data.trim();
    if trimmed.is_empty() || trimmed == "[DONE]" {
        return Ok(SseDelta::default());
    }
    let mut root: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("invalid OpenAI SSE chunk: {e}"))?;
    if let Some(err) = extract_api_error_from_value(&root) {
        return Err(err);
    }

    let Some(delta) = root
        .get_mut("choices")
        .and_then(Value::as_array_mut)
        .and_then(|arr| arr.first_mut())
        .and_then(|choice| choice.get_mut("delta"))
    else {
        return Ok(SseDelta::default());
    };

    let reasoning_chars = delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .map(extract_value_text_len)
        .unwrap_or(0);

    let content = match delta.get_mut("content") {
        Some(Value::String(s)) if !s.is_empty() => Some(std::mem::take(s)),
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

pub struct SseStreamConsumer<'a> {
    kind: SseProviderKind,
    started: Instant,
    on_delta: &'a (dyn Fn(&str) + Send + Sync),
    is_json: bool,
    json_buf: Vec<u8>,
    decoder: SseLineDecoder,
    accumulated: String,
    raw_fallback: String,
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
            stats: StreamStats::default(),
        }
    }

    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<(), String> {
        if self.is_json {
            self.json_buf.extend_from_slice(chunk);
            return Ok(());
        }
        let mut decoder = std::mem::take(&mut self.decoder);
        let result = decoder.push_bytes(chunk, |line| self.process_line(line));
        self.decoder = decoder;
        result
    }

    fn process_line(&mut self, line: &str) -> Result<(), String> {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            return Ok(());
        }
        let Some(data) = trimmed.strip_prefix("data:") else {
            if !self.stats.is_sse {
                self.raw_fallback.push_str(line);
                self.raw_fallback.push('\n');
            }
            return Ok(());
        };
        self.stats.is_sse = true;
        let delta = match self.kind {
            SseProviderKind::OpenAi => parse_openai_sse_chunk(data)?,
            SseProviderKind::Gemini => parse_gemini_sse_chunk(data)?,
        };
        if delta.reasoning_chars > 0 {
            self.stats.reasoning_chunks += 1;
            self.stats.reasoning_chars += delta.reasoning_chars;
        }
        if let Some(piece) = delta.content {
            self.accumulated.push_str(&piece);
            self.emit(&piece);
        }
        Ok(())
    }

    fn emit(&mut self, piece: &str) {
        self.stats
            .ttft_ms
            .get_or_insert_with(|| self.started.elapsed().as_millis());
        self.stats.content_chunks += 1;
        self.stats.content_chars += piece.chars().count();
        (self.on_delta)(piece);
    }

    pub fn finish(mut self) -> Result<(String, StreamStats), String> {
        if let Some(tail) = self.decoder.finish() {
            self.process_line(&tail)?;
        }
        if !self.accumulated.is_empty() {
            return Ok((self.accumulated, self.stats));
        }
        let text = if self.is_json {
            String::from_utf8_lossy(&self.json_buf)
        } else if !self.stats.is_sse && !self.raw_fallback.trim().is_empty() {
            self.raw_fallback.as_str().into()
        } else if self.stats.reasoning_chunks > 0 {
            return Err(format!(
                "AI model spent all output tokens on hidden reasoning ({} chars) without producing visible text",
                self.stats.reasoning_chars
            ));
        } else {
            return Err("AI stream ended without text content".to_string());
        };
        let parsed = match self.kind {
            SseProviderKind::OpenAi => parse_openai_response(&text)?,
            SseProviderKind::Gemini => parse_gemini_response(&text)?,
        };
        if !parsed.is_empty() {
            self.emit(&parsed);
        }
        Ok((parsed, self.stats))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_handles_split_chunks_crlf_and_utf8() {
        let mut dec = SseLineDecoder::default();
        let payload = "data: {\"choices\":[{\"delta\":{\"content\":\"Xin chào\"}}]}\r\n\r\n";
        let bytes = payload.as_bytes();
        let mid = payload.find('à').unwrap() + 1;

        let mut all = Vec::new();
        for chunk in [&bytes[..mid], &bytes[mid..]] {
            dec.push_bytes(chunk, |line| {
                all.push(line.to_owned());
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(all.len(), 2);
        let delta = parse_openai_sse_chunk(all[0].strip_prefix("data:").unwrap())
            .expect("valid sse")
            .content
            .expect("has delta");
        assert_eq!(delta, "Xin chào");
    }

    #[test]
    fn decoder_handles_large_batches_and_split_codepoints() {
        let mut decoder = SseLineDecoder::default();
        let mut count = 0;
        let batch = format!("\n{}tail\r", "data: ok\r\n\n".repeat(8192));
        for chunk in [
            b"a\r\nb\n\xe2".as_slice(),
            b"\x82",
            b"\xac\r",
            batch.as_bytes(),
        ] {
            decoder
                .push_bytes(chunk, |line| {
                    let expected = match count {
                        0 => "a",
                        1 => "b",
                        2 => "€",
                        n if n % 2 == 1 => "data: ok",
                        _ => "",
                    };
                    assert_eq!(line, expected);
                    count += 1;
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(count, 16387);
        assert_eq!(decoder.finish().as_deref(), Some("tail"));
        assert!(decoder.finish().is_none());
    }

    #[test]
    fn openai_sse_ignores_keepalive_comments_and_done_marker() {
        let chunks = std::sync::Mutex::new(Vec::new());
        let collect = |d: &str| chunks.lock().unwrap().push(d.to_string());
        let mut stream = SseStreamConsumer::new(
            "text/event-stream",
            SseProviderKind::OpenAi,
            Instant::now(),
            &collect,
        );
        let mut push_line = |line: &str| stream.process_line(line);

        push_line(": OPENROUTER PROCESSING").unwrap();
        push_line(r#"data: {"choices":[{"delta":{"role":"assistant"}}]}"#).unwrap();
        push_line(r#"data: {"choices":[{"delta":{"reasoning_content":"hidden thought"}}]}"#)
            .unwrap();
        push_line(r#"data: {"choices":[{"delta":{"content":"Hello "}}]}"#).unwrap();
        push_line(r#"data: {"choices":[{"delta":{"content":"world"}}]}"#).unwrap();
        push_line("data: [DONE]").unwrap();

        let (acc, stats) = stream.finish().unwrap();
        assert!(stats.is_sse);
        assert_eq!(acc, "Hello world");
        assert_eq!(chunks.into_inner().unwrap(), vec!["Hello ", "world"]);
        assert_eq!(stats.reasoning_chunks, 1);
        assert_eq!(stats.reasoning_chars, "hidden thought".chars().count());
        assert_eq!(stats.content_chunks, 2);
        assert!(stats.ttft_ms.is_some());
    }

    #[test]
    fn json_and_unlabelled_fallback_emit_one_complete_delta() {
        for content_type in ["application/json; charset=utf-8", ""] {
            let pieces = std::sync::Mutex::new(Vec::new());
            let collect = |s: &str| pieces.lock().unwrap().push(s.to_owned());
            let mut stream = SseStreamConsumer::new(
                content_type,
                SseProviderKind::OpenAi,
                Instant::now(),
                &collect,
            );
            let body = r#"{"choices":[{"message":{"content":"Xin chào"}}]}"#;
            for byte in body.as_bytes().chunks(1) {
                stream.push_chunk(byte).unwrap();
            }
            let (text, stats) = stream.finish().unwrap();
            assert_eq!(text, "Xin chào");
            assert_eq!(pieces.into_inner().unwrap(), [text]);
            assert_eq!(stats.content_chunks, 1);
            assert!(!stats.is_sse);
        }
    }

    #[test]
    fn openai_sse_surfaces_inline_error_object() {
        let err = parse_openai_sse_chunk(r#"{"error":{"message":"Rate limit exceeded"}}"#)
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

    #[test]
    fn reasoning_only_sse_stream_reports_token_exhaustion() {
        let collect = |_: &str| {};
        let mut stream = SseStreamConsumer::new(
            "text/event-stream",
            SseProviderKind::OpenAi,
            Instant::now(),
            &collect,
        );
        stream
            .process_line(r#"data: {"choices":[{"delta":{"reasoning_content":"long thought"}}]}"#)
            .unwrap();
        stream.process_line("data: [DONE]").unwrap();
        let err = stream.finish().unwrap_err();
        assert!(err.contains("hidden reasoning"));
        assert!(err.contains("12 chars"));
    }
}
