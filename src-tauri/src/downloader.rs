use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::config::{resolve_proxy_url, ProxyConfig, ProxyMode};
use crate::error::{AppError, AppResult};

pub const CONNECT_TIMEOUT_SECS: u64 = 4;
pub const READ_TIMEOUT_SECS: u64 = 60;

/// Expands official GitHub URLs in `mirrors` by inserting `<prefix><url>` right
/// before each `https://github.com/` or `https://objects.githubusercontent.com/`
/// entry, preserving caller priority order and deduplicating.
pub fn expand_mirrors_with_github_prefix(mirrors: &[String], prefix: Option<&str>) -> Vec<String> {
    let normalized_prefix = prefix
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.ends_with('/') {
                s.to_string()
            } else {
                format!("{s}/")
            }
        });

    let mut out = Vec::with_capacity(mirrors.len() * 2);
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
        if let Some(ref pref) = normalized_prefix {
            let lower = url.to_ascii_lowercase();
            let is_github = lower.starts_with("https://github.com/")
                || lower.starts_with("https://objects.githubusercontent.com/");
            if is_github && !lower.starts_with(&pref.to_ascii_lowercase()) {
                push_unique(&mut out, format!("{pref}{url}"));
            }
        }
        push_unique(&mut out, url.to_string());
    }

    out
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
                Err(err) => errors.push(format!("{url}: 读取响应失败 ({err})")),
            },
            Ok(resp) => {
                errors.push(format!("{url}: HTTP {}", resp.status().as_u16()));
            }
            Err(err) => {
                errors.push(format!("{url}: {err}"));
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
            stream_http_and_hash(&client, url, &tmp_path, cancel_rx.as_ref(), &on_event).await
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
        .map_err(|e| AppError::Network(format!("请求失败: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::Network(format!(
            "服务器返回异常状态码 HTTP {}",
            resp.status().as_u16()
        )));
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
        let chunk = chunk_res.map_err(|e| AppError::Network(format!("读取流失败: {e}")))?;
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

    async fn spawn_one_shot_http(status_line: &'static str, body: Vec<u8>) -> String {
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
                    "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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
}
