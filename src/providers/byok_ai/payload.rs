use crate::providers::{AskAttachment, AskRequest, AskRole, SnipAction};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenAiGateway {
    Official,
    OpenRouter,
    Custom,
}

impl OpenAiGateway {
    pub(super) fn parse(base_url: &str) -> Self {
        let url = base_url.trim();
        let host = url
            .split_once("://")
            .map_or(url, |(_, rest)| rest)
            .split(['/', '?', '#', ':'])
            .next()
            .unwrap_or_default();
        let matches = |domain: &str| {
            let bytes = host.as_bytes();
            let Some(start) = bytes.len().checked_sub(domain.len()) else {
                return false;
            };
            (start == 0 || bytes[start - 1] == b'.')
                && bytes[start..].eq_ignore_ascii_case(domain.as_bytes())
        };
        if matches("openrouter.ai") {
            Self::OpenRouter
        } else if matches("openai.com") {
            Self::Official
        } else {
            Self::Custom
        }
    }

    pub(super) fn vendor(self) -> &'static str {
        match self {
            Self::OpenRouter => "OpenRouter",
            Self::Official | Self::Custom => "OpenAI",
        }
    }

    pub(super) fn headers(self, auth: &str) -> Vec<(&'static str, &str)> {
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Authorization", auth),
        ];
        if self == Self::OpenRouter {
            headers.extend([
                ("HTTP-Referer", "https://github.com/braces157/reticle"),
                ("X-Title", "Reticle"),
            ]);
        }
        headers
    }

    fn user_text(self, mut text: String) -> String {
        // Some custom gateways ignore enable_thinking on vision requests but honor /no_think.
        if self == Self::Custom {
            text.push_str("\n/no_think");
        }
        text
    }

    fn body(
        self,
        model: &str,
        stream: bool,
        temperature: f32,
        max_tokens: u32,
        messages: Vec<Value>,
    ) -> Value {
        let mut body = json!({
            "model": model, "stream": stream,
            "temperature": temperature, "max_tokens": max_tokens,
        });
        body["messages"] = Value::Array(messages);
        match self {
            Self::OpenRouter => body["reasoning"] = json!({ "enabled": false }),
            Self::Custom => body["enable_thinking"] = Value::Bool(false),
            Self::Official => {}
        }
        body
    }
}

fn generation_config(model: &str, temperature: f32, max_tokens: u32) -> Value {
    let mut config = json!({"temperature": temperature, "maxOutputTokens": max_tokens});
    let model = model.to_ascii_lowercase();
    if model.contains("2.5-flash") {
        config["thinkingConfig"] = json!({"thinkingBudget": 0});
    } else if model.contains("2.5-pro") {
        config["thinkingConfig"] = json!({"thinkingBudget": 128});
    }
    config
}

fn action_settings(action: SnipAction) -> (f32, u32) {
    match action {
        SnipAction::ExplainCode => (0.2, 4096),
        SnipAction::Translate => (0.1, 4096),
        SnipAction::Ocr => (0.0, 4096),
    }
}

pub(super) fn build_gemini_request_body(
    model: &str,
    action: SnipAction,
    prompt: &str,
    image_b64: &str,
    image_mime: &str,
) -> Value {
    let (temperature, max_tokens) = action_settings(action);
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
        "generationConfig": generation_config(model, temperature, max_tokens)
    })
}

fn image_content(text: String, b64: &str, mime: &str) -> Value {
    let mut content = json!([{"type": "text"}, {"type": "image_url", "image_url": {}}]);
    content[0]["text"] = Value::String(text);
    content[1]["image_url"]["url"] = Value::String(format!("data:{mime};base64,{b64}"));
    content
}

fn message(role: &str, content: Value) -> Value {
    let mut message = json!({"role": role});
    message["content"] = content;
    message
}

pub(super) fn build_openai_request_body(
    gateway: OpenAiGateway,
    model: &str,
    action: SnipAction,
    prompt: String,
    image_b64: &str,
    image_mime: &str,
    stream: bool,
) -> Value {
    let (temperature, max_tokens) = action_settings(action);
    let content = image_content(gateway.user_text(prompt), image_b64, image_mime);
    gateway.body(
        model,
        stream,
        temperature,
        max_tokens,
        vec![message("user", content)],
    )
}

fn format_turn_text(text: &str, attachment: Option<&AskAttachment>) -> String {
    match attachment {
        Some(AskAttachment::Text { content, label }) => {
            format!(
                "<attached_context label=\"{label}\">\n{content}\n</attached_context>\n\n{text}"
            )
        }
        _ => text.to_string(),
    }
}

pub(super) fn build_gemini_ask_body(model: &str, req: &AskRequest) -> Value {
    let contents: Vec<Value> = req
        .turns
        .iter()
        .map(|turn| {
            let role = match turn.role {
                AskRole::User => "user",
                AskRole::Assistant => "model",
            };
            let text = format_turn_text(&turn.text, turn.attachment.as_ref());
            let mut part = json!({});
            part["text"] = Value::String(text);
            let mut parts = vec![part];
            if let Some(AskAttachment::Image { b64, mime, .. }) = &turn.attachment {
                parts.push(json!({
                    "inline_data": {
                        "mime_type": mime,
                        "data": b64.as_str()
                    }
                }));
            }
            let mut content = json!({"role": role});
            content["parts"] = Value::Array(parts);
            content
        })
        .collect();

    let mut body = json!({});
    body["contents"] = Value::Array(contents);
    body["generationConfig"] = generation_config(model, req.temperature, req.max_tokens);
    if !req.system_prompt.trim().is_empty() {
        body["systemInstruction"] = json!({"parts": [{ "text": req.system_prompt }]});
    }
    body
}

pub(super) fn build_openai_ask_body(
    gateway: OpenAiGateway,
    model: &str,
    req: &AskRequest,
    stream: bool,
) -> Value {
    let last_user_idx = req.turns.iter().rposition(|t| t.role == AskRole::User);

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
        if Some(idx) == last_user_idx {
            text = gateway.user_text(text);
        }
        let content = match &turn.attachment {
            Some(AskAttachment::Image { b64, mime, .. }) => image_content(text, b64, mime),
            _ => Value::String(text),
        };
        messages.push(message(role, content));
    }

    gateway.body(model, stream, req.temperature, req.max_tokens, messages)
}
