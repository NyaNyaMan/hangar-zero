use std::collections::HashMap;
use std::fs;
use std::io::Write;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::paths::AppPaths;

pub const DEFAULT_REGISTRY_URL: &str = "";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RegistryMode {
    Official,
    Custom,
}

impl Default for RegistryMode {
    fn default() -> Self {
        Self::Official
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::System
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    System,
    Custom,
    None,
}

impl Default for ProxyMode {
    fn default() -> Self {
        Self::System
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfig {
    pub mode: ProxyMode,
    pub url: Option<String>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            mode: ProxyMode::System,
            url: None,
        }
    }
}

fn default_auto_check_updates() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub theme: ThemeMode,
    pub proxy: ProxyConfig,
    #[serde(default)]
    pub registry_mode: RegistryMode,
    #[serde(default)]
    pub registry_url: String,
    pub max_concurrent_tasks: usize,
    #[serde(default)]
    pub runtime_paths: HashMap<String, String>,
    #[serde(default)]
    pub github_mirror_prefix: Option<String>,
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            proxy: ProxyConfig::default(),
            registry_mode: RegistryMode::Official,
            registry_url: DEFAULT_REGISTRY_URL.to_string(),
            max_concurrent_tasks: 2,
            runtime_paths: HashMap::new(),
            github_mirror_prefix: None,
            auto_check_updates: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProxy {
    pub vars: Vec<(String, String)>,
    pub clear: bool,
    pub summary: String,
}

fn is_dev_test_url(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    const MARKERS: &[&str] = &[
        "mock",
        "demo-tgz",
        "mock-cache",
        "fixture",
        "127.0.0.1",
        "localhost",
    ];
    MARKERS.iter().any(|m| lower.contains(m))
}

/// Cleans stale dev/test registry settings from `config.json` in release builds
/// so users upgrading from a dev build always land cleanly on the official source.
pub fn sanitize_release_config(cfg: &mut AppConfig) -> bool {
    let mut changed = false;
    match cfg.registry_mode {
        RegistryMode::Custom => {
            if is_dev_test_url(&cfg.registry_url) {
                cfg.registry_mode = RegistryMode::Official;
                cfg.registry_url.clear();
                cfg.github_mirror_prefix = None;
                changed = true;
            }
        }
        RegistryMode::Official => {
            if !cfg.registry_url.trim().is_empty() && is_dev_test_url(&cfg.registry_url) {
                cfg.registry_url.clear();
                changed = true;
            }
        }
    }
    changed
}

pub fn load_or_init(paths: &AppPaths) -> AppResult<AppConfig> {
    if !paths.config_path.exists() {
        let default_cfg = AppConfig::default();
        save_atomic(paths, &default_cfg)?;
        return Ok(default_cfg);
    }

    let raw = fs::read_to_string(&paths.config_path)?;
    let mut cfg: AppConfig = serde_json::from_str(&raw)?;
    if cfg.max_concurrent_tasks == 0 {
        cfg.max_concurrent_tasks = 1;
    }
    #[cfg(not(debug_assertions))]
    if sanitize_release_config(&mut cfg) {
        let _ = save_atomic(paths, &cfg);
    }
    Ok(cfg)
}

pub fn validate_config(cfg: &AppConfig) -> AppResult<()> {
    if !(1..=8).contains(&cfg.max_concurrent_tasks) {
        return Err(AppError::Config("并发任务数必须在 1 到 8 之间".to_string()));
    }
    if cfg.proxy.mode == ProxyMode::Custom {
        let url = cfg.proxy.url.as_deref().unwrap_or("").trim();
        if url.is_empty() {
            return Err(AppError::Config("自定义代理模式下代理地址不能为空".to_string()));
        }
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("socks5://")
            || lower.starts_with("socks5h://"))
        {
            return Err(AppError::Config(
                "代理地址需以 http://、https://、socks5:// 或 socks5h:// 开头".to_string(),
            ));
        }
    }
    if let Some(prefix) = cfg.github_mirror_prefix.as_deref().map(str::trim) {
        if !prefix.is_empty() {
            let lower = prefix.to_ascii_lowercase();
            if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                return Err(AppError::Config(
                    "GitHub 加速前缀需以 http:// 或 https:// 开头".to_string(),
                ));
            }
        }
    }
    if cfg.registry_mode == RegistryMode::Custom {
        let reg_url = cfg.registry_url.trim();
        if reg_url.is_empty() {
            return Err(AppError::Config(
                "自定义源模式下必须填写 registry.json 地址或本地文件路径".to_string(),
            ));
        }
        let lower = reg_url.to_ascii_lowercase();
        let is_url = lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("file://");
        if !is_url && !std::path::Path::new(reg_url).is_file() {
            return Err(AppError::Config(
                "自定义索引地址需为 http(s)://、file:// URL 或存在的本地文件路径".to_string(),
            ));
        }
    }
    Ok(())
}

pub fn save_atomic(paths: &AppPaths, cfg: &AppConfig) -> AppResult<()> {
    validate_config(cfg)?;
    paths.ensure_dirs()?;

    let serialized = serde_json::to_string_pretty(cfg)?;
    let tmp_path = paths.root_dir.join(format!("config.json.{}.tmp", uuid::Uuid::new_v4()));

    {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(serialized.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }

    match fs::rename(&tmp_path, &paths.config_path) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            // On Windows, rename over an existing file can fail with AlreadyExists/PermissionDenied.
            // Fall back to removing the existing file and renaming the flushed temp file.
            if paths.config_path.exists() {
                if let Err(_) = fs::remove_file(&paths.config_path) {
                    // Last resort: overwrite directly and clean up temp file.
                    let copy_res = fs::copy(&tmp_path, &paths.config_path);
                    let _ = fs::remove_file(&tmp_path);
                    copy_res?;
                    return Ok(());
                }
                if fs::rename(&tmp_path, &paths.config_path).is_ok() {
                    return Ok(());
                }
                let copy_res = fs::copy(&tmp_path, &paths.config_path);
                let _ = fs::remove_file(&tmp_path);
                copy_res?;
                Ok(())
            } else {
                let _ = fs::remove_file(&tmp_path);
                Err(AppError::Io(first_err))
            }
        }
    }
}

fn normalize_proxy_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.contains('=') {
        // Windows ProxyServer may look like "http=127.0.0.1:7890;https=127.0.0.1:7890;socks=127.0.0.1:7891"
        let mut http_val = None;
        let mut https_val = None;
        let mut socks_val = None;
        for part in trimmed.split(';') {
            let mut kv = part.splitn(2, '=');
            let k = kv.next().unwrap_or("").trim().to_ascii_lowercase();
            let v = kv.next().unwrap_or("").trim();
            if v.is_empty() {
                continue;
            }
            match k.as_str() {
                "http" => http_val = Some(ensure_scheme(v, "http")),
                "https" => https_val = Some(ensure_scheme(v, "http")),
                "socks" => socks_val = Some(ensure_scheme(v, "socks5")),
                _ => {}
            }
        }
        return https_val.or(http_val).or(socks_val);
    }

    Some(ensure_scheme(trimmed, "http"))
}

fn ensure_scheme(value: &str, default_scheme: &str) -> String {
    if value.contains("://") {
        value.to_string()
    } else {
        format!("{default_scheme}://{value}")
    }
}

fn expand_proxy_vars(proxy_url: &str) -> Vec<(String, String)> {
    vec![
        ("HTTP_PROXY".to_string(), proxy_url.to_string()),
        ("HTTPS_PROXY".to_string(), proxy_url.to_string()),
        ("ALL_PROXY".to_string(), proxy_url.to_string()),
        ("http_proxy".to_string(), proxy_url.to_string()),
        ("https_proxy".to_string(), proxy_url.to_string()),
        ("all_proxy".to_string(), proxy_url.to_string()),
    ]
}

#[cfg(windows)]
fn read_windows_system_proxy() -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let internet_settings = hkcu
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    let enabled: u32 = internet_settings.get_value("ProxyEnable").ok()?;
    if enabled != 1 {
        return None;
    }
    let server: String = internet_settings.get_value("ProxyServer").ok()?;
    normalize_proxy_value(&server)
}

#[cfg(not(windows))]
fn read_windows_system_proxy() -> Option<String> {
    None
}

pub fn resolve_proxy_url(proxy: &ProxyConfig) -> Option<String> {
    match proxy.mode {
        ProxyMode::None => None,
        ProxyMode::Custom => proxy.url.as_deref().and_then(normalize_proxy_value),
        ProxyMode::System => read_windows_system_proxy(),
    }
}

pub fn resolve_proxy_env(proxy: &ProxyConfig) -> ResolvedProxy {
    match proxy.mode {
        ProxyMode::None => ResolvedProxy {
            vars: Vec::new(),
            clear: true,
            summary: "none (direct)".to_string(),
        },
        ProxyMode::Custom => {
            if let Some(url) = proxy.url.as_deref().and_then(normalize_proxy_value) {
                ResolvedProxy {
                    vars: expand_proxy_vars(&url),
                    clear: false,
                    summary: format!("custom ({url})"),
                }
            } else {
                ResolvedProxy {
                    vars: Vec::new(),
                    clear: true,
                    summary: "custom (empty -> direct)".to_string(),
                }
            }
        }
        ProxyMode::System => {
            if let Some(url) = read_windows_system_proxy() {
                ResolvedProxy {
                    vars: expand_proxy_vars(&url),
                    clear: false,
                    summary: format!("system ({url})"),
                }
            } else {
                ResolvedProxy {
                    vars: Vec::new(),
                    clear: false,
                    summary: "system (not enabled)".to_string(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_overwrite_work() {
        let temp_root =
            std::env::temp_dir().join(format!("hangar-zero-cfg-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths::from_root(temp_root.clone());

        let initial = load_or_init(&paths).expect("should create default config");
        assert_eq!(initial.theme, ThemeMode::System);
        assert!(paths.config_path.exists());

        let mut updated = initial.clone();
        updated.theme = ThemeMode::Dark;
        updated.proxy = ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some("http://127.0.0.1:7890".to_string()),
        };
        updated.max_concurrent_tasks = 3;
        save_atomic(&paths, &updated).expect("first overwrite should succeed");

        updated.theme = ThemeMode::Light;
        save_atomic(&paths, &updated).expect("second overwrite should succeed");

        let reloaded = load_or_init(&paths).expect("should reload saved config");
        assert_eq!(reloaded.theme, ThemeMode::Light);
        assert_eq!(reloaded.max_concurrent_tasks, 3);
        assert_eq!(reloaded.proxy.mode, ProxyMode::Custom);
        assert_eq!(reloaded.proxy.url.as_deref(), Some("http://127.0.0.1:7890"));

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn proxy_resolution_handles_none_and_custom() {
        let direct = resolve_proxy_env(&ProxyConfig {
            mode: ProxyMode::None,
            url: Some("http://127.0.0.1:7890".to_string()),
        });
        assert!(direct.clear);
        assert!(direct.vars.is_empty());

        let custom = resolve_proxy_env(&ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some("http://127.0.0.1:7890".to_string()),
        });
        assert!(!custom.clear);
        assert!(custom
            .vars
            .iter()
            .any(|(k, v)| k == "HTTP_PROXY" && v == "http://127.0.0.1:7890"));
    }

    #[test]
    fn normalize_windows_proxy_formats() {
        assert_eq!(
            normalize_proxy_value("127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            normalize_proxy_value("http=127.0.0.1:7890;https=127.0.0.1:7891").as_deref(),
            Some("http://127.0.0.1:7891")
        );
    }

    #[test]
    fn legacy_config_defaults_to_official_registry_mode() {
        let legacy = r#"{
            "theme": "light",
            "proxy": { "mode": "system", "url": null },
            "registry_url": "",
            "max_concurrent_tasks": 2
        }"#;
        let parsed: AppConfig = serde_json::from_str(legacy).expect("deserialize legacy");
        assert_eq!(parsed.registry_mode, RegistryMode::Official);
        assert!(parsed.auto_check_updates);
        assert!(parsed.runtime_paths.is_empty());
        assert!(parsed.github_mirror_prefix.is_none());
    }

    #[test]
    fn sanitize_release_config_cleans_mock_and_preserves_valid_custom() {
        let mut mock_custom = AppConfig {
            registry_mode: RegistryMode::Custom,
            registry_url: "file:///C:/HangarZero/mock-cache/registry.json".to_string(),
            github_mirror_prefix: Some("https://gh-proxy.com/".to_string()),
            ..AppConfig::default()
        };
        assert!(sanitize_release_config(&mut mock_custom));
        assert_eq!(mock_custom.registry_mode, RegistryMode::Official);
        assert!(mock_custom.registry_url.is_empty());
        assert!(mock_custom.github_mirror_prefix.is_none());

        let mut valid_custom = AppConfig {
            registry_mode: RegistryMode::Custom,
            registry_url: "https://mirror.example.com/registry.json".to_string(),
            ..AppConfig::default()
        };
        assert!(!sanitize_release_config(&mut valid_custom));
        assert_eq!(valid_custom.registry_mode, RegistryMode::Custom);
        assert_eq!(
            valid_custom.registry_url,
            "https://mirror.example.com/registry.json"
        );

        let mut stale_official = AppConfig {
            registry_mode: RegistryMode::Official,
            registry_url: "http://127.0.0.1:8080/mock-registry.json".to_string(),
            ..AppConfig::default()
        };
        assert!(sanitize_release_config(&mut stale_official));
        assert!(stale_official.registry_url.is_empty());
    }
}
