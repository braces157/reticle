pub mod byok_ai;
pub mod free_translate;
pub mod stream;

use crate::config::{AiProviderKind, AppConfig, ProviderMode};
use crate::http::{CancelToken, HttpClient};
use thiserror::Error;

use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SnipAction {
    Translate,
    ExplainCode,
    Ocr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskAttachment {
    Text {
        content: String,
        label: String,
    },
    Image {
        b64: Arc<String>,
        mime: &'static str,
        label: String,
    },
}

impl AskAttachment {
    pub fn label(&self) -> &str {
        match self {
            Self::Text { label, .. } | Self::Image { label, .. } => label,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskTurn {
    pub role: AskRole,
    pub text: String,
    pub attachment: Option<AskAttachment>,
}

#[derive(Debug, Clone)]
pub struct AskRequest {
    pub system_prompt: String,
    pub turns: Vec<AskTurn>,
    pub max_tokens: u32,
    pub temperature: f32,
}

#[derive(Debug, Clone)]
pub struct SnipInput {
    pub image_bytes: Vec<u8>,
    pub image_bytes_len: Option<usize>,
    pub image_mime: &'static str,
    pub image_b64: Option<Arc<String>>,
    pub image_dims: Option<(u32, u32)>,
    pub precomputed_ocr: Option<String>,
    pub action: SnipAction,
    pub target_language: String,
    pub custom_prompt: Option<String>,
}

impl SnipInput {
    #[cfg(test)]
    pub fn from_png(png_bytes: Vec<u8>, action: SnipAction, target_language: String) -> Self {
        Self {
            image_bytes: png_bytes,
            image_bytes_len: None,
            image_mime: "image/png",
            image_b64: None,
            image_dims: None,
            precomputed_ocr: None,
            action,
            target_language,
            custom_prompt: None,
        }
    }

    pub fn from_jpeg(
        jpeg_bytes: Vec<u8>,
        precomputed_ocr: Option<String>,
        action: SnipAction,
        target_language: String,
    ) -> Self {
        Self {
            image_bytes: jpeg_bytes,
            image_bytes_len: None,
            image_mime: "image/jpeg",
            image_b64: None,
            image_dims: None,
            precomputed_ocr,
            action,
            target_language,
            custom_prompt: None,
        }
    }

    pub fn from_preencoded_jpeg(
        b64: Arc<String>,
        dims: (u32, u32),
        jpeg_bytes_len: usize,
        precomputed_ocr: Option<String>,
        action: SnipAction,
        target_language: String,
    ) -> Self {
        Self {
            image_bytes_len: Some(jpeg_bytes_len),
            ..Self::from_jpeg(Vec::new(), precomputed_ocr, action, target_language)
                .with_preencoded_b64(b64, dims)
        }
    }

    pub fn with_preencoded_b64(mut self, b64: Arc<String>, dims: (u32, u32)) -> Self {
        self.image_b64 = Some(b64);
        self.image_dims = Some(dims);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnipOutput {
    pub primary_text: String,
    pub original_text: Option<String>,
    pub detected_language: Option<String>,
    pub provider_label: String,
    pub warning: Option<String>,
    pub is_markdown: bool,
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum SnipError {
    #[error("No text detected")]
    NoTextDetected,
    #[error("OCR failed: {0}")]
    OcrFailed(String),
    #[error("{0}")]
    UnsupportedAction(String),
    #[error("Provider error: {0}")]
    ProviderFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Free,
    Byok(AiProviderKind),
}

pub type DeltaCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub trait SnipProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn process(
        &self,
        input: SnipInput,
        cancel: Option<&CancelToken>,
    ) -> Result<SnipOutput, SnipError>;
    fn process_streaming(
        &self,
        input: SnipInput,
        on_delta: DeltaCallback,
        cancel: Option<&CancelToken>,
    ) -> Result<SnipOutput, SnipError> {
        let _ = on_delta;
        self.process(input, cancel)
    }
}

pub fn resolve_provider_kind(config: &AppConfig, action: SnipAction) -> ProviderKind {
    if !config.has_byok_key() {
        return ProviderKind::Free;
    }
    match (config.mode, action) {
        (ProviderMode::Byok, _)
        | (ProviderMode::Free, SnipAction::ExplainCode | SnipAction::Ocr) => {
            ProviderKind::Byok(config.ai_provider.provider)
        }
        (ProviderMode::Free, SnipAction::Translate) => ProviderKind::Free,
    }
}

pub fn select_provider(
    config: &AppConfig,
    action: SnipAction,
    http: HttpClient,
) -> Box<dyn SnipProvider> {
    match resolve_provider_kind(config, action) {
        ProviderKind::Free => Box::new(free_translate::FreeTranslateProvider::new(http)),
        ProviderKind::Byok(_) => Box::new(byok_ai::ByokAiProvider::new(
            http,
            config.ai_provider.clone(),
        )),
    }
}

pub fn try_build_http_client(proxy_url: Option<&str>) -> Result<HttpClient, String> {
    HttpClient::new(proxy_url)
}

pub fn build_http_client(proxy_url: Option<&str>) -> HttpClient {
    match try_build_http_client(proxy_url) {
        Ok(client) => client,
        Err(err) => {
            log::warn!("{err}; falling back to default HTTP client");
            try_build_http_client(None).expect("default WinHTTP client config is valid")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AiProviderConfig;

    #[test]
    fn preencoded_input_shares_base64_without_requiring_jpeg_storage() {
        let b64 = Arc::new("AQID".to_owned());
        let input = SnipInput::from_preencoded_jpeg(
            Arc::clone(&b64),
            (24, 32),
            3,
            Some("OCR".into()),
            SnipAction::Ocr,
            "en".into(),
        );
        assert!(input.image_bytes.is_empty());
        assert_eq!(input.image_bytes_len, Some(3));
        assert_eq!(input.image_dims, Some((24, 32)));
        assert_eq!(input.image_mime, "image/jpeg");
        assert_eq!(input.precomputed_ocr.as_deref(), Some("OCR"));
        assert!(Arc::ptr_eq(&b64, input.image_b64.as_ref().unwrap()));
    }

    #[test]
    fn defaults_to_free_provider_without_api_key() {
        let cfg = AppConfig::default();
        assert_eq!(
            resolve_provider_kind(&cfg, SnipAction::Translate),
            ProviderKind::Free
        );
        assert_eq!(
            resolve_provider_kind(&cfg, SnipAction::ExplainCode),
            ProviderKind::Free
        );
    }

    #[test]
    fn byok_mode_without_key_falls_back_to_free() {
        let cfg = AppConfig {
            mode: ProviderMode::Byok,
            ..AppConfig::default()
        };
        assert_eq!(
            resolve_provider_kind(&cfg, SnipAction::Translate),
            ProviderKind::Free
        );
    }

    #[test]
    fn free_mode_with_key_uses_free_for_translate_and_byok_for_explain_code() {
        let cfg = AppConfig {
            mode: ProviderMode::Free,
            ai_provider: AiProviderConfig {
                provider: AiProviderKind::Gemini,
                api_key: "test-key".to_string(),
                model: String::new(),
                base_url: None,
            },
            ..AppConfig::default()
        };
        assert_eq!(
            resolve_provider_kind(&cfg, SnipAction::Translate),
            ProviderKind::Free
        );
        assert_eq!(
            resolve_provider_kind(&cfg, SnipAction::ExplainCode),
            ProviderKind::Byok(AiProviderKind::Gemini)
        );
    }

    #[test]
    fn byok_mode_with_key_uses_configured_ai_provider_for_both_actions() {
        let cfg = AppConfig {
            mode: ProviderMode::Byok,
            ai_provider: AiProviderConfig {
                provider: AiProviderKind::OpenAi,
                api_key: "sk-test".to_string(),
                model: "gpt-4o".to_string(),
                base_url: None,
            },
            ..AppConfig::default()
        };
        assert_eq!(
            resolve_provider_kind(&cfg, SnipAction::Translate),
            ProviderKind::Byok(AiProviderKind::OpenAi)
        );
        assert_eq!(
            resolve_provider_kind(&cfg, SnipAction::ExplainCode),
            ProviderKind::Byok(AiProviderKind::OpenAi)
        );
    }

    #[test]
    fn http_client_accepts_socks5h_and_http_proxies_and_rejects_invalid_urls() {
        assert!(try_build_http_client(None).is_ok());
        assert!(try_build_http_client(Some("socks5h://127.0.0.1:1080")).is_ok());
        assert!(try_build_http_client(Some("http://127.0.0.1:7890")).is_ok());
        assert!(try_build_http_client(Some("not a valid proxy")).is_err());
    }
}
