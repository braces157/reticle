use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use thiserror::Error;

/// Serializes cross-thread config read-modify-write cycles (popup UI thread + tray thread).
static CONFIG_IO_LOCK: Mutex<()> = Mutex::new(());

pub const DEFAULT_HOTKEY: &str = "Alt+O";
pub const DEFAULT_QUICK_COPY_HOTKEY: &str = "PrintScreen";
pub const DEFAULT_QUICK_ASK_HOTKEY: &str = "Alt+A";
pub const DEFAULT_RECORD_HOTKEY: &str = "Alt+Shift+R";
pub const DEFAULT_TARGET_LANGUAGE: &str = "en";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-2.5-flash";
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-4o-mini";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{0}")]
    InvalidChange(String),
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

fn default_record_hotkey() -> Option<String> {
    Some(DEFAULT_RECORD_HOTKEY.to_string())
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
    #[serde(default = "default_quick_copy_hotkey")]
    pub quick_copy_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_translate_hotkey: Option<String>,
    #[serde(default = "default_quick_ask_hotkey")]
    pub quick_ask_hotkey: Option<String>,
    /// Global hotkey to start/stop screen recording. Set to `null` or `""` to disable.
    #[serde(default = "default_record_hotkey")]
    pub record_hotkey: Option<String>,
    /// Screen recording preferences (quality, FPS, audio tracks, countdown, auto-copy).
    #[serde(default)]
    pub record: crate::record::RecordSettings,
    /// Intercept bare PrintScreen (`VK_SNAPSHOT`) via a low-level Windows keyboard hook
    /// so pressing PrintScreen triggers Reticle even when Windows Snipping Tool claims it.
    #[serde(default = "default_override_print_screen")]
    pub override_print_screen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_dir: Option<String>,
    pub target_language: String,
    pub mode: ProviderMode,
    #[serde(default = "default_speculative_prefetch")]
    pub speculative_prefetch: bool,
    #[serde(default)]
    pub auto_start: bool,
    /// When omitted, Reticle uses the Windows system proxy automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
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
            record_hotkey: default_record_hotkey(),
            record: crate::record::RecordSettings::default(),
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

fn normalize_opt_string(value: &mut Option<String>, trim: bool) {
    if let Some(s) = value {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            *value = None;
        } else if trim && trimmed.len() != s.len() {
            *s = trimmed.to_owned();
        }
    }
}

impl AppConfig {
    pub fn has_byok_key(&self) -> bool {
        self.ai_provider.has_api_key()
    }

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
        normalize_opt_string(&mut cfg.quick_copy_hotkey, false);
        normalize_opt_string(&mut cfg.quick_translate_hotkey, false);
        normalize_opt_string(&mut cfg.quick_ask_hotkey, false);
        normalize_opt_string(&mut cfg.record_hotkey, false);
        cfg.record.normalize();
        normalize_opt_string(&mut cfg.save_dir, false);
        normalize_opt_string(&mut cfg.proxy, true);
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
            normalize_opt_string(&mut tunnel.identity_file, true);
        }
        Ok(cfg)
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        let _guard = CONFIG_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        self.save_to_unlocked(path).map(|_| ())
    }

    fn save_to_unlocked(&self, path: &Path) -> Result<Option<std::time::SystemTime>, ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::WriteFailed {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let json = self
            .to_pretty_json()
            .map_err(|source| ConfigError::ParseFailed {
                path: path.to_path_buf(),
                source,
            })?;
        atomic_write_string(path, &json).map_err(|source| ConfigError::WriteFailed {
            path: path.to_path_buf(),
            source,
        })
    }
}

/// Atomically loads the latest `config.json` (falling back to `fallback` ONLY when the file does
/// not exist yet), applies `mutate`, and persists it via temporary-file write + replace under
/// `CONFIG_IO_LOCK`.
///
/// If an existing `config.json` cannot be read or contains malformed JSON, returns `ReadFailed`
/// or `ParseFailed` without overwriting the file so custom hotkeys and credentials stay intact.
pub fn update_config_file(
    path: &Path,
    fallback: &AppConfig,
    mutate: impl FnOnce(&mut AppConfig),
) -> Result<AppConfig, ConfigError> {
    update_config_file_with_mtime(path, fallback, mutate).map(|(cfg, _)| cfg)
}

/// Like [`update_config_file`], also returning the modification time of the written temp file
/// captured before `MoveFileExW` so a concurrent external edit immediately after replace cannot
/// be masked by a post-replace metadata stat.
pub fn update_config_file_with_mtime(
    path: &Path,
    fallback: &AppConfig,
    mutate: impl FnOnce(&mut AppConfig),
) -> Result<(AppConfig, Option<std::time::SystemTime>), ConfigError> {
    try_update_config_file(path, fallback, |cfg| {
        mutate(cfg);
        Ok(())
    })
}

/// Validate the merged candidate under the same lock as the read and atomic replacement.
pub(crate) fn try_update_config_file(
    path: &Path,
    fallback: &AppConfig,
    mutate: impl FnOnce(&mut AppConfig) -> Result<(), String>,
) -> Result<(AppConfig, Option<std::time::SystemTime>), ConfigError> {
    let _guard = CONFIG_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = match fs::read_to_string(path) {
        Ok(raw) => AppConfig::from_json_str(&raw).map_err(|source| ConfigError::ParseFailed {
            path: path.to_path_buf(),
            source,
        })?,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => fallback.clone(),
        Err(source) => {
            return Err(ConfigError::ReadFailed {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    mutate(&mut cfg).map_err(ConfigError::InvalidChange)?;
    cfg.record.normalize();
    let mtime = cfg.save_to_unlocked(path)?;
    Ok((cfg, mtime))
}

pub(crate) fn atomic_write_string(
    path: &Path,
    contents: &str,
) -> std::io::Result<Option<std::time::SystemTime>> {
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(".tmp.{}.{seq}", std::process::id()));
    let tmp_path = PathBuf::from(tmp_os);

    if let Err(err) = fs::write(&tmp_path, contents) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    let mtime = fs::metadata(&tmp_path).ok().and_then(|m| m.modified().ok());

    let src_w: Vec<u16> = tmp_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Both paths are NUL-terminated UTF-16 buffers valid for the duration of MoveFileExW.
    let res = unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(std::io::Error::other(format!("MoveFileExW failed: {err}")));
    }
    Ok(mtime)
}

/// Always resolves to Reticle's primary `%APPDATA%\reticle` directory (independent of whether a
/// legacy `snip-translate\config.json` exists), so state like the discard ledger never moves when
/// a user migrates config locations.
pub fn primary_config_dir() -> Result<PathBuf, ConfigError> {
    let appdata = std::env::var_os("APPDATA").ok_or(ConfigError::MissingAppDataDir)?;
    Ok(PathBuf::from(appdata).join("reticle"))
}

pub fn config_dir() -> Result<PathBuf, ConfigError> {
    let primary = primary_config_dir()?;
    let legacy = primary
        .parent()
        .map(|appdata| appdata.join("snip-translate"));
    if let Some(legacy) = legacy
        && !primary.join("config.json").exists()
        && legacy.join("config.json").exists()
    {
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
        let default_cfg = AppConfig::default();
        default_cfg.save_to(path)?;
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
        let temp_dir =
            std::env::temp_dir().join(format!("snip-translate-cfg-test-{}", std::process::id()));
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
    fn optional_fields_preserve_nonblank_paths_and_trim_network_settings() {
        let cfg = AppConfig::from_json_str(
            r#"{
            "quick_copy_hotkey": " ", "quick_translate_hotkey": " ", "quick_ask_hotkey": " ",
            "save_dir": " folder ", "proxy": " socks5h://localhost ",
            "ssh_tunnel": {"identity_file": " key "}
        }"#,
        )
        .unwrap();
        assert_eq!(cfg.quick_copy_hotkey, None);
        assert_eq!(cfg.quick_translate_hotkey, None);
        assert_eq!(cfg.quick_ask_hotkey, None);
        assert_eq!(cfg.save_dir.as_deref(), Some(" folder "));
        assert_eq!(cfg.proxy.as_deref(), Some("socks5h://localhost"));
        assert_eq!(
            cfg.ssh_tunnel.unwrap().identity_file.as_deref(),
            Some("key")
        );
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

    #[test]
    fn legacy_json_defaults_record_hotkey_and_settings() {
        let raw = r#"{ "hotkey": "Alt+O", "target_language": "en" }"#;
        let cfg = AppConfig::from_json_str(raw).expect("parse legacy json");
        assert_eq!(cfg.record_hotkey.as_deref(), Some("Alt+Shift+R"));
        assert_eq!(cfg.record.fps, 30);
        assert!(cfg.record.system_audio);
        assert!(!cfg.record.mic);
        assert_eq!(cfg.record.countdown_secs, 0);
        assert!(cfg.record.auto_copy);
    }

    #[test]
    fn normalizes_blank_record_hotkey_and_invalid_record_settings() {
        let raw = r#"{
            "record_hotkey": "",
            "record": {
                "fps": 144,
                "countdown_secs": 99
            }
        }"#;
        let cfg = AppConfig::from_json_str(raw).expect("parse record overrides");
        assert_eq!(cfg.record_hotkey, None);
        assert_eq!(cfg.record.fps, 30);
        assert_eq!(cfg.record.countdown_secs, 10);
    }

    #[test]
    fn update_config_file_preserves_malformed_existing_json() {
        let dir =
            std::env::temp_dir().join(format!("reticle_cfg_malformed_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("config.json");
        let malformed = "{ \"hotkey\": \"Ctrl+Alt+O\", broken_json";
        fs::write(&path, malformed).expect("write malformed");

        let res = update_config_file(&path, &AppConfig::default(), |cfg| {
            cfg.record.fps = 60;
        });
        assert!(matches!(res, Err(ConfigError::ParseFailed { .. })));
        assert_eq!(
            fs::read_to_string(&path).expect("read original"),
            malformed,
            "malformed config file must never be overwritten"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
