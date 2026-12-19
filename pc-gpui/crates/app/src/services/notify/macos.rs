use std::{ptr::NonNull, time::Duration};

use block2::RcBlock;
use gpui_kit::{App, AsyncApp};
use objc2::{
    AnyThread, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus as Status, UNMutableNotificationContent,
    UNNotification, UNNotificationPresentationOptions as Presentation, UNNotificationRequest,
    UNNotificationSetting, UNNotificationSettings, UNNotificationSound,
    UNUserNotificationCenter as Center, UNUserNotificationCenterDelegate,
};

fn presentation_options() -> Presentation {
    Presentation::Banner | Presentation::List | Presentation::Sound
}

define_class!(
    // SAFETY: NSObject 无额外子类约束；回调可以在任意线程执行，不访问应用状态。
    #[unsafe(super(NSObject))]
    struct MiniTodoNotificationDelegate;

    unsafe impl NSObjectProtocol for MiniTodoNotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for MiniTodoNotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &Center,
            _notification: &UNNotification,
            completion: &block2::DynBlock<dyn Fn(Presentation)>,
        ) {
            completion.call((presentation_options(),));
        }
    }
);

// 通知中心只弱引用代理，强引用随 App 一起释放。
struct DelegateHandle {
    _delegate: Retained<MiniTodoNotificationDelegate>,
}
impl gpui_kit::Global for DelegateHandle {}

pub(crate) fn install_delegate(cx: &mut App) {
    let Ok(center) = center() else { return };
    // SAFETY: 使用 NSObject 的指定初始化方法，代理没有自定义字段。
    let delegate: Retained<MiniTodoNotificationDelegate> =
        unsafe { msg_send![MiniTodoNotificationDelegate::alloc(), init] };
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    cx.set_global(DelegateHandle {
        _delegate: delegate,
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Permission {
    Ask,
    Denied,
    Allowed,
    Unknown,
}

impl gpui_kit::Global for Permission {}

impl Permission {
    pub(crate) fn settings_warning(self, system: bool) -> Option<&'static str> {
        match self {
            Self::Denied if system => Some("macOS 通知已关闭，开启后将恢复系统通知。"),
            Self::Denied => Some("macOS 通知已关闭。"),
            Self::Ask if system => Some("尚未授权 macOS 通知，授权前将使用软件通知。"),
            Self::Unknown if system => Some("无法确认 macOS 通知权限，当前使用软件通知。"),
            _ => None,
        }
    }
}

pub(crate) fn open_notification_settings(cx: &App) {
    if objc2::available!(macos = 13.0) {
        let mut url =
            url::Url::parse("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
                .expect("valid macOS notification settings URL");
        // 隔离测试版有单独的 bundle id，不能写死为正式版。
        if let Some(id) = NSBundle::mainBundle().bundleIdentifier() {
            url.query_pairs_mut().append_pair("id", &id.to_string());
        }
        cx.open_url(url.as_str());
    } else {
        cx.open_url("file:///System/Library/PreferencePanes/Notifications.prefPane");
    }
}

// 设置窗口只读取状态，不触发授权弹框。
pub(crate) fn refresh_permission(cx: &mut App) {
    cx.spawn(async move |cx| {
        let result = match center() {
            Ok(center) => status(cx, &center).await,
            Err(err) => Err(err),
        };
        if let Err(err) = result {
            log::warn!("[notify] {err}");
            cx.update(|cx| cx.set_global(Permission::Unknown));
        }
    })
    .detach();
}

fn classify(status: Status) -> Permission {
    match status {
        Status::NotDetermined => Permission::Ask,
        Status::Denied => Permission::Denied,
        Status::Authorized | Status::Provisional | Status::Ephemeral => Permission::Allowed,
        _ => Permission::Unknown,
    }
}

fn center() -> Result<Retained<Center>, String> {
    // 裸二进制调用 currentNotificationCenter 会触发 Objective-C 异常。
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return Err("未从 .app 启动".into());
    }
    Ok(Center::currentNotificationCenter())
}

async fn status(cx: &AsyncApp, center: &Center) -> Result<Permission, String> {
    let (tx, rx) = async_channel::bounded(1);
    center.getNotificationSettingsWithCompletionHandler(&RcBlock::new(
        move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: 通知中心保证 settings 在回调期间有效，仅传出枚举值。
            let settings = unsafe { settings.as_ref() };
            let _ = tx.try_send((settings.authorizationStatus(), settings.soundSetting()));
        },
    ));
    let timer = cx.background_executor().timer(Duration::from_secs(5));
    let (raw, sound) = match futures::future::select(Box::pin(rx.recv()), Box::pin(timer)).await {
        futures::future::Either::Left((result, _)) => result.map_err(|_| "通知设置回调中断"),
        futures::future::Either::Right(_) => Err("读取通知设置超时"),
    }
    .inspect_err(|_| cx.update(|cx| cx.set_global(Permission::Unknown)))?;
    let name = match raw {
        Status::NotDetermined => "notDetermined",
        Status::Denied => "denied",
        Status::Authorized => "authorized",
        Status::Provisional => "provisional",
        Status::Ephemeral => "ephemeral",
        _ => "unknown",
    };
    let sound = match sound {
        UNNotificationSetting::Enabled => "enabled",
        UNNotificationSetting::Disabled => "disabled",
        UNNotificationSetting::NotSupported => "notSupported",
        _ => "unknown",
    };
    log::info!(
        "[notify] authorizationStatus={name} ({}) soundSetting={sound}",
        raw.0
    );
    let permission = classify(raw);
    cx.update(|cx| cx.set_global(permission));
    Ok(permission)
}

#[cfg(debug_assertions)]
pub fn inspect_and_quit(cx: &mut App) {
    cx.spawn(async move |cx| {
        let result = match center() {
            Ok(center) => status(cx, &center).await,
            Err(e) => Err(e),
        };
        if let Err(err) = result {
            log::error!("[notify] {err}");
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

// 已知的拒绝只在设置页提示；刚刚拒绝时才弹一次说明。
fn newly_denied(before: Permission, after: Permission) -> bool {
    before == Permission::Ask && after == Permission::Denied
}

pub fn prepare(cx: &mut App) {
    cx.spawn(async move |cx| match prepare_permission(cx).await {
        Ok(true) => cx.update(|cx| {
            crate::services::notice::show(
                cx,
                crate::ui::message::MessageKind::Warning,
                "macOS 通知已关闭，将使用软件通知。可在系统设置 → 通知中开启。",
            );
        }),
        Ok(false) => {}
        Err(err) => log::warn!("[notify] {err}"),
    })
    .detach();
}

fn check(permission: Permission) -> Result<(), String> {
    match permission {
        Permission::Allowed => Ok(()),
        Permission::Denied => Err("macOS 通知已关闭，可在系统设置 → 通知中开启".into()),
        Permission::Ask => Err("尚未决定是否允许通知".into()),
        Permission::Unknown => Err("无法识别 macOS 通知权限状态".into()),
    }
}

async fn prepare_permission(cx: &AsyncApp) -> Result<bool, String> {
    let center = center()?;
    let current = status(cx, &center).await?;
    if current != Permission::Ask {
        return Ok(false);
    }
    let (tx, rx) = async_channel::bounded(1);
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
        &RcBlock::new(move |granted: Bool, error: *mut NSError| {
            // SAFETY: 非空的 NSError 在回调期间有效。
            if let Some(error) = unsafe { error.as_ref() } {
                log::warn!(
                    "[notify] requestAuthorization failed: {} ({}, {})",
                    error.localizedDescription(),
                    error.domain(),
                    error.code()
                );
            } else {
                log::info!(
                    "[notify] requestAuthorization granted={}",
                    granted.as_bool()
                );
            }
            let _ = tx.try_send(());
        }),
    );
    // 不阻塞提醒调度；用户可以稍后再回应弹框。请求出错也重新读取，不能据此推断用户拒绝。
    rx.recv().await.map_err(|_| "授权回调中断")?;
    Ok(newly_denied(current, status(cx, &center).await?))
}

// 仅限制提交回调的等待时间。超时后调度器改用软件通知，迟到的回调不会再次推进提醒。
const SUBMISSION_TIMEOUT: Duration = Duration::from_secs(30);

async fn wait_for_submission(
    rx: async_channel::Receiver<Result<(), String>>,
    timeout: impl std::future::Future<Output = ()>,
) -> Result<(), String> {
    match futures::future::select(Box::pin(rx.recv()), Box::pin(timeout)).await {
        futures::future::Either::Left((result, _)) => result.map_err(|_| "通知提交回调中断")?,
        futures::future::Either::Right(_) => Err(format!(
            "系统通知提交超时（{} 秒），系统仍可能稍后显示通知",
            SUBMISSION_TIMEOUT.as_secs()
        )),
    }
}

fn reminder_content(title: &str, body: &str) -> Retained<UNMutableNotificationContent> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    content
}

pub async fn show_system_notification(
    cx: &AsyncApp,
    tag: &str,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let center = center()?;
    check(status(cx, &center).await?)?;
    let content = reminder_content(title, body);
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(tag),
        &content,
        None,
    );
    let (tx, rx) = async_channel::bounded(1);
    center.addNotificationRequest_withCompletionHandler(
        &request,
        Some(&RcBlock::new(move |error: *mut NSError| {
            // SAFETY: 非空的 NSError 在回调期间有效。
            let result = match unsafe { error.as_ref() } {
                Some(error) => Err(error.localizedDescription().to_string()),
                None => Ok(()),
            };
            let _ = tx.try_send(result);
        })),
    );
    wait_for_submission(rx, cx.background_executor().timer(SUBMISSION_TIMEOUT)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_requests_sound_in_background_and_foreground() {
        use objc2::ClassType as _;
        let _ = MiniTodoNotificationDelegate::class();
        assert!(reminder_content("提醒", "测试").sound().is_some());
        let options = presentation_options();
        assert!(options.contains(Presentation::Banner | Presentation::List | Presentation::Sound));
    }

    #[test]
    fn only_a_new_denial_shows_a_notice() {
        use Permission::*;
        assert!(newly_denied(Ask, Denied));
        assert!(!newly_denied(Denied, Denied));
        assert!(!newly_denied(Ask, Unknown));
        assert!(!newly_denied(Ask, Allowed));
        assert!(!newly_denied(Ask, Ask));
    }

    #[test]
    fn submission_timeout_ignores_late_callback_and_next_submission_can_succeed() {
        use futures::{executor::block_on, future};
        let (late, rx) = async_channel::bounded(1);
        let err = block_on(wait_for_submission(rx, future::ready(()))).unwrap_err();
        assert!(err.contains("超时"));
        assert!(late.try_send(Ok(())).is_err());

        let (tx, rx) = async_channel::bounded(1);
        tx.try_send(Ok(())).unwrap();
        assert_eq!(block_on(wait_for_submission(rx, future::pending())), Ok(()));
    }

    #[test]
    fn submission_errors_return_without_waiting_for_timeout() {
        use futures::{executor::block_on, future};
        let (tx, rx) = async_channel::bounded(1);
        tx.try_send(Err("rejected".into())).unwrap();
        assert_eq!(
            block_on(wait_for_submission(rx, future::pending())),
            Err("rejected".into())
        );
        let (tx, rx) = async_channel::bounded(1);
        drop(tx);
        assert!(block_on(wait_for_submission(rx, future::pending())).is_err());
    }

    #[test]
    fn settings_warning_matches_permission_and_preference() {
        assert!(
            Permission::Denied
                .settings_warning(true)
                .unwrap()
                .contains("恢复系统通知")
        );
        assert!(
            Permission::Denied
                .settings_warning(false)
                .unwrap()
                .contains("已关闭")
        );
        assert!(
            Permission::Ask
                .settings_warning(true)
                .unwrap()
                .contains("尚未授权")
        );
        assert!(
            Permission::Unknown
                .settings_warning(true)
                .unwrap()
                .contains("无法确认")
        );
        assert_eq!(Permission::Ask.settings_warning(false), None);
        assert_eq!(Permission::Allowed.settings_warning(true), None);
    }

    #[test]
    fn only_undecided_permission_can_prompt() {
        assert_eq!(classify(Status::NotDetermined), Permission::Ask);
        assert_eq!(classify(Status::Denied), Permission::Denied);
        assert_eq!(classify(Status(99)), Permission::Unknown);
        for status in [Status::NotDetermined, Status::Denied, Status(99)] {
            assert!(check(classify(status)).is_err());
        }
    }

    #[test]
    fn permitted_states_allow_delivery_without_prompt() {
        for status in [Status::Authorized, Status::Provisional, Status::Ephemeral] {
            assert_eq!(classify(status), Permission::Allowed);
            assert!(check(classify(status)).is_ok());
        }
    }
}
