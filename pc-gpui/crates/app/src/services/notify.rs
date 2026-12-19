//! 系统通知（旧 `tauri-plugin-notification`：Windows 上同样是 `tauri-winrt-notification` 发 Toast）。
//!
//! 标题 = 待办标题，正文 = 描述或 `待办事项提醒`。
//!
//! - Windows：notify-rust 发 Toast，AppUserModelID 与 `set_app_identity` 相同的 [`crate::APP_IDENTIFIER`]（安装包的开始菜单
//!   快捷方式登记了它，Toast 归属到 Mini Todo）。发送失败返回 `Err`：调度器据此不推进提醒状态，下一分钟重试。
//!   阻塞调用，只在后台线程用。Linux 同样走 notify-rust（只用于 CI）。
//! - macOS：直接调用 `UNUserNotificationCenter`（`notify/macos.rs`），通知归属 `.app` 的 bundle id
//!   `com.tauri-app.mini-todo`（与 2.5.0 mac 版相同，用户给旧版的通知授权 / 显示设置沿用）。不用 notify-rust：它在 mac 上走
//!   已弃用的 `NSUserNotificationCenter`，不设 `set_application` 时以 Finder 的名义显示，设了也要靠替换 `NSBundle` 方法冒充身份。
//!   也不用 GPUI 的 `show_system_notification`：它请求授权后不等结果就投递（授权框出现前的那条会被丢掉）、不带提示音、
//!   拿不到投递结果（授权被拒时提醒照样被当成已投递）。
//!   - 在前台调用（参数是 `AsyncApp`；调度器经 channel 交给前台，见 `scheduler.rs`）
//!   - 只在从 `.app` 启动时可用：没有 bundle id 时 `currentNotificationCenter` 会抛 ObjC 异常让进程退出，`center()` 先拦下返回
//!     `Err`，调度器改用应用内通知（`cargo run` 的裸二进制就是这样）
//!   - 未签名的 `.app` 会被系统拒绝授权，发布包至少要 ad-hoc 签名
//!   - 只在 `notDetermined` 时请求授权，时机是启动时（通知方式为系统通知）与设置里切到系统通知时；到点投递只检查权限，
//!     没有权限、提交失败或超时都返回 `Err`，调度器本次改用应用内通知（两者都失败才不推进、下一分钟重试）
//!   - 系统接受请求不代表用户看到了横幅（例如专注模式）；提交超时后系统仍可能稍后显示，与应用内通知重复一次
//!   - 通知中心的代理（`willPresent` 返回横幅 + 列表 + 声音，应用在前台时也显示、出声）在 `scheduler::start` 里装。
//!     GPUI 的系统通知接口（`App::show_system_notification` / `dismiss_system_notification` / `on_system_notification_response`）
//!     第一次调用时会把代理换成 GPUI 自己的（没有声音），所以应用里不要再调用它们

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
