//! 提醒调度（旧 `services/notification.rs::start_scheduler`）。
//!
//! 循环（与旧版一致）：`sleep(STARTUP_DELAY)` → `catch_up_missed_repeats`（补发错过的重复提醒）→ 每到整分钟
//! `notification_kind` + `run_due`。查询、推进状态都在后台线程；Windows 的系统通知也在后台线程发。
//! 要在主线程做的事经通道交给前台并等它回话：
//! - 应用内通知要建窗口：窗口没建成返回 `Err`，core 就不推进这条提醒、下一分钟重试（与旧版 `send_app_notification`
//!   返回 `Err` 时一致）；
//! - macOS 的系统通知：授权或提交失败时改用应用内通知。
//!
//! 单条提醒出错只记日志，不影响同一轮的其它提醒（core `run_due` 负责）。

use std::time::SystemTime;

use gpui_kit::App;
use mini_todo_core::reminder::{self, NotificationKind, Reminder};

use crate::db::Db;
#[cfg(not(target_os = "macos"))]
use crate::services::notify;
use crate::windows::notification::{self, NotificationContent};

/// 要在前台（主线程）完成的投递
enum ForegroundJob {
    /// 打开应用内通知窗口
    OpenWindow(NotificationContent),
    /// macOS 系统通知
    #[cfg(target_os = "macos")]
    SystemNotification {
        tag: String,
        title: String,
        body: String,
    },
}

/// 交给前台执行的请求
struct ForegroundRequest {
    job: ForegroundJob,
    reply: async_channel::Sender<Result<(), String>>,
}

/// 把一项投递交给前台并阻塞等待结果（后台线程调用）
fn run_in_foreground(
    requests: &async_channel::Sender<ForegroundRequest>,
    job: ForegroundJob,
) -> Result<(), String> {
    let (reply, response) = async_channel::bounded(1);
    requests
        .send_blocking(ForegroundRequest { job, reply })
        .map_err(|_| "应用正在退出".to_string())?;
    response
        .recv_blocking()
        .map_err(|_| "应用正在退出".to_string())?
}

/// 发系统通知（Windows Toast / Linux：后台线程直接发，失败返回 `Err`）
#[cfg(not(target_os = "macos"))]
fn system_notification(
    _requests: &async_channel::Sender<ForegroundRequest>,
    reminder: &Reminder,
) -> Result<(), String> {
    notify::show_system_notification(&reminder.title, reminder.body())
}

/// 发系统通知（macOS：交给前台）。tag 按"待办 + 提醒时间"：同一次提醒重复投递时替换而不是叠两条，
/// 重复提醒的每一次各占一条
#[cfg(target_os = "macos")]
fn system_notification(
    requests: &async_channel::Sender<ForegroundRequest>,
    reminder: &Reminder,
) -> Result<(), String> {
    let result = run_in_foreground(
        requests,
        ForegroundJob::SystemNotification {
            tag: format!(
                "mini-todo-reminder-{}-{}",
                reminder.id,
                reminder.notify_at.as_deref().unwrap_or_default()
            ),
            title: reminder.title.clone(),
            body: reminder.body().to_string(),
        },
    );
    result.or_else(|err| {
        log::warn!("[notify] 系统通知不可用，改用应用内通知: {err}");
        run_in_foreground(
            requests,
            ForegroundJob::OpenWindow(NotificationContent::from(reminder)),
        )
    })
}

/// 发出一条提醒（后台线程调用；需要前台的投递阻塞等待前台的结果）
fn deliver(
    requests: &async_channel::Sender<ForegroundRequest>,
    kind: NotificationKind,
    reminder: &Reminder,
) -> Result<(), String> {
    match kind {
        NotificationKind::System => system_notification(requests, reminder),
        NotificationKind::App => run_in_foreground(
            requests,
            ForegroundJob::OpenWindow(NotificationContent::from(reminder)),
        ),
    }
}

/// 启动提醒调度（`run()` 里调用一次）
pub fn start(cx: &mut App) {
    let (requests, incoming) = async_channel::unbounded::<ForegroundRequest>();
    #[cfg(target_os = "macos")]
    crate::services::notify::install_delegate(cx);
    // 前台：打开通知窗口 / 发 macOS 系统通知
    cx.spawn(async move |cx| {
        while let Ok(request) = incoming.recv().await {
            #[cfg(all(target_os = "macos", debug_assertions))]
            let delivery = match &request.job {
                ForegroundJob::OpenWindow(_) => "app-window-opened",
                ForegroundJob::SystemNotification { .. } => "system-accepted",
            };
            let result = match request.job {
                ForegroundJob::OpenWindow(content) => cx.update(|cx| {
                    notification::open(cx, content)
                        .map(|_| ())
                        .ok_or_else(|| "创建通知窗口失败".to_string())
                }),
                #[cfg(target_os = "macos")]
                ForegroundJob::SystemNotification { tag, title, body } => {
                    crate::services::notify::show_system_notification(cx, &tag, &title, &body).await
                }
            };
            #[cfg(all(target_os = "macos", debug_assertions))]
            if result.is_ok() {
                log::info!("[notify] delivery={delivery}");
            }
            let _ = request.reply.send(result).await;
        }
    })
    .detach();

    let db = Db::get(cx);
    // 在独立 OS 线程运行提醒循环，避免 `recv_blocking()` / 阻塞 Toast 长期占用 GPUI 后台线程池
    if let Err(e) = std::thread::Builder::new()
        .name("reminder-scheduler".to_string())
        .spawn(move || {
            // 等待应用初始化完成
            std::thread::sleep(reminder::STARTUP_DELAY);
            if requests.is_closed() {
                return;
            }
            let kind = reminder::notification_kind(&db);
            if let Err(e) =
                reminder::catch_up_missed_repeats(&db, &mut |r| deliver(&requests, kind, r))
            {
                log::error!("[notify] 补发错过的重复提醒失败: {e}");
            }
            loop {
                std::thread::sleep(reminder::duration_until_next_minute(SystemTime::now()));
                if requests.is_closed() {
                    break;
                }
                // 每轮重新读取通知方式（设置里改了立即生效）
                let kind = reminder::notification_kind(&db);
                if let Err(e) = reminder::run_due(&db, &mut |r| deliver(&requests, kind, r)) {
                    log::error!("[notify] 通知检查失败: {e}");
                }
            }
        })
    {
        log::error!("[notify] 启动提醒调度线程失败: {e}");
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_notification_fallback_preserves_delivery_result() {
    let reminder = Reminder {
        id: 12,
        title: "提醒".into(),
        description: None,
        color: String::new(),
        list_id: None,
        repeat_enabled: false,
        repeat_type: None,
        repeat_interval: 1,
        repeat_weekdays: None,
        repeat_month_day: None,
        notify_at: None,
        notify_before: 0,
    };
    for (accepted, window_ok) in [(true, false), (false, true), (false, false)] {
        let (tx, rx) = async_channel::unbounded::<ForegroundRequest>();
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let mut opened = false;
                while let Ok(request) = rx.recv_blocking() {
                    let result = match request.job {
                        ForegroundJob::SystemNotification { .. } => {
                            accepted.then_some(()).ok_or("denied")
                        }
                        ForegroundJob::OpenWindow(content) => {
                            assert_eq!(content.todo_id, Some(12));
                            assert!(!opened);
                            opened = true;
                            window_ok.then_some(()).ok_or("window failed")
                        }
                    };
                    request
                        .reply
                        .send_blocking(result.map_err(String::from))
                        .unwrap();
                }
                opened
            });
            let result = system_notification(&tx, &reminder);
            drop(tx);
            assert_eq!(worker.join().unwrap(), !accepted);
            assert_eq!(result.is_ok(), accepted || window_ok);
        });
    }
}
