use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const DEFAULT_HOTKEY: &str = "Alt+O";
pub const DEFAULT_QUICK_COPY_HOTKEY: &str = "PrintScreen";
pub const DEFAULT_QUICK_ASK_HOTKEY: &str = "Alt+A";
pub const DEFAULT_TARGET_LANGUAGE: &str = "en";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-2.5-flash";
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-4o-mini";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to locate %APPDATA% directory")]
    MissingAppDataDir,
    #[error("failed to read config file {path}: {source}")]
    ReadFailed {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write config file {path}: {source}")]
    WriteFailed {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config JSON in {path}: {source}")]
    ParseFailed {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProviderMode {
    #[default]
    Free,
    Byok,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AiProviderKind {
    #[default]
    Gemini,
    OpenAi,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AiProviderConfig {
    pub provider: AiProviderKind,
    pub api_key: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl fmt::Debug for AiProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let masked_key = if self.api_key.trim().is_empty() {
            ""
        } else {
            "[REDACTED]"
        };
        f.debug_struct("AiProviderConfig")
            .field("provider", &self.provider)
            .field("api_key", &masked_key)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl AiProviderConfig {
    pub fn has_api_key(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    pub fn effective_model(&self) -> &str {
        let trimmed = self.model.trim();
        if !trimmed.is_empty() {
            return trimmed;
        }
        match self.provider {
            AiProviderKind::Gemini => DEFAULT_GEMINI_MODEL,
            AiProviderKind::OpenAi => DEFAULT_OPENAI_MODEL,
        }
    }
}

fn default_quick_copy_hotkey() -> Option<String> {
    Some(DEFAULT_QUICK_COPY_HOTKEY.to_string())
}

fn default_quick_ask_hotkey() -> Option<String> {
    Some(DEFAULT_QUICK_ASK_HOTKEY.to_string())
}

fn default_override_print_screen() -> bool {
    true
}

fn default_speculative_prefetch() -> bool {
    true
}

fn default_ssh_port() -> u16 {
    22
}

fn default_ssh_local_port() -> u16 {
    1080
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshTunnelConfig {
    pub enabled: bool,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default = "default_ssh_local_port")]
    pub local_port: u16,
}

impl Default for SshTunnelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: default_ssh_port(),
            identity_file: None,
            local_port: default_ssh_local_port(),
        }
    }
}

impl SshTunnelConfig {
    pub fn is_configured(&self) -> bool {
        !self.host.trim().is_empty() && self.local_port > 0 && self.port > 0
    }

    pub fn socks_proxy_url(&self) -> String {
        format!("socks5h://127.0.0.1:{}", self.local_port)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub hotkey: String,
    /// Fast 1-step screenshot hotkey: drag & release (or click a window/display) to immediately
    /// copy the image to clipboard without opening the annotation/action toolbars.
    /// Set to `null` or `""` to disable.
    #[serde(default = "default_quick_copy_hotkey")]
    pub quick_copy_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_translate_hotkey: Option<String>,
    /// Global hotkey to summon Quick AI Ask directly. Set to `null` or `""` to disable.
    #[serde(default = "default_quick_ask_hotkey")]
    pub quick_ask_hotkey: Option<String>,
    /// Intercept bare PrintScreen (`VK_SNAPSHOT`) via a low-level Windows keyboard hook
    /// so pressing PrintScreen triggers Reticle even when Windows Snipping Tool claims it.
    #[serde(default = "default_override_print_screen")]
    pub override_print_screen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_dir: Option<String>,
    pub target_language: String,
    pub mode: ProviderMode,
    /// Pre-run OCR + Translate + Explain in the background right after a snip box settles
    /// so clicking any action displays instantly or joins an already-streaming response.
    #[serde(default = "default_speculative_prefetch")]
    pub speculative_prefetch: bool,
    /// Launch Reticle automatically when signing in to Windows (`HKCU\...\Run`).
    #[serde(default)]
    pub auto_start: bool,
    /// Optional explicit proxy URL (e.g. `"socks5h://127.0.0.1:1080"` or `"http://127.0.0.1:7890"`).
    /// When omitted, Reticle uses the Windows system proxy automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// Optional Reticle-managed hidden SSH SOCKS5 tunnel (`ssh -D 127.0.0.1:<local_port> -N`).
    /// Toggleable directly from the system tray menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_tunnel: Option<SshTunnelConfig>,
    pub ai_provider: AiProviderConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.to_string(),
            quick_copy_hotkey: default_quick_copy_hotkey(),
            quick_translate_hotkey: None,
            quick_ask_hotkey: default_quick_ask_hotkey(),
            override_print_screen: default_override_print_screen(),
            save_dir: None,
            target_language: DEFAULT_TARGET_LANGUAGE.to_string(),
            mode: ProviderMode::Free,
            speculative_prefetch: true,
            auto_start: false,
            proxy: None,
            ssh_tunnel: None,
            ai_provider: AiProviderConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn has_byok_key(&self) -> bool {
        self.ai_provider.has_api_key()
    }

    /// Returns the active proxy URL: managed SSH SOCKS5 tunnel when enabled, otherwise `proxy`.
    pub fn effective_proxy(&self) -> Option<String> {
        if let Some(ref tunnel) = self.ssh_tunnel
            && tunnel.enabled
            && tunnel.is_configured()
        {
            return Some(tunnel.socks_proxy_url());
        }
        self.proxy.clone()
    }

    pub fn normalized_target_language(&self) -> String {
        let trimmed = self.target_language.trim();
        if trimmed.is_empty() {
            DEFAULT_TARGET_LANGUAGE.to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        let mut cfg: AppConfig = serde_json::from_str(raw)?;
        if cfg.hotkey.trim().is_empty() {
            cfg.hotkey = DEFAULT_HOTKEY.to_string();
        }
        if cfg
            .quick_copy_hotkey
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            cfg.quick_copy_hotkey = None;
        }
        if cfg
            .quick_translate_hotkey
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            cfg.quick_translate_hotkey = None;
        }
        if cfg
            .quick_ask_hotkey
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            cfg.quick_ask_hotkey = None;
        }
        if cfg.save_dir.as_deref().is_some_and(|s| s.trim().is_empty()) {
            cfg.save_dir = None;
        }
        if let Some(proxy) = cfg.proxy.as_deref().map(str::trim) {
            if proxy.is_empty() {
                cfg.proxy = None;
            } else {
                cfg.proxy = Some(proxy.to_string());
            }
        }
        if cfg.target_language.trim().is_empty() {
            cfg.target_language = DEFAULT_TARGET_LANGUAGE.to_string();
        }
        if let Some(ref mut tunnel) = cfg.ssh_tunnel {
            tunnel.host = tunnel.host.trim().to_string();
            if tunnel.port == 0 {
                tunnel.port = default_ssh_port();
            }
            if tunnel.local_port == 0 {
                tunnel.local_port = default_ssh_local_port();
            }
            if let Some(id) = tunnel.identity_file.as_deref().map(str::trim) {
                tunnel.identity_file = if id.is_empty() {
                    None
                } else {
                    Some(id.to_string())
                };
            }
        }
        Ok(cfg)
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::WriteFailed {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let json = self.to_pretty_json().map_err(|source| ConfigError::ParseFailed {
            path: path.to_path_buf(),
            source,
        })?;
        fs::write(path, json).map_err(|source| ConfigError::WriteFailed {
            path: path.to_path_buf(),
            source,
        })
    }
}

pub fn config_dir() -> Result<PathBuf, ConfigError> {
    let appdata = std::env::var_os("APPDATA").ok_or(ConfigError::MissingAppDataDir)?;
    let primary = PathBuf::from(&appdata).join("reticle");
    let legacy = PathBuf::from(appdata).join("snip-translate");
    if !primary.join("config.json").exists() && legacy.join("config.json").exists() {
        return Ok(legacy);
    }
    Ok(primary)
}

pub fn config_path() -> Result<PathBuf, ConfigError> {
    Ok(config_dir()?.join("config.json"))
}

pub fn load_or_create() -> Result<(AppConfig, PathBuf), ConfigError> {
    let path = config_path()?;
    let cfg = load_or_create_at(&path)?;
    Ok((cfg, path))
}

pub fn load_or_create_at(path: &Path) -> Result<AppConfig, ConfigError> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::WriteFailed {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let default_cfg = AppConfig::default();
        let json = default_cfg
            .to_pretty_json()
            .expect("default AppConfig serialization cannot fail");
        fs::write(path, json).map_err(|source| ConfigError::WriteFailed {
            path: path.to_path_buf(),
            source,
        })?;
        return Ok(default_cfg);
    }

    let raw = fs::read_to_string(path).map_err(|source| ConfigError::ReadFailed {
        path: path.to_path_buf(),
        source,
    })?;
    AppConfig::from_json_str(&raw).map_err(|source| ConfigError::ParseFailed {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_matches_expected_schema() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.hotkey, "Alt+O");
        assert_eq!(cfg.quick_copy_hotkey.as_deref(), Some("PrintScreen"));
        assert_eq!(cfg.quick_ask_hotkey.as_deref(), Some("Alt+A"));
        assert!(cfg.override_print_screen);
        assert_eq!(cfg.target_language, "en");
        assert_eq!(cfg.mode, ProviderMode::Free);
        assert_eq!(cfg.ai_provider.provider, AiProviderKind::Gemini);
        assert!(cfg.ai_provider.api_key.is_empty());
        assert!(cfg.ai_provider.model.is_empty());
        assert!(!cfg.has_byok_key());

        let json = cfg.to_pretty_json().expect("serialize default");
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(parsed["hotkey"], "Alt+O");
        assert_eq!(parsed["quick_copy_hotkey"], "PrintScreen");
        assert_eq!(parsed["quick_ask_hotkey"], "Alt+A");
        assert_eq!(parsed["target_language"], "en");
        assert_eq!(parsed["mode"], "free");
        assert_eq!(parsed["override_print_screen"], true);
        assert_eq!(parsed["auto_start"], false);
        assert_eq!(parsed["ai_provider"]["provider"], "gemini");
        assert_eq!(parsed["ai_provider"]["api_key"], "");
        assert_eq!(parsed["ai_provider"]["model"], "");
        assert!(parsed["ai_provider"].get("base_url").is_none());
    }

    #[test]
    fn parses_partial_json_with_defaults() {
        let raw = r#"{ "target_language": "vi", "hotkey": "Ctrl+O" }"#;
        let cfg = AppConfig::from_json_str(raw).expect("parse partial");
        assert_eq!(cfg.hotkey, "Ctrl+O");
        assert_eq!(cfg.target_language, "vi");
        assert_eq!(cfg.mode, ProviderMode::Free);
        assert_eq!(cfg.ai_provider.provider, AiProviderKind::Gemini);
        assert!(cfg.speculative_prefetch);
    }

    #[test]
    fn parses_speculative_prefetch_toggle() {
        let raw = r#"{ "speculative_prefetch": false, "auto_start": true, "override_print_screen": false }"#;
        let cfg = AppConfig::from_json_str(raw).expect("parse toggle");
        assert!(!cfg.speculative_prefetch);
        assert!(cfg.auto_start);
        assert!(!cfg.override_print_screen);
    }

    #[test]
    fn parses_byok_openai_config() {
        let raw = r#"{
            "hotkey": "Alt+Shift+T",
            "target_language": "ja",
            "mode": "byok",
            "ai_provider": {
                "provider": "openai",
                "api_key": "sk-test-secret-123",
                "model": "gpt-4o"
            }
        }"#;
        let cfg = AppConfig::from_json_str(raw).expect("parse byok");
        assert_eq!(cfg.mode, ProviderMode::Byok);
        assert_eq!(cfg.ai_provider.provider, AiProviderKind::OpenAi);
        assert!(cfg.has_byok_key());
        assert_eq!(cfg.ai_provider.effective_model(), "gpt-4o");
    }

    #[test]
    fn debug_output_redacts_api_key() {
        let cfg = AppConfig {
            ai_provider: AiProviderConfig {
                provider: AiProviderKind::Gemini,
                api_key: "super-secret-token-value".to_string(),
                model: String::new(),
                base_url: None,
            },
            ..AppConfig::default()
        };
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("super-secret-token-value"));
        assert!(rendered.contains("[REDACTED]"));
    }

    #[test]
    fn default_models_resolve_per_provider() {
        let gemini = AiProviderConfig {
            provider: AiProviderKind::Gemini,
            ..Default::default()
        };
        assert_eq!(gemini.effective_model(), DEFAULT_GEMINI_MODEL);

        let openai = AiProviderConfig {
            provider: AiProviderKind::OpenAi,
            ..Default::default()
        };
        assert_eq!(openai.effective_model(), DEFAULT_OPENAI_MODEL);
    }

    #[test]
    fn load_or_create_at_writes_and_reloads_file() {
        let temp_dir = std::env::temp_dir().join(format!(
            "snip-translate-cfg-test-{}",
            std::process::id()
        ));
        let path = temp_dir.join("config.json");
        let _ = fs::remove_dir_all(&temp_dir);

        let created = load_or_create_at(&path).expect("create config");
        assert_eq!(created, AppConfig::default());
        assert!(path.exists());

        let reloaded = load_or_create_at(&path).expect("reload config");
        assert_eq!(reloaded, AppConfig::default());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn parses_optional_save_dir_and_quick_translate_hotkey() {
        let raw = r#"{
            "hotkey": "Ctrl+Shift+O",
            "quick_translate_hotkey": "Ctrl+Shift+T",
            "save_dir": "D:\\Screenshots",
            "proxy": "  socks5h://127.0.0.1:1080  "
        }"#;
        let cfg = AppConfig::from_json_str(raw).expect("parse extended config");
        assert_eq!(cfg.quick_translate_hotkey.as_deref(), Some("Ctrl+Shift+T"));
        assert_eq!(cfg.save_dir.as_deref(), Some(r"D:\Screenshots"));
        assert_eq!(cfg.proxy.as_deref(), Some("socks5h://127.0.0.1:1080"));

        let blank = AppConfig::from_json_str(
            r#"{"quick_copy_hotkey":"  ","quick_translate_hotkey":"   ","quick_ask_hotkey":"  ","save_dir":"","proxy":"  "}"#,
        )
        .expect("normalize blank optionals");
        assert_eq!(blank.quick_copy_hotkey, None);
        assert_eq!(blank.quick_translate_hotkey, None);
        assert_eq!(blank.quick_ask_hotkey, None);
        assert_eq!(blank.save_dir, None);
        assert_eq!(blank.proxy, None);

        let custom_ask = AppConfig::from_json_str(r#"{"quick_ask_hotkey":"Ctrl+Alt+A"}"#)
            .expect("parse custom quick_ask_hotkey");
        assert_eq!(custom_ask.quick_ask_hotkey.as_deref(), Some("Ctrl+Alt+A"));
    }

    #[test]
    fn effective_proxy_prefers_enabled_ssh_tunnel_over_manual_proxy() {
        let raw = r#"{
            "proxy": "http://127.0.0.1:7890",
            "ssh_tunnel": {
                "enabled": true,
                "host": "user@proxy.example.com",
                "port": 2222,
                "local_port": 1080
            }
        }"#;
        let mut cfg = AppConfig::from_json_str(raw).expect("parse ssh_tunnel");
        assert_eq!(
            cfg.effective_proxy().as_deref(),
            Some("socks5h://127.0.0.1:1080")
        );

        cfg.ssh_tunnel.as_mut().unwrap().enabled = false;
        assert_eq!(
            cfg.effective_proxy().as_deref(),
            Some("http://127.0.0.1:7890")
        );
    }
}
