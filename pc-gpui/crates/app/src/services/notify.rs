//! 系统通知（旧 `tauri-plugin-notification`：Windows 上同样是 `tauri-winrt-notification` 发 Toast）。
//!
//! 标题 = 待办标题，正文 = 描述或 `待办事项提醒`。
//!
//! - Windows：notify-rust 发 Toast，AppUserModelID 与 `set_app_identity` 相同的 [`crate::APP_IDENTIFIER`]（安装包的开始菜单
//!   快捷方式登记了它，Toast 归属到 Mini Todo）。发送失败返回 `Err`：调度器据此不推进提醒状态，下一分钟重试。
//!   阻塞调用，只在后台线程用。Linux 同样走 notify-rust（只用于 CI）。
//! - macOS：直接调用通知中心，前台和后台均请求系统默认提示音。
//!   系统接受请求不代表用户看到了横幅（例如专注模式）。

/// 发一条系统通知（Windows Toast / Linux）。阻塞调用，只在后台线程用
#[cfg(not(target_os = "macos"))]
pub fn show_system_notification(title: &str, body: &str) -> Result<(), String> {
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body);
    #[cfg(windows)]
    notification.app_id(crate::APP_IDENTIFIER);
    #[cfg(not(windows))]
    notification.appname(crate::APP_NAME);
    notification.show().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
