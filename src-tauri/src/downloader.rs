use std::error::Error as StdError;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::config::{resolve_proxy_url, ProxyConfig, ProxyMode};
use crate::error::{AppError, AppResult};

pub const CONNECT_TIMEOUT_SECS: u64 = 10;
pub const SOCKET_READ_TIMEOUT_SECS: u64 = 30;
pub const CHUNK_IDLE_TIMEOUT_SECS: u64 = 25;
pub const MAX_MIRROR_RETRIES: usize = 1;

fn normalize_prefix(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    if trimmed.ends_with('/') {
        Some(trimmed.to_string())
    } else {
        Some(format!("{trimmed}/"))
    }
}

fn is_raw_github_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://github.com/")
        || lower.starts_with("https://objects.githubusercontent.com/")
}

/// Formats a `reqwest::Error` with its category tag(s), full `std::error::Error::source()`
/// cause chain, and actionable proxy guidance when a configured/system proxy appears unreachable.
pub fn format_reqwest_error(err: &reqwest::Error, proxy: &ProxyConfig) -> String {
    let mut chain = Vec::new();
    let mut cursor: Option<&(dyn StdError + 'static)> = err.source();
    while let Some(src) = cursor {
        let msg = src.to_string();
        if !msg.is_empty() && chain.last().is_none_or(|prev: &String| prev != &msg) {
            chain.push(msg);
        }
        cursor = src.source();
    }

    let top = err.to_string();
    let combined_lower = if chain.is_empty() {
        top.to_ascii_lowercase()
    } else {
        format!("{} | {}", top, chain.join(" | ")).to_ascii_lowercase()
    };

    let mut tags: Vec<&'static str> = Vec::new();
    if err.is_timeout() || combined_lower.contains("timed out") || combined_lower.contains("timeout")
    {
        tags.push("timeout");
    }
    if combined_lower.contains("dns")
        || combined_lower.contains("failed to lookup")
        || combined_lower.contains("getaddrinfo")
        || combined_lower.contains("no such host")
        || combined_lower.contains("nodename")
        || combined_lower.contains("name or service")
        || combined_lower.contains("unknown host")
    {
        tags.push("dns");
    }
    if combined_lower.contains("tls")
        || combined_lower.contains("ssl")
        || combined_lower.contains("certificate")
        || combined_lower.contains("handshake")
        || combined_lower.contains("rustls")
        || combined_lower.contains("webpki")
        || combined_lower.contains("unexpected eof")
    {
        tags.push("tls");
    }
    if err.is_connect()
        || combined_lower.contains("connection refused")
        || combined_lower.contains("actively refused")
        || combined_lower.contains("10061")
        || combined_lower.contains("error trying to connect")
        || combined_lower.contains("connection reset")
    {
        tags.push("connect");
    }
    if err.is_redirect() {
        tags.push("redirect");
    }
    if err.is_body() || err.is_decode() {
        tags.push("body");
    }
    if err.is_request() && tags.is_empty() {
        tags.push("request");
    }
    if tags.is_empty() {
        tags.push("network");
    }

    let mut out = if chain.is_empty() {
        format!("[{}] {}", tags.join("/"), top)
    } else {
        format!("[{}] {} | 原因链: {}", tags.join("/"), top, chain.join(" -> "))
    };

    if matches!(proxy.mode, ProxyMode::System | ProxyMode::Custom) {
        if let Some(proxy_url) = resolve_proxy_url(proxy) {
            let proxy_related = combined_lower.contains("refused")
                || combined_lower.contains("10061")
                || combined_lower.contains("proxy")
                || combined_lower.contains("tunnel")
                || err.is_connect();
            if proxy_related {
                out.push_str(&format!(
                    "（当前代理 {proxy_url} 不可用或连接被拒，请检查代理工具状态或切换为「直连模式」）"
                ));
            }
        }
    }

    out
}

/// Expands candidate download mirrors in priority order:
/// 1. Non-GitHub direct URLs (preserving caller order)
/// 2. `<prefix><github_url>` for each normalized accelerator prefix in order
/// 3. Raw official GitHub URLs last as final fallback
///
/// All entries are deduplicated.
pub fn expand_mirrors_with_prefixes(mirrors: &[String], prefixes: &[String]) -> Vec<String> {
    let mut normalized_prefixes: Vec<String> = Vec::new();
    for raw in prefixes {
        if let Some(pref) = normalize_prefix(raw) {
            if !normalized_prefixes
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&pref))
            {
                normalized_prefixes.push(pref);
            }
        }
    }

    let mut direct_urls: Vec<String> = Vec::new();
    let mut github_urls: Vec<String> = Vec::new();

    let push_unique = |list: &mut Vec<String>, url: String| {
        if !list.iter().any(|existing| existing == &url) {
            list.push(url);
        }
    };

    for raw in mirrors {
        let url = raw.trim();
        if url.is_empty() {
            continue;
        }
        if is_raw_github_url(url) {
            push_unique(&mut github_urls, url.to_string());
        } else {
            push_unique(&mut direct_urls, url.to_string());
        }
    }

    let mut out = Vec::with_capacity(
        direct_urls.len() + github_urls.len() * (normalized_prefixes.len() + 1),
    );
    for url in direct_urls {
        push_unique(&mut out, url);
    }
    for pref in &normalized_prefixes {
        let pref_lower = pref.to_ascii_lowercase();
        for gh_url in &github_urls {
            if !gh_url.to_ascii_lowercase().starts_with(&pref_lower) {
                push_unique(&mut out, format!("{pref}{gh_url}"));
            }
        }
    }
    for gh_url in github_urls {
        push_unique(&mut out, gh_url);
    }

    out
}

/// Thin wrapper around [`expand_mirrors_with_prefixes`] for a single optional prefix.
#[allow(dead_code)]
pub fn expand_mirrors_with_github_prefix(mirrors: &[String], prefix: Option<&str>) -> Vec<String> {
    match prefix.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => expand_mirrors_with_prefixes(mirrors, &[p.to_string()]),
        None => expand_mirrors_with_prefixes(mirrors, &[]),
    }
}

#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Attempt {
        index: usize,
        total: usize,
        url: String,
    },
    Response {
        url: String,
        status: u16,
        content_length: Option<u64>,
        content_type: Option<String>,
        accept_ranges: bool,
        resumed_from: u64,
    },
    Retry {
        url: String,
        attempt: usize,
        max_retries: usize,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        use_range: bool,
        reason: String,
    },
    Progress {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        percent: f64,
    },
    Fallback {
        url: String,
        reason: String,
    },
    Verified {
        url: String,
        sha256: String,
        bytes: u64,
    },
}

pub fn build_http_client(proxy: &ProxyConfig) -> AppResult<reqwest::Client> {
    // Do NOT set a total-request `.timeout(...)` here: large runtime archives
    // (40-120 MB) would be aborted mid-transfer on slower domestic mirrors.
    // Instead we enforce `connect_timeout` and per-chunk idle timeouts.
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .read_timeout(Duration::from_secs(SOCKET_READ_TIMEOUT_SECS))
        .user_agent("HangarZero/0.1.0");

    match proxy.mode {
        ProxyMode::None => {
            builder = builder.no_proxy();
        }
        ProxyMode::Custom | ProxyMode::System => {
            if let Some(url) = resolve_proxy_url(proxy) {
                let reqwest_proxy = reqwest::Proxy::all(&url)
                    .map_err(|e| AppError::Config(format!("无效代理地址 {url}: {e}")))?;
                builder = builder.proxy(reqwest_proxy);
            }
        }
    }

    builder
        .build()
        .map_err(|e| AppError::Network(format!("构建 HTTP 客户端失败: {e}")))
}

pub fn url_to_local_path(url: &str) -> Option<PathBuf> {
    if !url.to_ascii_lowercase().starts_with("file://") {
        return None;
    }
    let parsed = reqwest::Url::parse(url).ok()?;
    parsed.to_file_path().ok()
}

pub fn compute_file_sha256(path: &Path) -> AppResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub async fn fetch_text_with_mirrors(mirrors: &[String], proxy: &ProxyConfig) -> AppResult<String> {
    if mirrors.is_empty() {
        return Err(AppError::Network("未配置任何可用索引源 URL".to_string()));
    }

    let client = build_http_client(proxy)?;
    let mut errors = Vec::new();

    for url in mirrors {
        if let Some(local_path) = url_to_local_path(url) {
            match fs::read_to_string(&local_path) {
                Ok(text) => return Ok(text),
                Err(err) => {
                    errors.push(format!("{url}: {err}"));
                    continue;
                }
            }
        }

        match client.get(url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.text().await {
                Ok(text) => return Ok(text),
                Err(err) => errors.push(format!("{url}: 读取响应失败 ({})", format_reqwest_error(&err, proxy))),
            },
            Ok(resp) => {
                errors.push(format!("{url}: HTTP {}", resp.status().as_u16()));
            }
            Err(err) => {
                errors.push(format!("{url}: {}", format_reqwest_error(&err, proxy)));
            }
        }
    }

    Err(AppError::Network(format!(
        "所有索引源均请求失败: {}",
        errors.join(" | ")
    )))
}

pub async fn download_and_verify<F>(
    mirrors: &[String],
    expected_sha256: &str,
    dest_dir: &Path,
    proxy: &ProxyConfig,
    cancel_rx: Option<watch::Receiver<bool>>,
    on_event: F,
) -> AppResult<PathBuf>
where
    F: Fn(DownloadEvent) + Send + Sync,
{
    download_and_verify_with_idle_timeout(
        mirrors,
        expected_sha256,
        dest_dir,
        proxy,
        cancel_rx,
        Duration::from_secs(CHUNK_IDLE_TIMEOUT_SECS),
        on_event,
    )
    .await
}

async fn download_and_verify_with_idle_timeout<F>(
    mirrors: &[String],
    expected_sha256: &str,
    dest_dir: &Path,
    proxy: &ProxyConfig,
    cancel_rx: Option<watch::Receiver<bool>>,
    chunk_idle_timeout: Duration,
    on_event: F,
) -> AppResult<PathBuf>
where
    F: Fn(DownloadEvent) + Send + Sync,
{
    if mirrors.is_empty() {
        return Err(AppError::Network("模块包 mirrors 列表为空".to_string()));
    }

    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::Checksum(format!(
            "期望的 SHA-256 格式无效（需 64 位十六进制）: {expected_sha256}"
        )));
    }

    fs::create_dir_all(dest_dir)?;
    let client = build_http_client(proxy)?;
    let mut errors = Vec::new();
    let total_mirrors = mirrors.len();

    for (idx, url) in mirrors.iter().enumerate() {
        if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
            return Err(AppError::Conflict("任务已取消".to_string()));
        }

        on_event(DownloadEvent::Attempt {
            index: idx + 1,
            total: total_mirrors,
            url: url.clone(),
        });

        let tmp_path = dest_dir.join(format!("download-{}.tmp", uuid::Uuid::new_v4()));

        let attempt_res = if let Some(local_path) = url_to_local_path(url) {
            copy_and_hash_local(&local_path, &tmp_path, cancel_rx.as_ref(), &on_event)
        } else {
            stream_http_with_retry(
                &client,
                url,
                &tmp_path,
                proxy,
                cancel_rx.clone(),
                chunk_idle_timeout,
                &on_event,
            )
            .await
        };

        match attempt_res {
            Ok((actual_hash, bytes)) => {
                if actual_hash == expected {
                    on_event(DownloadEvent::Verified {
                        url: url.clone(),
                        sha256: actual_hash,
                        bytes,
                    });
                    return Ok(tmp_path);
                }
                let _ = fs::remove_file(&tmp_path);
                let reason = format!(
                    "SHA-256 校验不匹配（已下载 {bytes} 字节，期望 {}，实际 {}），已销毁临时文件",
                    &expected[..12],
                    &actual_hash[..12]
                );
                on_event(DownloadEvent::Fallback {
                    url: url.clone(),
                    reason: reason.clone(),
                });
                errors.push(format!("{url}: {reason}"));
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                if matches!(&err, AppError::Conflict(_)) {
                    return Err(err);
                }
                let reason = err.to_string();
                on_event(DownloadEvent::Fallback {
                    url: url.clone(),
                    reason: reason.clone(),
                });
                errors.push(format!("{url}: {reason}"));
            }
        }
    }

    Err(AppError::Network(format!(
        "全部 {} 个镜像源下载或校验失败: {}",
        total_mirrors,
        errors.join(" | ")
    )))
}

fn copy_and_hash_local<F>(
    src_path: &Path,
    tmp_path: &Path,
    cancel_rx: Option<&watch::Receiver<bool>>,
    on_event: &F,
) -> AppResult<(String, u64)>
where
    F: Fn(DownloadEvent) + Send + Sync,
{
    let mut src = File::open(src_path)?;
    let total_bytes = src.metadata().ok().map(|m| m.len());
    let mut dst = File::create(tmp_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    let mut downloaded = 0u64;

    loop {
        if cancel_rx.is_some_and(|rx| *rx.borrow()) {
            return Err(AppError::Conflict("任务已取消".to_string()));
        }
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        let percent = total_bytes
            .filter(|t| *t > 0)
            .map(|t| ((downloaded as f64 / t as f64) * 1000.0).round() / 10.0)
            .unwrap_or(0.0);
        on_event(DownloadEvent::Progress {
            downloaded_bytes: downloaded,
            total_bytes,
            percent,
        });
    }
    dst.flush()?;
    Ok((hex::encode(hasher.finalize()), downloaded))
}

fn format_opt_u64(value: Option<u64>) -> String {
    value
        .map(|v| v.to_string())
        .unwrap_or_else(|| "未知".to_string())
}

fn parse_content_range_total(header_value: &str) -> Option<u64> {
    let (_range_part, total_part) = header_value.rsplit_once('/')?;
    let total_trimmed = total_part.trim();
    if total_trimmed == "*" {
        return None;
    }
    total_trimmed.parse::<u64>().ok()
}

struct StreamFailure {
    error: AppError,
    retryable: bool,
}

impl StreamFailure {
    fn retryable(msg: String) -> Self {
        Self {
            error: AppError::Network(msg),
            retryable: true,
        }
    }

    fn fatal(error: AppError) -> Self {
        Self {
            error,
            retryable: false,
        }
    }
}

async fn stream_http_with_retry<F>(
    client: &reqwest::Client,
    url: &str,
    tmp_path: &Path,
    proxy: &ProxyConfig,
    mut cancel_rx: Option<watch::Receiver<bool>>,
    chunk_idle_timeout: Duration,
    on_event: &F,
) -> AppResult<(String, u64)>
where
    F: Fn(DownloadEvent) + Send + Sync,
{
    let mut downloaded = 0u64;
    let mut expected_total: Option<u64> = None;
    let mut hasher = Sha256::new();
    let mut last_reported_pct = -1.0f64;
    let mut last_reported_bytes = 0u64;

    for attempt in 0..=MAX_MIRROR_RETRIES {
        if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
            return Err(AppError::Conflict("任务已取消".to_string()));
        }

        let use_range = attempt > 0
            && downloaded > 0
            && expected_total.is_none_or(|total| downloaded < total);

        let mut req = client.get(url);
        if use_range {
            req = req.header(reqwest::header::RANGE, format!("bytes={downloaded}-"));
        }

        let attempt_res = stream_single_http_attempt(
            req,
            url,
            tmp_path,
            proxy,
            cancel_rx.as_mut(),
            chunk_idle_timeout,
            use_range,
            &mut downloaded,
            &mut expected_total,
            &mut hasher,
            &mut last_reported_pct,
            &mut last_reported_bytes,
            on_event,
        )
        .await;

        match attempt_res {
            Ok(()) => {
                return Ok((hex::encode(hasher.finalize()), downloaded));
            }
            Err(failure) => {
                if !failure.retryable || attempt >= MAX_MIRROR_RETRIES {
                    return Err(failure.error);
                }
                let next_use_range = downloaded > 0
                    && expected_total.is_none_or(|total| downloaded < total);
                on_event(DownloadEvent::Retry {
                    url: url.to_string(),
                    attempt: attempt + 1,
                    max_retries: MAX_MIRROR_RETRIES,
                    downloaded_bytes: downloaded,
                    total_bytes: expected_total,
                    use_range: next_use_range,
                    reason: failure.error.to_string(),
                });
            }
        }
    }

    Err(AppError::Network(format!(
        "镜像下载在重试后仍未完成（已下载 {downloaded} 字节）"
    )))
}

#[allow(clippy::too_many_arguments)]
async fn stream_single_http_attempt<F>(
    req: reqwest::RequestBuilder,
    url: &str,
    tmp_path: &Path,
    proxy: &ProxyConfig,
    mut cancel_rx: Option<&mut watch::Receiver<bool>>,
    chunk_idle_timeout: Duration,
    sent_range: bool,
    downloaded: &mut u64,
    expected_total: &mut Option<u64>,
    hasher: &mut Sha256,
    last_reported_pct: &mut f64,
    last_reported_bytes: &mut u64,
    on_event: &F,
) -> Result<(), StreamFailure>
where
    F: Fn(DownloadEvent) + Send + Sync,
{
    let resp = req.send().await.map_err(|e| {
        let formatted = format_reqwest_error(&e, proxy);
        let msg = format!(
            "请求失败 | 已下载 {} 字节 | {formatted}",
            *downloaded
        );
        StreamFailure::retryable(msg)
    })?;

    let status = resp.status();
    let status_code = status.as_u16();
    let content_length = resp.content_length();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let accept_ranges = resp
        .headers()
        .get(reqwest::header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("bytes"));
    let content_range = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    if !status.is_success() {
        let ct_display = content_type.as_deref().unwrap_or("未知");
        let msg = format!(
            "HTTP {status_code} | Content-Length: {} | Content-Type: {ct_display} | 已下载 {} 字节",
            format_opt_u64(content_length),
            *downloaded
        );
        return if status.is_server_error() {
            Err(StreamFailure::retryable(msg))
        } else {
            Err(StreamFailure::fatal(AppError::Network(msg)))
        };
    }

    if let Some(ref ct) = content_type {
        if ct.to_ascii_lowercase().contains("text/html") {
            return Err(StreamFailure::fatal(AppError::Network(format!(
                "HTTP {status_code} 返回了 HTML 误导/错误页 (Content-Type: {ct}, Content-Length: {}, 已下载 {} 字节)",
                format_opt_u64(content_length),
                *downloaded
            ))));
        }
    }

    let resumed_from = if sent_range && status == reqwest::StatusCode::PARTIAL_CONTENT {
        let expected_prefix = format!("bytes {}-", *downloaded);
        let range_ok = content_range
            .as_deref()
            .is_some_and(|cr| cr.trim().to_ascii_lowercase().starts_with(&expected_prefix));
        if !range_ok {
            return Err(StreamFailure::fatal(AppError::Network(format!(
                "HTTP 206 Content-Range 不匹配（期望前缀 '{expected_prefix}'，实际 {}）| Content-Length: {} | 已下载 {} 字节",
                content_range.as_deref().unwrap_or("无"),
                format_opt_u64(content_length),
                *downloaded
            ))));
        }
        if let Some(total) = content_range.as_deref().and_then(parse_content_range_total) {
            *expected_total = Some(total);
        } else if let (None, Some(rem)) = (*expected_total, content_length) {
            *expected_total = Some(*downloaded + rem);
        }
        *downloaded
    } else if sent_range && status == reqwest::StatusCode::OK {
        // Server ignored Range header; reset local temp file and hash state from byte 0.
        *downloaded = 0;
        *expected_total = content_length;
        *hasher = Sha256::new();
        *last_reported_pct = -1.0;
        *last_reported_bytes = 0;
        0
    } else if sent_range {
        return Err(StreamFailure::fatal(AppError::Network(format!(
            "HTTP {status_code} 续传响应异常 | Content-Length: {} | Content-Range: {} | 已下载 {} 字节",
            format_opt_u64(content_length),
            content_range.as_deref().unwrap_or("无"),
            *downloaded
        ))));
    } else {
        *downloaded = 0;
        *expected_total = content_length;
        *hasher = Sha256::new();
        *last_reported_pct = -1.0;
        *last_reported_bytes = 0;
        0
    };

    on_event(DownloadEvent::Response {
        url: url.to_string(),
        status: status_code,
        content_length,
        content_type: content_type.clone(),
        accept_ranges,
        resumed_from,
    });

    let mut dst = if resumed_from > 0 {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(tmp_path)
            .map_err(|e| StreamFailure::fatal(AppError::Io(e)))?
    } else {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(tmp_path)
            .map_err(|e| StreamFailure::fatal(AppError::Io(e)))?
    };

    let mut stream = resp.bytes_stream();
    let total_for_msg = *expected_total;

    loop {
        if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
            return Err(StreamFailure::fatal(AppError::Conflict(
                "任务已取消".to_string(),
            )));
        }

        let timed_chunk = match cancel_rx.as_deref_mut() {
            Some(rx) => {
                tokio::select! {
                    changed = rx.changed() => {
                        match changed {
                            Ok(()) if *rx.borrow() => {
                                return Err(StreamFailure::fatal(AppError::Conflict("任务已取消".to_string())));
                            }
                            Ok(()) => continue,
                            Err(_) => {
                                cancel_rx = None;
                                continue;
                            }
                        }
                    }
                    res = tokio::time::timeout(chunk_idle_timeout, stream.next()) => res,
                }
            }
            None => tokio::time::timeout(chunk_idle_timeout, stream.next()).await,
        };

        let Some(chunk_res) = timed_chunk.map_err(|_| {
            StreamFailure::retryable(format!(
                "流式读取空闲超时（{}s 无新数据）| HTTP {status_code} | Content-Length: {} | 已下载 {} 字节",
                chunk_idle_timeout.as_secs(),
                format_opt_u64(total_for_msg),
                *downloaded
            ))
        })? else {
            break;
        };

        let chunk = chunk_res.map_err(|e| {
            StreamFailure::retryable(format!(
                "读取流中断 | HTTP {status_code} | Content-Length: {} | 已下载 {} 字节 | {}",
                format_opt_u64(total_for_msg),
                *downloaded,
                format_reqwest_error(&e, proxy)
            ))
        })?;

        dst.write_all(&chunk)
            .map_err(|e| StreamFailure::fatal(AppError::Io(e)))?;
        hasher.update(&chunk);
        *downloaded += chunk.len() as u64;

        let total_bytes = *expected_total;
        let percent = total_bytes
            .filter(|t| *t > 0)
            .map(|t| ((*downloaded as f64 / t as f64) * 1000.0).round() / 10.0)
            .unwrap_or(0.0);

        let should_emit = match total_bytes {
            Some(_) => percent - *last_reported_pct >= 1.0 || total_bytes == Some(*downloaded),
            None => *downloaded - *last_reported_bytes >= 256 * 1024,
        };
        if should_emit {
            *last_reported_pct = percent;
            *last_reported_bytes = *downloaded;
            on_event(DownloadEvent::Progress {
                downloaded_bytes: *downloaded,
                total_bytes,
                percent,
            });
        }
    }

    dst.flush()
        .map_err(|e| StreamFailure::fatal(AppError::Io(e)))?;

    if let Some(total) = *expected_total {
        if *downloaded < total {
            return Err(StreamFailure::retryable(format!(
                "连接提前结束（EOF）| HTTP {status_code} | Content-Length: {total} | 已下载 {} 字节",
                *downloaded
            )));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    async fn spawn_one_shot_http_ct(
        status_line: &'static str,
        content_type: &'static str,
        body: Vec<u8>,
    ) -> String {
        use tokio::io::AsyncReadExt;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                // Drain incoming HTTP request headers first so Windows TCP stack
                // doesn't emit RST when closing the socket after writing the response.
                let mut req_buf = [0u8; 4096];
                let _ = socket.read(&mut req_buf).await;
                let header = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.flush().await;
                let _ = socket.shutdown().await;
            }
        });
        format!("http://127.0.0.1:{}/pkg.tgz", addr.port())
    }

    async fn spawn_one_shot_http(status_line: &'static str, body: Vec<u8>) -> String {
        spawn_one_shot_http_ct(status_line, "application/octet-stream", body).await
    }

    #[tokio::test]
    async fn downloader_fails_over_on_http_error_and_bad_sha256() {
        let payload = b"hangar-zero-valid-mirror-payload".to_vec();
        let expected_sha = hex::encode(Sha256::digest(&payload));

        let bad_status_url = spawn_one_shot_http("500 Internal Server Error", b"boom".to_vec()).await;
        let bad_hash_url = spawn_one_shot_http("200 OK", b"corrupted-bytes".to_vec()).await;
        let good_url = spawn_one_shot_http("200 OK", payload.clone()).await;

        let temp_dir = std::env::temp_dir().join(format!("hz-dl-test-{}", uuid::Uuid::new_v4()));
        let proxy = ProxyConfig {
            mode: ProxyMode::None,
            url: None,
        };

        let result_path = download_and_verify(
            &[bad_status_url, bad_hash_url, good_url],
            &expected_sha,
            &temp_dir,
            &proxy,
            None,
            |_| {},
        )
        .await
        .expect("should succeed on third mirror");

        assert_eq!(fs::read(&result_path).expect("read"), payload);
        let _ = fs::remove_file(&result_path);

        // No leftover .tmp files should remain in temp_dir.
        let leftovers: Vec<_> = fs::read_dir(&temp_dir)
            .expect("read_dir")
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftovers.is_empty(), "expected no leftover tmp files, got {leftovers:?}");
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn downloader_destroys_tmp_when_all_mirrors_fail_checksum() {
        let bad_hash_url = spawn_one_shot_http("200 OK", b"wrong-content".to_vec()).await;
        let wrong_sha = "0".repeat(64);
        let temp_dir = std::env::temp_dir().join(format!("hz-dl-fail-{}", uuid::Uuid::new_v4()));
        let proxy = ProxyConfig {
            mode: ProxyMode::None,
            url: None,
        };

        let err = download_and_verify(
            &[bad_hash_url],
            &wrong_sha,
            &temp_dir,
            &proxy,
            None,
            |_| {},
        )
        .await
        .expect_err("should fail checksum");

        assert!(err.to_string().contains("SHA-256"), "unexpected error: {err}");
        let leftovers: Vec<_> = fs::read_dir(&temp_dir)
            .expect("read_dir")
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftovers.is_empty(), "tmp file must be destroyed on checksum mismatch");
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expands_github_mirror_prefix_before_official_url() {
        let mirrors = vec![
            "https://mirror.example.cn/yt-dlp.exe".to_string(),
            "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.01/yt-dlp.exe".to_string(),
        ];
        let expanded = expand_mirrors_with_github_prefix(&mirrors, Some("https://ghfast.top"));
        assert_eq!(
            expanded,
            vec![
                "https://mirror.example.cn/yt-dlp.exe".to_string(),
                "https://ghfast.top/https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.01/yt-dlp.exe".to_string(),
                "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.01/yt-dlp.exe".to_string(),
            ]
        );
    }

    #[test]
    fn expand_mirrors_with_prefixes_orders_direct_then_prefixes_then_github_and_dedups() {
        let gh = "https://github.com/denoland/deno/releases/download/v2.0.0/deno.zip".to_string();
        let direct = "https://registry.npmmirror.com/@nyanyaman/hz-demo/-/hz-demo-0.1.0.tgz".to_string();
        let mirrors = vec![gh.clone(), direct.clone(), gh.clone()];
        let prefixes = vec![
            "https://ghfast.top".to_string(),
            "https://gh-proxy.com/".to_string(),
            "https://ghfast.top/".to_string(),
            "   ".to_string(),
        ];

        let expanded = expand_mirrors_with_prefixes(&mirrors, &prefixes);
        assert_eq!(
            expanded,
            vec![
                direct,
                format!("https://ghfast.top/{gh}"),
                format!("https://gh-proxy.com/{gh}"),
                gh,
            ]
        );
    }

    #[tokio::test]
    async fn downloader_rejects_html_interstitial_and_fails_over() {
        let payload = b"real-binary-payload-after-html".to_vec();
        let expected_sha = hex::encode(Sha256::digest(&payload));

        let html_url = spawn_one_shot_http_ct(
            "200 OK",
            "text/html; charset=utf-8",
            b"<html><body>mirror blocked</body></html>".to_vec(),
        )
        .await;
        let good_url = spawn_one_shot_http("200 OK", payload.clone()).await;

        let temp_dir = std::env::temp_dir().join(format!("hz-dl-html-{}", uuid::Uuid::new_v4()));
        let proxy = ProxyConfig {
            mode: ProxyMode::None,
            url: None,
        };

        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let events_cb = events.clone();
        let result_path = download_and_verify(
            &[html_url, good_url],
            &expected_sha,
            &temp_dir,
            &proxy,
            None,
            move |ev| {
                if let DownloadEvent::Fallback { reason, .. } = ev {
                    events_cb.lock().expect("lock").push(reason);
                }
            },
        )
        .await
        .expect("should skip HTML page and succeed on second mirror");

        assert_eq!(fs::read(&result_path).expect("read"), payload);
        let fallback_reasons = events.lock().expect("lock");
        assert!(
            fallback_reasons.iter().any(|r| r.contains("HTML")),
            "expected HTML rejection reason, got {fallback_reasons:?}"
        );
        let _ = fs::remove_file(&result_path);
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn format_reqwest_error_includes_cause_chain_and_proxy_hint() {
        // Bind and immediately drop a TCP listener to obtain a likely-unused local port.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);

        let proxy = ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some(format!("http://127.0.0.1:{port}")),
        };
        let client = build_http_client(&proxy).expect("client");
        let err = client
            .get("https://example.com/file.bin")
            .send()
            .await
            .expect_err("should fail connecting to closed proxy port");

        let formatted = format_reqwest_error(&err, &proxy);
        assert!(
            formatted.contains("connect"),
            "expected connect tag, got: {formatted}"
        );
        assert!(
            formatted.contains("原因链:"),
            "expected cause chain, got: {formatted}"
        );
        assert!(
            formatted.contains("直连模式"),
            "expected proxy guidance hint, got: {formatted}"
        );
    }

    #[tokio::test]
    async fn downloader_resumes_mid_stream_eof_via_range_on_same_mirror() {
        use tokio::io::AsyncReadExt;

        let payload: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
        let expected_sha = hex::encode(Sha256::digest(&payload));
        let split_at = 400usize;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let payload_srv = payload.clone();

        tokio::spawn(async move {
            // Connection 1: announce full Content-Length, send only `split_at` bytes, then drop.
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_srv.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&payload_srv[..split_at]).await;
                let _ = sock.flush().await;
                let _ = sock.shutdown().await;
            }
            // Connection 2: expect Range header and return 206 Partial Content.
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let expected_hdr = format!("range: bytes={split_at}-");
                assert!(
                    req_text.contains(&expected_hdr),
                    "expected Range header '{expected_hdr}', got: {req_text}"
                );
                let rem = &payload_srv[split_at..];
                let hdr = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: application/zip\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {split_at}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_srv.len() - 1,
                    payload_srv.len(),
                    rem.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(rem).await;
                let _ = sock.flush().await;
                let _ = sock.shutdown().await;
            }
        });

        let url = format!("http://127.0.0.1:{port}/runtime.zip");
        let temp_dir = std::env::temp_dir().join(format!("hz-dl-range-{}", uuid::Uuid::new_v4()));
        let proxy = ProxyConfig {
            mode: ProxyMode::None,
            url: None,
        };
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let events_cb = events.clone();

        let result_path = download_and_verify_with_idle_timeout(
            &[url],
            &expected_sha,
            &temp_dir,
            &proxy,
            None,
            Duration::from_secs(5),
            move |ev| {
                let mut log = events_cb.lock().expect("lock");
                match ev {
                    DownloadEvent::Response {
                        status,
                        resumed_from,
                        accept_ranges,
                        ..
                    } => log.push(format!("resp:{status}:from={resumed_from}:ar={accept_ranges}")),
                    DownloadEvent::Retry {
                        use_range,
                        downloaded_bytes,
                        ..
                    } => log.push(format!("retry:range={use_range}:at={downloaded_bytes}")),
                    _ => {}
                }
            },
        )
        .await
        .expect("should resume via Range and succeed on single mirror");

        assert_eq!(fs::read(&result_path).expect("read"), payload);
        let captured = events.lock().expect("lock").clone();
        assert!(captured.iter().any(|e| e == "resp:200:from=0:ar=true"), "got {captured:?}");
        assert!(captured.iter().any(|e| e == &format!("retry:range=true:at={split_at}")), "got {captured:?}");
        assert!(captured.iter().any(|e| e == &format!("resp:206:from={split_at}:ar=true")), "got {captured:?}");

        let _ = fs::remove_file(&result_path);
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn downloader_retries_from_zero_when_server_ignores_range() {
        use tokio::io::AsyncReadExt;

        let payload: Vec<u8> = (0..512).map(|i| ((i * 7) % 256) as u8).collect();
        let expected_sha = hex::encode(Sha256::digest(&payload));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let payload_srv = payload.clone();

        tokio::spawn(async move {
            // Connection 1: send truncated 200 OK.
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_srv.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&payload_srv[..150]).await;
                let _ = sock.flush().await;
                let _ = sock.shutdown().await;
            }
            // Connection 2: ignore Range and return full 200 OK.
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_srv.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&payload_srv).await;
                let _ = sock.flush().await;
                let _ = sock.shutdown().await;
            }
        });

        let url = format!("http://127.0.0.1:{port}/full.zip");
        let temp_dir = std::env::temp_dir().join(format!("hz-dl-reset-{}", uuid::Uuid::new_v4()));
        let proxy = ProxyConfig {
            mode: ProxyMode::None,
            url: None,
        };

        let result_path = download_and_verify_with_idle_timeout(
            &[url],
            &expected_sha,
            &temp_dir,
            &proxy,
            None,
            Duration::from_secs(5),
            |_| {},
        )
        .await
        .expect("should reset and succeed when server ignores Range");

        assert_eq!(fs::read(&result_path).expect("read"), payload);
        let _ = fs::remove_file(&result_path);
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn downloader_fails_over_on_chunk_idle_timeout() {
        use tokio::io::AsyncReadExt;

        let payload = b"healthy-mirror-after-stall".to_vec();
        let expected_sha = hex::encode(Sha256::digest(&payload));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            // Serve stalling responses for both initial attempt and the 1 retry.
            for _ in 0..2 {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let hdr = "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: 100\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(b"12345").await;
                    let _ = sock.flush().await;
                    tokio::time::sleep(Duration::from_millis(800)).await;
                }
            }
        });

        let stall_url = format!("http://127.0.0.1:{port}/stall.zip");
        let good_url = spawn_one_shot_http("200 OK", payload.clone()).await;
        let temp_dir = std::env::temp_dir().join(format!("hz-dl-idle-{}", uuid::Uuid::new_v4()));
        let proxy = ProxyConfig {
            mode: ProxyMode::None,
            url: None,
        };
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let events_cb = events.clone();

        let result_path = download_and_verify_with_idle_timeout(
            &[stall_url, good_url],
            &expected_sha,
            &temp_dir,
            &proxy,
            None,
            Duration::from_millis(250),
            move |ev| {
                if let DownloadEvent::Fallback { reason, .. } = ev {
                    events_cb.lock().expect("lock").push(reason);
                }
            },
        )
        .await
        .expect("should fail over after idle timeout");

        assert_eq!(fs::read(&result_path).expect("read"), payload);
        let reasons = events.lock().expect("lock");
        assert!(
            reasons.iter().any(|r| r.contains("空闲超时") && r.contains("已下载 5 字节")),
            "expected idle timeout reason with downloaded bytes, got: {reasons:?}"
        );
        let _ = fs::remove_file(&result_path);
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
