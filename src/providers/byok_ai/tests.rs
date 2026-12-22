use super::*;
use crate::providers::{AskAttachment, AskRole};
use serde_json::json;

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
    assert_eq!(
        parse_openai_response(raw_str).expect("str"),
        "Translated text"
    );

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
    assert_eq!(
        parse_openai_response(raw_arr).expect("arr"),
        "Line 1\nLine 2"
    );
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
        OpenAiGateway::parse("https://openrouter.ai/api/v1"),
        "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free",
        SnipAction::Translate,
        "Translate this".into(),
        "AAAA",
        "image/jpeg",
        true,
    );
    assert_eq!(openrouter_body["reasoning"]["enabled"], Value::Bool(false));
    assert!(openrouter_body.get("enable_thinking").is_none());
    assert_eq!(openrouter_body["stream"], Value::Bool(true));
    assert_eq!(openrouter_body["max_tokens"], json!(4096));
    assert!(
        openrouter_body["messages"][0]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,")
    );

    let openai_body = build_openai_request_body(
        OpenAiGateway::parse(DEFAULT_OPENAI_BASE_URL),
        "gpt-4o-mini",
        SnipAction::ExplainCode,
        "Translate this".into(),
        "AAAA",
        "image/png",
        false,
    );
    assert!(openai_body.get("reasoning").is_none());
    assert!(openai_body.get("enable_thinking").is_none());
    assert_eq!(openai_body["stream"], Value::Bool(false));
    assert_eq!(openai_body["max_tokens"], json!(4096));

    let custom_body = build_openai_request_body(
        OpenAiGateway::parse("http://127.0.0.1:3425/v1"),
        "workbuddy-ai/hy4flash-free",
        SnipAction::Ocr,
        "Translate this".into(),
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
    assert_eq!(
        gemini_flash["generationConfig"]["maxOutputTokens"],
        json!(4096)
    );

    let gemini_20 = build_gemini_request_body(
        "gemini-2.0-flash",
        SnipAction::Translate,
        "Translate",
        "AAAA",
        "image/jpeg",
    );
    assert!(
        gemini_20["generationConfig"]
            .get("thinkingConfig")
            .is_none()
    );

    for (url, gateway) in [
        (
            "https://example.com/openrouter.ai/v1",
            OpenAiGateway::Custom,
        ),
        ("https://api.openrouter.ai/v1", OpenAiGateway::OpenRouter),
        (
            "https://api.OPENROUTER.ai:443/v1",
            OpenAiGateway::OpenRouter,
        ),
        ("https://api.openai.com/v1", OpenAiGateway::Official),
        ("http://127.0.0.1:3425/v1", OpenAiGateway::Custom),
        ("https://notopenrouter.ai", OpenAiGateway::Custom),
    ] {
        assert_eq!(OpenAiGateway::parse(url), gateway);
    }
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
fn finish_vision_rejects_no_text_sentinel_even_when_local_ocr_exists() {
    let err = finish_vision(
        SnipAction::Ocr,
        "OpenAI".into(),
        Ok(("```text\n  NO_TEXT_DETECTED  \n```".into(), 0, StreamStats::default())),
        Some("local preview".into()),
    )
    .unwrap_err();
    assert_eq!(err, SnipError::NoTextDetected);

    for action in [SnipAction::Translate, SnipAction::ExplainCode] {
        let fallback = finish_vision(
            action,
            "OpenAI".into(),
            Ok(("NO_TEXT_DETECTED".into(), 0, StreamStats::default())),
            Some("local preview".into()),
        )
        .expect("non-OCR sentinel should preserve local OCR fallback");
        assert!(fallback.primary_text.is_empty());
        assert_eq!(fallback.original_text.as_deref(), Some("local preview"));
        assert!(fallback.warning.is_some());
    }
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
    assert_eq!(
        gemini_single["contents"][0]["parts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!gemini_single.to_string().contains("inline_data"));
    assert_eq!(
        gemini_single["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        json!(0)
    );

    let openai_single = build_openai_ask_body(
        OpenAiGateway::parse(DEFAULT_OPENAI_BASE_URL),
        "gpt-4o-mini",
        &single,
        true,
    );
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
    assert_eq!(
        gemini_multi["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        json!(128)
    );
    assert_eq!(gemini_multi["contents"][0]["role"], json!("user"));
    assert_eq!(gemini_multi["contents"][1]["role"], json!("model"));
    assert_eq!(gemini_multi["contents"][2]["role"], json!("user"));
    assert!(
        gemini_multi["contents"][0]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("<attached_context label=\"Clipboard text\">")
    );
    assert_eq!(
        gemini_multi["contents"][0]["parts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        gemini_multi["contents"][1]["parts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        gemini_multi["contents"][2]["parts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        gemini_multi["contents"][2]["parts"][1]["inline_data"]["data"],
        json!("AAAA")
    );

    let openrouter_multi = build_openai_ask_body(
        OpenAiGateway::parse("https://openrouter.ai/api/v1"),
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
        OpenAiGateway::parse("http://127.0.0.1:3425/v1"),
        "custom/model",
        &multi,
        true,
    );
    assert_eq!(custom_multi["enable_thinking"], json!(false));
    assert!(
        custom_multi["messages"][3]["content"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("\n/no_think")
    );
}

#[test]
fn ask_streaming_receives_deltas_and_abort_cancels_cleanly() {
    use crate::providers::AskTurn;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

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
    assert!(
        abort_t0.elapsed() < Duration::from_secs(1),
        "abort must resolve immediately"
    );
    assert!(res.is_err());
}

#[test]
fn only_openrouter_gets_attribution_headers() {
    for gateway in [
        OpenAiGateway::Custom,
        OpenAiGateway::Official,
        OpenAiGateway::OpenRouter,
    ] {
        let headers = gateway.headers("Bearer example");
        assert!(headers.contains(&("Authorization", "Bearer example")));
        assert!(headers.contains(&("Content-Type", "application/json")));
        assert_eq!(
            headers.contains(&("X-Title", "Reticle")),
            gateway == OpenAiGateway::OpenRouter
        );
        assert_eq!(
            headers.contains(&("HTTP-Referer", "https://github.com/braces157/reticle")),
            gateway == OpenAiGateway::OpenRouter
        );
    }
}
