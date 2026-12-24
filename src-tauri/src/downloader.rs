use std::error::Error as StdError;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::config::{resolve_proxy_url, ProxyConfig, ProxyMode};
use crate::error::{AppError, AppResult};

pub const CONNECT_TIMEOUT_SECS: u64 = 6;
pub const READ_TIMEOUT_SECS: u64 = 60;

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
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .read_timeout(Duration::from_secs(READ_TIMEOUT_SECS))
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
            stream_http_and_hash(&client, url, &tmp_path, proxy, cancel_rx.as_ref(), &on_event).await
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
                    "SHA-256 校验不匹配（期望 {}，实际 {}），已销毁临时文件",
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

async fn stream_http_and_hash<F>(
    client: &reqwest::Client,
    url: &str,
    tmp_path: &Path,
    proxy: &ProxyConfig,
    cancel_rx: Option<&watch::Receiver<bool>>,
    on_event: &F,
) -> AppResult<(String, u64)>
where
    F: Fn(DownloadEvent) + Send + Sync,
{
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| AppError::Network(format!("请求失败: {}", format_reqwest_error(&e, proxy))))?;

    if !resp.status().is_success() {
        return Err(AppError::Network(format!(
            "服务器返回异常状态码 HTTP {}",
            resp.status().as_u16()
        )));
    }

    if let Some(content_type) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        if content_type.to_ascii_lowercase().contains("text/html") {
            return Err(AppError::Network(format!(
                "镜像返回了 HTML 误导/错误页 (Content-Type: {content_type})"
            )));
        }
    }

    let total_bytes = resp.content_length();
    let mut dst = File::create(tmp_path)?;
    let mut hasher = Sha256::new();
    let mut stream = resp.bytes_stream();
    let mut downloaded = 0u64;
    let mut last_reported_pct = -1.0f64;
    let mut last_reported_bytes = 0u64;

    while let Some(chunk_res) = stream.next().await {
        if cancel_rx.is_some_and(|rx| *rx.borrow()) {
            return Err(AppError::Conflict("任务已取消".to_string()));
        }
        let chunk = chunk_res
            .map_err(|e| AppError::Network(format!("读取流失败: {}", format_reqwest_error(&e, proxy))))?;
        dst.write_all(&chunk)?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;

        let percent = total_bytes
            .filter(|t| *t > 0)
            .map(|t| ((downloaded as f64 / t as f64) * 1000.0).round() / 10.0)
            .unwrap_or(0.0);

        let should_emit = match total_bytes {
            Some(_) => percent - last_reported_pct >= 1.0 || total_bytes == Some(downloaded),
            None => downloaded - last_reported_bytes >= 256 * 1024,
        };
        if should_emit {
            last_reported_pct = percent;
            last_reported_bytes = downloaded;
            on_event(DownloadEvent::Progress {
                downloaded_bytes: downloaded,
                total_bytes,
                percent,
            });
        }
    }

    dst.flush()?;
    Ok((hex::encode(hasher.finalize()), downloaded))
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
}
