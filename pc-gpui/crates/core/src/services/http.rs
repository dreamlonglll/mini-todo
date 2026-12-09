//! 进程级共享的通用阻塞 HTTP 客户端（节假日数据、版本更新检查等普通 GET 请求共用），
//! 以及桌面端应用内更新所需的受信任流式下载与 SHA-256 校验工具。
//!
//! 避免每个模块各自构建 `reqwest::blocking::Client` 而反复拉起多套常驻 tokio runtime 线程。
//! WebDAV 同步客户端有特殊的 `Policy::none()`（禁止重定向）与大文件传输超时要求，继续在
//! [`super::webdav`] 独立维护。

use mini_todo_protocol::crypto::Sha256Hasher;
use reqwest::blocking::{Client, Response};
use reqwest::redirect::Policy;
use reqwest::Url;
use serde::de::DeserializeOwned;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次更新包下载最长耗时上限（10 分钟，防止慢速网络下中断）
const DOWNLOAD_TOTAL_TIMEOUT: Duration = Duration::from_secs(600);
const TRUSTED_TEXT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REDIRECTS: usize = 5;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const PROGRESS_THROTTLE: Duration = Duration::from_millis(80);
/// 通用文本 / JSON 响应体上限（16 MiB），防止异常响应撑爆内存
const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;

/// 进程级复用的通用 HTTP 客户端（允许跟随重定向）
pub fn shared_client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                .user_agent(concat!("mini-todo/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// 进程级复用的安全下载客户端（禁用自动重定向，由调用方逐跳校验协议不降级）
fn download_client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
                .timeout(DOWNLOAD_TOTAL_TIMEOUT)
                .redirect(Policy::none())
                .user_agent(concat!("mini-todo/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|e| format!("创建下载 HTTP 客户端失败: {}", e))
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn read_limited_bytes(resp: Response, max_bytes: u64) -> Result<Vec<u8>, String> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes {
            return Err(format!("响应过大（{} 字节）", len));
        }
    }
    let mut out = Vec::new();
    resp.take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| format!("读取响应失败: {}", e))?;
    if out.len() as u64 > max_bytes {
        return Err("响应过大".to_string());
    }
    Ok(out)
}

/// 发起 GET 并解析 JSON 响应（带连接 / 总超时与响应体大小上限）
pub fn get_json<T: DeserializeOwned>(url: &str, accept: Option<&str>) -> Result<T, String> {
    let client = shared_client()?;
    let mut req = client.get(url);
    if let Some(accept) = accept {
        req = req.header("Accept", accept);
    }
    let resp = req.send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = read_limited_bytes(resp, MAX_RESPONSE_BYTES)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("解析 JSON 失败: {}", e))
}

/// 发起 GET 并以 UTF-8 文本返回响应（带连接 / 总超时与响应体大小上限）
pub fn get_text(url: &str, accept: Option<&str>) -> Result<String, String> {
    let client = shared_client()?;
    let mut req = client.get(url);
    if let Some(accept) = accept {
        req = req.header("Accept", accept);
    }
    let resp = req.send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = read_limited_bytes(resp, MAX_RESPONSE_BYTES)?;
    String::from_utf8(bytes).map_err(|e| format!("响应不是有效 UTF-8 文本: {}", e))
}

fn is_localhost_http(parsed: &Url) -> bool {
    parsed.scheme() == "http"
        && parsed
            .host_str()
            .map(|h| h.eq_ignore_ascii_case("127.0.0.1") || h.eq_ignore_ascii_case("localhost"))
            .unwrap_or(false)
}

/// 是否为受信任的 GitHub 官方更新地址（仅放行 HTTPS + GitHub 官方域；测试时可选放行本机回环 HTTP）
pub fn is_trusted_github_url(url: &str, allow_insecure_localhost: bool) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if allow_insecure_localhost && is_localhost_http(&parsed) {
        return true;
    }
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    host == "github.com"
        || host == "api.github.com"
        || host == "githubusercontent.com"
        || host.ends_with(".githubusercontent.com")
}

/// 重定向后的下载地址是否满足传输安全要求（禁止从 HTTPS 降级到 HTTP）
pub fn is_safe_download_redirect_url(url: &str, allow_insecure_localhost: bool) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if parsed.scheme() == "https" && parsed.host_str().is_some_and(|h| !h.is_empty()) {
        return true;
    }
    allow_insecure_localhost && is_localhost_http(&parsed)
}

fn get_following_safe_redirects(
    initial_url: &str,
    accept: Option<&str>,
    timeout: Option<Duration>,
    allow_insecure_localhost: bool,
) -> Result<Response, String> {
    if !is_trusted_github_url(initial_url, allow_insecure_localhost) {
        return Err(format!("不支持的更新地址：{}", initial_url));
    }
    let mut current = Url::parse(initial_url).map_err(|e| format!("更新地址格式无效: {}", e))?;
    let client = download_client()?;

    for _hop in 0..=MAX_REDIRECTS {
        let mut req = client.get(current.clone());
        if let Some(accept) = accept {
            req = req.header("Accept", accept);
        }
        if let Some(timeout) = timeout {
            req = req.timeout(timeout);
        }
        let resp = req.send().map_err(|e| e.to_string())?;
        let status = resp.status();
        if status.is_redirection() {
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("服务器重定向缺少 Location 头（HTTP {}）", status))?;
            let next = current
                .join(location)
                .map_err(|e| format!("重定向地址无效: {}", e))?;
            if !is_safe_download_redirect_url(next.as_str(), allow_insecure_localhost) {
                return Err(format!("已拦截不安全的重定向地址：{}", next));
            }
            current = next;
            continue;
        }
        if !status.is_success() {
            return Err(format!("HTTP {}", status));
        }
        return Ok(resp);
    }
    Err("重定向次数过多".to_string())
}

/// 发起受信任 GitHub 地址的 GET 并读取 UTF-8 文本（手动校验重定向，禁止 HTTPS 降级）
pub fn get_text_trusted(
    url: &str,
    accept: Option<&str>,
    allow_insecure_localhost: bool,
) -> Result<String, String> {
    let resp = get_following_safe_redirects(
        url,
        accept,
        Some(TRUSTED_TEXT_TIMEOUT),
        allow_insecure_localhost,
    )?;
    let bytes = read_limited_bytes(resp, MAX_RESPONSE_BYTES)?;
    String::from_utf8(bytes).map_err(|e| format!("响应不是有效 UTF-8 文本: {}", e))
}

/// 流式下载完成后的文件信息
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedFile {
    pub bytes: u64,
    /// 64 位小写十六进制 SHA-256 摘要
    pub sha256_hex: String,
}

/// 流式下载错误
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// 用户主动取消下载
    Cancelled,
    /// 网络、安全校验或磁盘 I/O 失败
    Failed(String),
}

impl DownloadError {
    pub fn into_message(self) -> String {
        match self {
            DownloadError::Cancelled => "已取消下载".to_string(),
            DownloadError::Failed(msg) => msg,
        }
    }
}

/// 从受信任的 GitHub 地址流式下载文件到 `dest_path`，边下边算 SHA-256 并上报进度；
/// 失败或取消时自动删除临时目标文件。
pub fn download_file_with_sha256<F>(
    url: &str,
    dest_path: &Path,
    max_bytes: u64,
    cancel: &AtomicBool,
    allow_insecure_localhost: bool,
    mut on_progress: F,
) -> Result<DownloadedFile, DownloadError>
where
    F: FnMut(u64, Option<u64>),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| DownloadError::Failed(format!("创建下载目录失败: {}", e)))?;
    }

    let mut resp = get_following_safe_redirects(url, None, None, allow_insecure_localhost)
        .map_err(DownloadError::Failed)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }

    let total = resp.content_length();
    if let Some(len) = total {
        if len > max_bytes {
            return Err(DownloadError::Failed(format!(
                "安装包过大（{} 字节，超过上限）",
                len
            )));
        }
    }

    let mut file = File::create(dest_path)
        .map_err(|e| DownloadError::Failed(format!("创建临时下载文件失败: {}", e)))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut received: u64 = 0;
    let mut last_notify = Instant::now();
    on_progress(0, total);

    let outcome: Result<(), DownloadError> = (|| {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(DownloadError::Cancelled);
            }
            let n = resp
                .read(&mut buf)
                .map_err(|e| DownloadError::Failed(format!("读取下载流失败: {}", e)))?;
            if n == 0 {
                break;
            }
            received = received.saturating_add(n as u64);
            if received > max_bytes {
                return Err(DownloadError::Failed("安装包大小超过上限".to_string()));
            }
            file.write_all(&buf[..n])
                .map_err(|e| DownloadError::Failed(format!("写入下载文件失败: {}", e)))?;
            hasher.update(&buf[..n]);
            if last_notify.elapsed() >= PROGRESS_THROTTLE {
                last_notify = Instant::now();
                on_progress(received, total);
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        file.flush()
            .map_err(|e| DownloadError::Failed(format!("刷新下载文件失败: {}", e)))?;
        Ok(())
    })();

    drop(file);
    if let Err(err) = outcome {
        let _ = std::fs::remove_file(dest_path);
        return Err(err);
    }

    on_progress(received, total);
    Ok(DownloadedFile {
        bytes: received,
        sha256_hex: hasher.finish_hex(),
    })
}

/// 流式计算本地文件的大小与 SHA-256（64 位小写十六进制）
pub fn sha256_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = File::open(path).map_err(|e| format!("打开文件失败: {}", e))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut total: u64 = 0;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取文件失败: {}", e))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        hasher.update(&buf[..n]);
    }
    Ok((total, hasher.finish_hex()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    #[test]
    fn trusted_github_url_and_redirect_checks() {
        assert!(is_trusted_github_url(
            "https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.2/a.exe",
            false
        ));
        assert!(is_trusted_github_url(
            "https://api.github.com/repos/dreamlonglll/mini-todo/releases/latest",
            false
        ));
        assert!(is_trusted_github_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo",
            false
        ));
        assert!(!is_trusted_github_url(
            "http://github.com/dreamlonglll/mini-todo",
            false
        ));
        assert!(!is_trusted_github_url(
            "https://evil.example.com/a.exe",
            false
        ));
        assert!(!is_trusted_github_url("https://notgithub.com/a.exe", false));
        assert!(!is_trusted_github_url("http://127.0.0.1:8080/a.exe", false));
        assert!(is_trusted_github_url("http://127.0.0.1:8080/a.exe", true));

        // 重定向放行 HTTPS CDN，拦截 HTTP 降级
        assert!(is_safe_download_redirect_url(
            "https://release-assets.githubusercontent.com/file",
            false
        ));
        assert!(!is_safe_download_redirect_url(
            "http://release-assets.githubusercontent.com/file",
            false
        ));
        assert!(!is_safe_download_redirect_url(
            "file:///C:/Windows/System32/calc.exe",
            true
        ));
    }

    #[test]
    fn streaming_download_computes_sha256_and_handles_redirects() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let payload = b"mini-todo installer payload 0123456789".repeat(2048);
        let expected_len = payload.len() as u64;
        let expected_sha = {
            let mut h = Sha256Hasher::new();
            h.update(&payload);
            h.finish_hex()
        };
        let payload_clone = payload.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();

        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let req = server.recv().unwrap();
                hits_clone.fetch_add(1, Ordering::SeqCst);
                if req.url() == "/start" {
                    let resp = tiny_http::Response::empty(302)
                        .with_header(tiny_http::Header::from_bytes("Location", "/final").unwrap());
                    let _ = req.respond(resp);
                } else {
                    let resp = tiny_http::Response::from_data(payload_clone.clone())
                        .with_chunked_threshold(usize::MAX);
                    let _ = req.respond(resp);
                }
            }
        });

        let dir = std::env::temp_dir().join(format!("mini-todo-http-test-{}", std::process::id()));
        let dest = dir.join("setup.exe.part");
        let cancel = AtomicBool::new(false);
        let mut progress_points = Vec::new();
        let info = download_file_with_sha256(
            &format!("http://{}/start", addr),
            &dest,
            10 * 1024 * 1024,
            &cancel,
            true,
            |received, total| progress_points.push((received, total)),
        )
        .unwrap();

        handle.join().unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(info.bytes, expected_len);
        assert_eq!(info.sha256_hex, expected_sha);
        assert_eq!(
            progress_points.first().copied(),
            Some((0, Some(expected_len)))
        );
        assert_eq!(
            progress_points.last().copied(),
            Some((expected_len, Some(expected_len)))
        );

        let (file_bytes, file_sha) = sha256_file(&dest).unwrap();
        assert_eq!(file_bytes, expected_len);
        assert_eq!(file_sha, expected_sha);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_cancel_deletes_temp_file() {
        let dir =
            std::env::temp_dir().join(format!("mini-todo-http-cancel-{}", std::process::id()));
        let dest = dir.join("cancelled.part");
        let cancel = AtomicBool::new(true);
        let err = download_file_with_sha256(
            "http://127.0.0.1:9/ignored",
            &dest,
            1024,
            &cancel,
            true,
            |_, _| {},
        )
        .unwrap_err();
        assert_eq!(err, DownloadError::Cancelled);
        assert!(!dest.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
