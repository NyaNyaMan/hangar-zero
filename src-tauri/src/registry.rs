use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use tar::Archive;

use crate::archive::{create_demo_tgz, RuntimeArchiveType};
use crate::config::{AppConfig, RegistryMode};
use crate::constants::{
    official_registry_sources, OfficialRegistrySource, OfficialSourceKind,
    DEFAULT_GITHUB_MIRROR_PREFIXES, REGISTRY_SOURCE_TIMEOUT_SECS,
};
use crate::downloader::{build_http_client, format_reqwest_error, url_to_local_path};
use crate::error::{AppError, AppResult};
use crate::module::{list_installed_modules, NetworkScope};
use crate::paths::AppPaths;
use crate::runtime::RuntimeStatus;

const MAX_REGISTRY_TARBALL_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryRuntimePackage {
    #[serde(default)]
    pub archive_type: Option<RuntimeArchiveType>,
    #[serde(default)]
    pub binary_path: Option<String>,
    #[serde(default)]
    pub extra_binaries: Vec<String>,
    pub mirrors: Vec<String>,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryRuntime {
    pub version: String,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub supports_self_update: bool,
    #[serde(rename = "win-x64", default)]
    pub win_x64: Option<RegistryRuntimePackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryPackage {
    #[serde(default)]
    pub format: Option<String>,
    pub mirrors: Vec<String>,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryModule {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub network_scope: NetworkScope,
    #[serde(default)]
    pub requires_runtimes: Vec<String>,
    #[serde(default)]
    pub packages: HashMap<String, RegistryPackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryIndex {
    pub schema_version: u32,
    pub updated_at: String,
    #[serde(default)]
    pub github_mirror_prefixes: Vec<String>,
    #[serde(default)]
    pub runtimes: HashMap<String, RegistryRuntime>,
    #[serde(default)]
    pub modules: Vec<RegistryModule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryModuleView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub category: String,
    pub network_scope: NetworkScope,
    pub requires_runtimes: Vec<String>,
    pub package: Option<RegistryPackage>,
    pub installed_version: Option<String>,
    pub has_update: bool,
    pub missing_runtimes: Vec<String>,
    pub installable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryProbeResult {
    pub ok: bool,
    pub mode: RegistryMode,
    pub source_id: String,
    pub source_name: String,
    pub latency_ms: Option<u64>,
    pub message: String,
    pub attempts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryResponse {
    pub source_mode: String,
    pub source_label: String,
    pub active_source_id: String,
    pub active_source_name: String,
    pub fallback_used: bool,
    pub updated_at: String,
    #[serde(default)]
    pub github_mirror_prefixes: Vec<String>,
    pub modules: Vec<RegistryModuleView>,
}

/// Computes the ordered, deduplicated list of GitHub accelerator prefixes to apply
/// when downloading GitHub Release assets.
///
/// - In `Custom` mode with a user-supplied `github_mirror_prefix`, that prefix takes priority,
///   followed by `registry.json`'s `github_mirror_prefixes` and built-in defaults.
/// - In `Official` mode (or when no manual prefix is configured), `registry.json`'s
///   `github_mirror_prefixes` are tried first, followed by built-in defaults.
pub fn effective_github_prefixes(config: &AppConfig, registry_prefixes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let push_unique = |list: &mut Vec<String>, raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let normalized = if trimmed.ends_with('/') {
            trimmed.to_string()
        } else {
            format!("{trimmed}/")
        };
        if !list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&normalized))
        {
            list.push(normalized);
        }
    };

    if config.registry_mode == RegistryMode::Custom {
        if let Some(manual) = config.github_mirror_prefix.as_deref() {
            push_unique(&mut out, manual);
        }
    }

    for prefix in registry_prefixes {
        push_unique(&mut out, prefix);
    }
    for prefix in DEFAULT_GITHUB_MIRROR_PREFIXES {
        push_unique(&mut out, prefix);
    }
    out
}

pub fn extract_registry_json_from_tgz_bytes(bytes: &[u8]) -> AppResult<String> {
    if bytes.len() > MAX_REGISTRY_TARBALL_BYTES {
        return Err(AppError::Archive(
            "索引包 .tgz 超过安全大小上限 (10 MB)".to_string(),
        ));
    }

    let cursor = Cursor::new(bytes);
    let decoder = GzDecoder::new(cursor);
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| AppError::Archive(format!("解析索引包 .tgz 失败: {e}")))?;

    for entry_res in entries {
        let mut entry =
            entry_res.map_err(|e| AppError::Archive(format!("读取索引包条目失败: {e}")))?;
        let raw_path = entry
            .path()
            .map_err(|e| AppError::Archive(format!("读取索引包路径失败: {e}")))?
            .to_string_lossy()
            .replace('\\', "/");
        let normalized = raw_path.trim_start_matches("./");
        if normalized.eq_ignore_ascii_case("package/registry.json")
            || normalized.eq_ignore_ascii_case("registry.json")
        {
            let mut content = String::new();
            entry
                .read_to_string(&mut content)
                .map_err(|e| AppError::Archive(format!("读取 registry.json 内容失败: {e}")))?;
            return Ok(content);
        }
    }

    Err(AppError::Archive(
        "索引包 .tgz 内未找到 package/registry.json".to_string(),
    ))
}

async fn fetch_single_official_source(
    client: &reqwest::Client,
    proxy: &crate::config::ProxyConfig,
    source: &OfficialRegistrySource,
) -> AppResult<RegistryIndex> {
    let timeout = Duration::from_secs(REGISTRY_SOURCE_TIMEOUT_SECS);
    match source.kind {
        OfficialSourceKind::DirectJson => {
            let resp = client
                .get(&source.url)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| AppError::Network(format_reqwest_error(&e, proxy)))?;
            if !resp.status().is_success() {
                return Err(AppError::Network(format!("HTTP {}", resp.status().as_u16())));
            }
            let text = resp
                .text()
                .await
                .map_err(|e| AppError::Network(format!("读取响应失败: {}", format_reqwest_error(&e, proxy))))?;
            let index: RegistryIndex = serde_json::from_str(&text)?;
            Ok(index)
        }
        OfficialSourceKind::NpmTarball => {
            let meta_resp = client
                .get(&source.url)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| AppError::Network(format_reqwest_error(&e, proxy)))?;
            if !meta_resp.status().is_success() {
                return Err(AppError::Network(format!(
                    "metadata HTTP {}",
                    meta_resp.status().as_u16()
                )));
            }
            let meta_json: serde_json::Value = meta_resp
                .json()
                .await
                .map_err(|e| AppError::Network(format!("解析 npm 元数据失败: {}", format_reqwest_error(&e, proxy))))?;
            let tarball_url = meta_json
                .get("dist")
                .and_then(|d| d.get("tarball"))
                .and_then(|t| t.as_str())
                .ok_or_else(|| AppError::Network("npm 元数据缺少 dist.tarball".to_string()))?;

            let tgz_resp = client
                .get(tarball_url)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| AppError::Network(format!("下载索引包失败: {}", format_reqwest_error(&e, proxy))))?;
            if !tgz_resp.status().is_success() {
                return Err(AppError::Network(format!(
                    "tarball HTTP {}",
                    tgz_resp.status().as_u16()
                )));
            }
            let tgz_bytes = tgz_resp
                .bytes()
                .await
                .map_err(|e| AppError::Network(format!("读取索引包字节失败: {}", format_reqwest_error(&e, proxy))))?;
            let registry_json = extract_registry_json_from_tgz_bytes(&tgz_bytes)?;
            let index: RegistryIndex = serde_json::from_str(&registry_json)?;
            Ok(index)
        }
    }
}

async fn resolve_official_sources_list(
    config: &AppConfig,
    sources: &[OfficialRegistrySource],
) -> Result<(RegistryIndex, RegistryProbeResult), Vec<String>> {
    let client = match build_http_client(&config.proxy) {
        Ok(c) => c,
        Err(e) => return Err(vec![format!("构建 HTTP 客户端失败: {e}")]),
    };

    let mut attempts = Vec::new();
    for src in sources {
        let start = Instant::now();
        match fetch_single_official_source(&client, &config.proxy, src).await {
            Ok(index) => {
                let latency_ms = start.elapsed().as_millis() as u64;
                attempts.push(format!("{}: ok ({} ms)", src.name, latency_ms));
                let probe = RegistryProbeResult {
                    ok: true,
                    mode: RegistryMode::Official,
                    source_id: src.id.clone(),
                    source_name: src.name.clone(),
                    latency_ms: Some(latency_ms),
                    message: format!("已连接 {}（{} ms）", src.name, latency_ms),
                    attempts,
                };
                return Ok((index, probe));
            }
            Err(err) => {
                attempts.push(format!("{}: {}", src.name, err));
            }
        }
    }

    Err(attempts)
}

pub async fn resolve_official_index(
    config: &AppConfig,
) -> Result<(RegistryIndex, RegistryProbeResult), Vec<String>> {
    let sources = official_registry_sources(config.github_mirror_prefix.as_deref());
    resolve_official_sources_list(config, &sources).await
}

pub async fn resolve_custom_index(
    config: &AppConfig,
) -> AppResult<(RegistryIndex, RegistryProbeResult)> {
    let raw_target = config.registry_url.trim();
    if raw_target.is_empty() {
        return Err(AppError::Config(
            "自定义源模式下未填写 registry.json 地址或本地文件路径".to_string(),
        ));
    }

    let start = Instant::now();
    let local_candidate = url_to_local_path(raw_target).or_else(|| {
        let p = Path::new(raw_target);
        if p.is_file() {
            Some(p.to_path_buf())
        } else {
            None
        }
    });

    let text = if let Some(path) = local_candidate {
        fs::read_to_string(&path)?
    } else {
        let client = build_http_client(&config.proxy)?;
        let resp = client
            .get(raw_target)
            .timeout(Duration::from_secs(REGISTRY_SOURCE_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| AppError::Network(format!("请求自定义索引失败: {}", format_reqwest_error(&e, &config.proxy))))?;
        if !resp.status().is_success() {
            return Err(AppError::Network(format!(
                "自定义索引返回异常状态码 HTTP {}",
                resp.status().as_u16()
            )));
        }
        resp.text()
            .await
            .map_err(|e| AppError::Network(format!("读取自定义索引响应失败: {}", format_reqwest_error(&e, &config.proxy))))?
    };

    let index: RegistryIndex = serde_json::from_str(&text)?;
    let latency_ms = start.elapsed().as_millis() as u64;
    let probe = RegistryProbeResult {
        ok: true,
        mode: RegistryMode::Custom,
        source_id: "custom".to_string(),
        source_name: "自定义源".to_string(),
        latency_ms: Some(latency_ms),
        message: format!("自定义索引连接正常（{} ms）", latency_ms),
        attempts: vec![format!("custom: ok ({} ms)", latency_ms)],
    };
    Ok((index, probe))
}

pub async fn test_registry_connectivity(config: &AppConfig) -> RegistryProbeResult {
    match config.registry_mode {
        RegistryMode::Official => match resolve_official_index(config).await {
            Ok((_index, probe)) => probe,
            Err(attempts) => RegistryProbeResult {
                ok: false,
                mode: RegistryMode::Official,
                source_id: "unreachable".to_string(),
                source_name: "暂无可用节点".to_string(),
                latency_ms: None,
                message: "所有内置官方节点均未连通（如仓库尚未正式发布，可在模块仓库使用本地测试源或导入本地包）".to_string(),
                attempts,
            },
        },
        RegistryMode::Custom => match resolve_custom_index(config).await {
            Ok((_index, probe)) => probe,
            Err(err) => RegistryProbeResult {
                ok: false,
                mode: RegistryMode::Custom,
                source_id: "custom".to_string(),
                source_name: "自定义源".to_string(),
                latency_ms: None,
                message: err.to_string(),
                attempts: vec![format!("custom: {err}")],
            },
        },
    }
}

pub fn ensure_local_mock_fixture(paths: &AppPaths) -> AppResult<(PathBuf, String, u64)> {
    let cache_dir = paths.root_dir.join("mock-cache");
    let tgz_path = cache_dir.join("demo-tgz-echo-0.1.0.tgz");
    let (sha256, size_bytes) = create_demo_tgz(&tgz_path)?;
    Ok((tgz_path, sha256, size_bytes))
}

pub fn build_local_mock_registry(paths: &AppPaths) -> AppResult<RegistryIndex> {
    let (tgz_path, sha256, size_bytes) = ensure_local_mock_fixture(paths)?;
    let file_url = reqwest::Url::from_file_path(&tgz_path)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file:///{}", tgz_path.to_string_lossy().replace('\\', "/")));

    let mut demo_packages = HashMap::new();
    demo_packages.insert(
        "win-x64".to_string(),
        RegistryPackage {
            format: Some("tgz".to_string()),
            mirrors: vec![file_url],
            sha256,
            size_bytes: Some(size_bytes),
        },
    );

    Ok(RegistryIndex {
        schema_version: 1,
        updated_at: "2026-12-24T00:00:00Z".to_string(),
        github_mirror_prefixes: Vec::new(),
        runtimes: HashMap::new(),
        modules: vec![
            RegistryModule {
                id: "demo-tgz-echo".to_string(),
                name: "模拟 .tgz 验证模块".to_string(),
                description: "本地 mock registry 闭环测试包：演示 SHA-256 校验、自动剥离 package/ 前缀、完整 7 种 ui_schema 控件与实时无重复日志。".to_string(),
                version: "0.1.0".to_string(),
                category: "diagnostic".to_string(),
                network_scope: NetworkScope::Offline,
                requires_runtimes: Vec::new(),
                packages: demo_packages,
            },
            RegistryModule {
                id: "text-encoding".to_string(),
                name: "文本编码检测与批量转换".to_string(),
                description: "纯 Rust CLI，自动识别 GB18030 / UTF-8 / Shift-JIS / Big5 / UTF-16 并批量转换。".to_string(),
                version: "0.1.0".to_string(),
                category: "text".to_string(),
                network_scope: NetworkScope::Offline,
                requires_runtimes: Vec::new(),
                packages: HashMap::new(),
            },
            RegistryModule {
                id: "bilibili-helper".to_string(),
                name: "国内视频平台下载助手".to_string(),
                description: "规划模块：示例展示 cn 国内直连标签与共享运行时依赖检查。".to_string(),
                version: "0.1.0".to_string(),
                category: "media".to_string(),
                network_scope: NetworkScope::Cn,
                requires_runtimes: vec!["yt-dlp".to_string(), "ffmpeg".to_string()],
                packages: HashMap::new(),
            },
            RegistryModule {
                id: "twitter-media".to_string(),
                name: "Twitter / X 媒体保存".to_string(),
                description: "智能识别 Twitter GIF 与普通视频：GIF 转高质量 GIF，普通视频无损保存 MP4（global 标签）。".to_string(),
                version: "0.1.0".to_string(),
                category: "media".to_string(),
                network_scope: NetworkScope::Global,
                requires_runtimes: vec!["yt-dlp".to_string(), "ffmpeg".to_string()],
                packages: HashMap::new(),
            },
        ],
    })
}

pub async fn fetch_runtime_package(
    config: &AppConfig,
    runtime_id: &str,
) -> AppResult<(String, RegistryRuntimePackage, Vec<String>)> {
    let index = match config.registry_mode {
        RegistryMode::Official => match resolve_official_index(config).await {
            Ok((idx, _probe)) => idx,
            Err(attempts) => {
                return Err(AppError::Network(format!(
                    "所有官方索引源均暂不可用，请检查网络或改用「导入本地包」/「手动指定」。尝试详情：{}",
                    attempts.join(" | ")
                )));
            }
        },
        RegistryMode::Custom => resolve_custom_index(config).await?.0,
    };

    let rt = index.runtimes.get(runtime_id).ok_or_else(|| {
        AppError::InvalidParams(format!(
            "当前 registry.json 中未包含运行时 '{runtime_id}' 的下载配置"
        ))
    })?;
    let pkg = rt.win_x64.clone().ok_or_else(|| {
        AppError::InvalidParams(format!(
            "运行时 '{runtime_id}' 未提供 win-x64 平台便携包配置"
        ))
    })?;

    if pkg.mirrors.is_empty() || pkg.sha256.trim().is_empty() {
        return Err(AppError::InvalidParams(format!(
            "运行时 '{runtime_id}' 缺少有效的 mirrors 或 sha256 字段"
        )));
    }

    let prefixes = effective_github_prefixes(config, &index.github_mirror_prefixes);
    Ok((rt.version.clone(), pkg, prefixes))
}

pub async fn fetch_registry(
    paths: &AppPaths,
    config: &AppConfig,
    runtimes: &[RuntimeStatus],
    source_mode: &str,
) -> AppResult<(RegistryResponse, Option<RegistryProbeResult>)> {
    let (index, source_mode_out, source_label, active_source_id, active_source_name, fallback_used, probe_opt) =
        if source_mode == "mock" {
            let parsed = build_local_mock_registry(paths)?;
            (
                parsed,
                "mock".to_string(),
                "内置本地测试源（含可安装模拟 .tgz 包）".to_string(),
                "local_mock".to_string(),
                "本地测试源".to_string(),
                false,
                None,
            )
        } else if config.registry_mode == RegistryMode::Custom {
            let (parsed, probe) = resolve_custom_index(config).await?;
            (
                parsed,
                "auto".to_string(),
                config.registry_url.clone(),
                probe.source_id.clone(),
                probe.source_name.clone(),
                false,
                Some(probe),
            )
        } else {
            match resolve_official_index(config).await {
                Ok((parsed, probe)) => {
                    let label = format!("官方源自动择优 · 当前命中 {}", probe.source_name);
                    (
                        parsed,
                        "auto".to_string(),
                        label,
                        probe.source_id.clone(),
                        probe.source_name.clone(),
                        false,
                        Some(probe),
                    )
                }
                Err(_attempts) => {
                    let parsed = build_local_mock_registry(paths)?;
                    let probe = RegistryProbeResult {
                        ok: false,
                        mode: RegistryMode::Official,
                        source_id: "local_fallback".to_string(),
                        source_name: "本地开发回退".to_string(),
                        latency_ms: None,
                        message: "官方节点暂不可达，已自动回退至本地内置示例索引".to_string(),
                        attempts: _attempts,
                    };
                    (
                        parsed,
                        "auto".to_string(),
                        "官方源暂不可达，已回退本地示例索引".to_string(),
                        "local_fallback".to_string(),
                        "本地开发回退".to_string(),
                        true,
                        Some(probe),
                    )
                }
            }
        };

    let installed_map: HashMap<String, String> = list_installed_modules(paths)
        .into_iter()
        .filter(|m| !m.builtin)
        .map(|m| (m.id, m.version))
        .collect();

    let runtime_ready: HashMap<String, bool> = runtimes
        .iter()
        .map(|r| (r.id.clone(), r.installed))
        .collect();

    let modules = index
        .modules
        .into_iter()
        .map(|m| {
            let installed_version = installed_map.get(&m.id).cloned();
            let has_update = match (&installed_version, semver::Version::parse(&m.version)) {
                (Some(inst), Ok(remote_ver)) => semver::Version::parse(inst)
                    .map(|local_ver| remote_ver > local_ver)
                    .unwrap_or(false),
                _ => false,
            };
            let missing_runtimes = m
                .requires_runtimes
                .iter()
                .filter(|rt| !runtime_ready.get(*rt).copied().unwrap_or(false))
                .cloned()
                .collect();
            let package = m.packages.get("win-x64").cloned();
            let installable = package
                .as_ref()
                .is_some_and(|pkg| !pkg.mirrors.is_empty() && !pkg.sha256.trim().is_empty());

            RegistryModuleView {
                id: m.id,
                name: m.name,
                description: m.description,
                version: m.version,
                category: m.category,
                network_scope: m.network_scope,
                requires_runtimes: m.requires_runtimes,
                package,
                installed_version,
                has_update,
                missing_runtimes,
                installable,
            }
        })
        .collect();

    let response = RegistryResponse {
        source_mode: source_mode_out,
        source_label,
        active_source_id,
        active_source_name,
        fallback_used,
        updated_at: index.updated_at,
        github_mirror_prefixes: index.github_mirror_prefixes,
        modules,
    };

    Ok((response, probe_opt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tar::{Builder, Header};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn make_registry_tgz_bytes(json_str: &str) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let encoder = GzEncoder::new(&mut out, Compression::default());
            let mut builder = Builder::new(encoder);
            let data = json_str.as_bytes();
            let mut header = Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "package/registry.json", data)
                .expect("append");
            let encoder = builder.into_inner().expect("inner");
            encoder.finish().expect("finish");
        }
        out
    }

    async fn spawn_http(status: &'static str, content_type: &'static str, body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let hdr = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.flush().await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn extracts_registry_json_from_in_memory_tgz() {
        let sample = r#"{"schema_version":1,"updated_at":"2026-12-24T00:00:00Z","modules":[]}"#;
        let tgz = make_registry_tgz_bytes(sample);
        let extracted = extract_registry_json_from_tgz_bytes(&tgz).expect("extract");
        assert_eq!(extracted, sample);
    }

    #[tokio::test]
    async fn official_sources_resolve_npm_tarball_and_failover() {
        let sample_json =
            r#"{"schema_version":1,"updated_at":"2026-12-24T00:00:00Z","modules":[]}"#;
        let tgz_bytes = make_registry_tgz_bytes(sample_json);

        let fail_url = format!(
            "{}/latest",
            spawn_http("503 Service Unavailable", "text/plain", b"down".to_vec()).await
        );
        let tgz_url = format!(
            "{}/registry-0.1.0.tgz",
            spawn_http("200 OK", "application/gzip", tgz_bytes).await
        );
        let meta_body = format!(r#"{{"dist":{{"tarball":"{tgz_url}"}}}}"#);
        let npm_url = format!(
            "{}/latest",
            spawn_http("200 OK", "application/json", meta_body.into_bytes()).await
        );

        let sources = vec![
            OfficialRegistrySource {
                id: "broken".to_string(),
                name: "broken-node".to_string(),
                kind: OfficialSourceKind::DirectJson,
                url: fail_url,
            },
            OfficialRegistrySource {
                id: "npmmirror".to_string(),
                name: "npmmirror".to_string(),
                kind: OfficialSourceKind::NpmTarball,
                url: npm_url,
            },
        ];

        let cfg = AppConfig {
            proxy: crate::config::ProxyConfig {
                mode: crate::config::ProxyMode::None,
                url: None,
            },
            ..AppConfig::default()
        };

        let (index, probe) = resolve_official_sources_list(&cfg, &sources)
            .await
            .expect("should failover to npmmirror");
        assert_eq!(index.schema_version, 1);
        assert_eq!(probe.source_id, "npmmirror");
        assert_eq!(probe.source_name, "npmmirror");
        assert_eq!(probe.attempts.len(), 2);
    }
}
