//! 进程级共享的通用阻塞 HTTP 客户端（节假日数据、版本更新检查等普通 GET 请求共用）。
//!
//! 避免每个模块各自构建 `reqwest::blocking::Client` 而反复拉起多套常驻 tokio runtime 线程。
//! WebDAV 同步客户端有特殊的 `Policy::none()`（禁止重定向）与大文件传输超时要求，继续在
//! [`super::webdav`] 独立维护。

use reqwest::blocking::{Client, Response};
use serde::de::DeserializeOwned;
use std::io::Read as _;
use std::sync::OnceLock;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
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
