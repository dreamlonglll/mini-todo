//! 未保存的修改：关窗、退出应用、所属清单被别处删除，都不直接丢。
//!
//! 会弄丢用户输入的窗口（编辑、子任务）实现 [`KeepsEdits`]，构造视图时 [`guard`] 登记一次。之后各处都只问这里，不认识具体窗口，
//! 以后加窗口只要登记就不会漏：
//!
//! | 时机 | 做什么 |
//! |---|---|
//! | 标题栏 X、「取消」、Esc、系统的关闭请求（Alt+F4 / macOS ⌘W） | 窗口自己的 [`KeepsEdits::request_close`]：有修改就弹「放弃修改」（[`confirm_discard`]），正在保存就不关 |
//! | 托盘「退出」、macOS ⌘Q / 应用菜单、「重启并更新」 | [`confirm_leave`]：有修改就把那个窗口带到前台问一次，选「放弃」才继续；正在保存的先等它存完 |
//! | 所属清单被别处删除（`services::block_windows`） | [`unsaved_under`]：子窗口里有修改就先不关清单窗口，等那个窗口关掉再关 |
//!
//! 管不到的：系统关机 / 注销，以及 macOS 上不经应用菜单的退出（程序坞右键「退出」、别的程序发来的退出请求）——GPUI 直接结束进程，
//! 没有可以拦的地方。

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, Context, SharedString, Window,
    WindowId,
};

use super::WindowManager;
use crate::platform;
use crate::ui::message_box::{self, BoxKind, ConfirmOptions};

/// 退出前最多等正在进行的保存多久；还没存完就当作没保存，问用户
const SAVING_WAIT: Duration = Duration::from_secs(3);
/// 等待时检查的间隔
const SAVING_POLL: Duration = Duration::from_millis(15);

/// 现在关掉窗口会不会丢东西
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edits {
    /// 没有未保存的修改
    Clean,
    Unsaved,
    /// 正在保存：存好了窗口自己关掉，没存好就留着
    Saving,
}

/// 会弄丢用户输入的窗口
pub trait KeepsEdits: Sized + 'static {
    /// 现在的状态（只看不动：清单被别处删除时在后台问，不能打断输入）
    fn edits(&self, cx: &App) -> Edits;

    /// 关窗 / 退出之前先收尾：失焦才提交的输入框（日期、时间、行内改名）按离开处理，收起弹出层
    fn settle(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// 用户要关这个窗口（标题栏 X、「取消」、Esc、系统的关闭请求）
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        close_or_confirm(self, window, cx);
    }
}

/// [`KeepsEdits::request_close`] 的默认做法：没有修改直接关，有就弹「放弃修改」，正在保存就不关
pub fn close_or_confirm<V: KeepsEdits>(view: &mut V, window: &mut Window, cx: &mut Context<V>) {
    view.settle(window, cx);
    match view.edits(cx) {
        Edits::Saving => {}
        Edits::Unsaved => confirm_discard(window, cx),
        Edits::Clean => platform::remove_window(window, cx),
    }
}

type WindowAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// 一个登记过的窗口（`WindowManager::guards`，窗口关闭时去掉）
#[derive(Clone)]
pub(super) struct Guard {
    handle: AnyWindowHandle,
    edits: Rc<dyn Fn(&App) -> Edits>,
    settle: WindowAction,
    request_close: WindowAction,
}

/// 登记窗口（构造视图时调用一次），并接管系统的关闭请求
pub fn guard<V: KeepsEdits>(window: &Window, cx: &mut Context<V>) {
    let view = cx.entity().downgrade();
    let guard = Guard {
        handle: window.window_handle(),
        edits: {
            let view = view.clone();
            Rc::new(move |cx: &App| {
                view.upgrade()
                    .map_or(Edits::Clean, |view| view.read(cx).edits(cx))
            })
        },
        settle: {
            let view = view.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |view, cx| view.settle(window, cx));
            })
        },
        request_close: Rc::new(move |window: &mut Window, cx: &mut App| {
            let closing = view.update(cx, |view, cx| view.request_close(window, cx));
            if closing.is_err() {
                platform::remove_window(window, cx);
            }
        }),
    };
    let close = guard.request_close.clone();
    // 一律返回 false：真的要关时由 `platform::remove_window` 关（macOS 要先清理响应链）
    window.on_window_should_close(cx, move |window, cx| {
        close(window, cx);
        false
    });
    let id = guard.handle.window_id();
    cx.update_global::<WindowManager, _>(|manager, _| {
        manager.guards.insert(id, guard);
    });
}

/// 用户要关 `window`（macOS ⌘W）：登记过的走它自己的关闭，其它直接关
pub fn request_close(window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let guard = cx.global::<WindowManager>().guards.get(&id).cloned();
    match guard {
        Some(guard) => (guard.request_close)(window, cx),
        None => platform::remove_window(window, cx),
    }
}

/// 「放弃修改」确认框：选「放弃」才关窗。已经弹着确认框时不叠第二个
fn confirm_discard(window: &mut Window, cx: &mut App) {
    if message_box::is_open(window, cx) {
        return;
    }
    message_box::confirm(
        window,
        cx,
        discard_options("有未保存的修改，确定放弃并关闭吗？"),
        |confirmed, window, cx| {
            if confirmed {
                platform::remove_window(window, cx);
            }
        },
    );
}

/// 「放弃修改」确认框的内容（放大编辑弹窗也用）
pub fn discard_options(message: impl Into<SharedString>) -> ConfirmOptions {
    ConfirmOptions::new("放弃修改", message)
        .confirm_text("放弃")
        .cancel_text("继续编辑")
        .kind(BoxKind::Warning)
}

/// `opener` 的子窗口（一路到最上面那个）里第一个还有修改没存好的
pub fn unsaved_under(cx: &App, opener: WindowId) -> Option<AnyWindowHandle> {
    let manager = cx.try_global::<WindowManager>()?;
    let mut current = opener;
    while let Some(child) = manager.modal_children.get(&current) {
        current = child.window_id();
        if let Some(guard) = manager.guards.get(&current)
            && (guard.edits)(cx) != Edits::Clean
        {
            return Some(guard.handle);
        }
    }
    None
}

// ----------------------------------------------------------------------
// 退出 / 更新重启之前
// ----------------------------------------------------------------------

/// 为什么要离开应用（只影响确认框的文案）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    Quit,
    /// 应用内更新的「重启并更新」
    Update,
}

/// 离开前的检查进行到哪了
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum LeaveCheck {
    #[default]
    Idle,
    /// 正在看有没有修改（可能在等保存）
    Checking,
    /// 正在这个窗口里问
    Asking(AnyWindowHandle),
}

fn set_leaving(cx: &mut App, check: LeaveCheck) {
    cx.update_global::<WindowManager, _>(|manager, _| manager.leaving = check);
}

/// 用户要退出应用（托盘「退出」、macOS ⌘Q / 应用菜单）
pub fn request_quit(cx: &mut App) {
    confirm_leave(cx, Leave::Quit, crate::db::quit_after_pending);
}

/// 离开应用（退出 / 更新重启）之前：没有未保存的修改就直接 `proceed`；有就把那个窗口带到前台问一次，选「放弃」才 `proceed`。
/// 上一次还没问完时再调用，只把问着的窗口带到前台
pub fn confirm_leave(cx: &mut App, reason: Leave, proceed: impl FnOnce(&mut App) + 'static) {
    match cx.global::<WindowManager>().leaving {
        LeaveCheck::Idle => {}
        LeaveCheck::Checking => return,
        LeaveCheck::Asking(window) => {
            let _ = cx.update_window(window, |_, window, cx| {
                platform::bring_to_front(window, cx);
            });
            return;
        }
    }
    set_leaving(cx, LeaveCheck::Checking);
    // 放到任务里做：调用方可能正在某个窗口的事件处理里，那个窗口这时查不了也问不了
    cx.spawn(async move |cx| {
        let deadline = Instant::now() + SAVING_WAIT;
        let mut proceed = Some(proceed);
        loop {
            let waited_out = Instant::now() >= deadline;
            let wait = cx.update(|cx| {
                if leave_step(&survey(cx), None, waited_out) == LeaveStep::Wait {
                    return true;
                }
                settle_all(cx);
                match leave_step(&survey(cx), cx.active_window(), waited_out) {
                    LeaveStep::Wait => return true,
                    LeaveStep::Proceed => {
                        set_leaving(cx, LeaveCheck::Idle);
                        if let Some(proceed) = proceed.take() {
                            proceed(cx);
                        }
                    }
                    LeaveStep::Ask { window, count } => {
                        if let Some(proceed) = proceed.take() {
                            ask(cx, window, leave_options(reason, count), proceed);
                        }
                    }
                }
                false
            });
            if !wait {
                return;
            }
            cx.background_executor().timer(SAVING_POLL).await;
        }
    })
    .detach();
}

/// 登记过的窗口（按打开的先后）
fn guards(cx: &App) -> Vec<Guard> {
    let mut guards: Vec<Guard> = cx
        .global::<WindowManager>()
        .guards
        .values()
        .cloned()
        .collect();
    guards.sort_by_key(|guard| guard.handle.window_id().as_u64());
    guards
}

/// 登记过的窗口现在的状态
fn survey(cx: &App) -> Vec<(AnyWindowHandle, Edits)> {
    guards(cx)
        .into_iter()
        .map(|guard| (guard.handle, (guard.edits)(cx)))
        .collect()
}

fn settle_all(cx: &mut App) {
    for guard in guards(cx) {
        let _ = cx.update_window(guard.handle, |_, window, cx| (guard.settle)(window, cx));
    }
}

/// 在 `unsaved` 上问要不要放弃；它上面还开着子窗口时在最上面那个里问（被遮住的窗口操作不了）。那里已经弹着别的确认框时只带到前台：
/// 先处理完那个，再退出时重新问
fn ask(
    cx: &mut App,
    unsaved: AnyWindowHandle,
    options: ConfirmOptions,
    proceed: impl FnOnce(&mut App) + 'static,
) {
    let target = topmost(unsaved, |window| {
        WindowManager::modal_child(cx, window.window_id())
    });
    let asked = cx.update_window(target, |_, window, cx| {
        platform::bring_to_front(window, cx);
        if message_box::is_open(window, cx) {
            return false;
        }
        message_box::confirm(window, cx, options, move |confirmed, _, cx| {
            set_leaving(cx, LeaveCheck::Idle);
            if confirmed {
                log::info!("[app] 用户放弃未保存的修改");
                proceed(cx);
            }
        });
        true
    });
    set_leaving(
        cx,
        match asked {
            Ok(true) => LeaveCheck::Asking(target),
            _ => LeaveCheck::Idle,
        },
    );
}

fn leave_options(reason: Leave, count: usize) -> ConfirmOptions {
    let what = if count > 1 {
        format!("有 {count} 个窗口里的修改还没有保存")
    } else {
        "有未保存的修改".to_string()
    };
    let (title, then, confirm) = match reason {
        Leave::Quit => ("退出应用", "退出后会丢失", "放弃并退出"),
        Leave::Update => ("重启并更新", "重启后会丢失", "放弃并更新"),
    };
    ConfirmOptions::new(title, format!("{what}，{then}。"))
        .confirm_text(confirm)
        .cancel_text("继续编辑")
        .kind(BoxKind::Warning)
}

// ----------------------------------------------------------------------
// 纯逻辑
// ----------------------------------------------------------------------

/// 离开前下一步做什么
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeaveStep<W> {
    /// 没有要丢的，直接走
    Proceed,
    /// 有窗口正在保存，等它存完
    Wait,
    /// 在 `window` 上问；`count` = 一共几个窗口有修改
    Ask { window: W, count: usize },
}

/// `windows` = 登记过的窗口与状态，`active` = 当前激活的窗口（它也有修改时就问它），`waited_out` = 已经等够了
fn leave_step<W: Copy + PartialEq>(
    windows: &[(W, Edits)],
    active: Option<W>,
    waited_out: bool,
) -> LeaveStep<W> {
    let kept: Vec<(W, Edits)> = windows
        .iter()
        .copied()
        .filter(|(_, edits)| *edits != Edits::Clean)
        .collect();
    if !waited_out && kept.iter().any(|(_, edits)| *edits == Edits::Saving) {
        return LeaveStep::Wait;
    }
    let count = kept.len();
    kept.iter()
        .find(|(window, _)| Some(*window) == active)
        .or(kept.first())
        .map_or(LeaveStep::Proceed, |(window, _)| LeaveStep::Ask {
            window: *window,
            count,
        })
}

/// 从 `window` 起沿着模态子窗口走到最上面那个
fn topmost<W: Copy>(window: W, child_of: impl Fn(W) -> Option<W>) -> W {
    let mut top = window;
    while let Some(child) = child_of(top) {
        top = child;
    }
    top
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_asks_only_when_something_would_be_lost() {
        assert_eq!(leave_step::<u8>(&[], None, false), LeaveStep::Proceed);
        assert_eq!(
            leave_step(&[(1, Edits::Clean), (2, Edits::Clean)], Some(1), false),
            LeaveStep::Proceed
        );
        assert_eq!(
            leave_step(&[(1, Edits::Clean), (2, Edits::Unsaved)], Some(1), false),
            LeaveStep::Ask {
                window: 2,
                count: 1
            }
        );
        // 几个窗口都有修改：只问一次，优先问正在用的那个
        let two = [(1, Edits::Unsaved), (2, Edits::Unsaved)];
        assert_eq!(
            leave_step(&two, Some(2), false),
            LeaveStep::Ask {
                window: 2,
                count: 2
            }
        );
        assert_eq!(
            leave_step(&two, None, false),
            LeaveStep::Ask {
                window: 1,
                count: 2
            }
        );
    }

    #[test]
    fn leaving_waits_for_a_running_save() {
        // 新建待办还在逐个写暂存的子任务：退出会把剩下的丢掉
        let windows = [(1, Edits::Saving), (2, Edits::Unsaved)];
        assert_eq!(leave_step(&windows, Some(2), false), LeaveStep::Wait);
        // 等太久（磁盘卡住）：当作没保存，问用户
        assert_eq!(
            leave_step(&[(1, Edits::Saving)], None, true),
            LeaveStep::Ask {
                window: 1,
                count: 1
            }
        );
    }

    #[test]
    fn the_question_goes_to_the_window_on_top() {
        // 清单 1 → 编辑 2 → 子任务 3；清单 4 → 编辑 5
        let child = |window: u8| match window {
            1 => Some(2),
            2 => Some(3),
            4 => Some(5),
            _ => None,
        };
        assert_eq!(topmost(2, child), 3, "编辑窗口被子任务窗口遮着");
        assert_eq!(topmost(3, child), 3);
        assert_eq!(topmost(5, child), 5);
    }

    #[test]
    fn leave_wording_names_the_action_and_the_number_of_windows() {
        let quit = leave_options(Leave::Quit, 1);
        assert_eq!(quit.message.as_ref(), "有未保存的修改，退出后会丢失。");
        assert_eq!(quit.confirm_text.as_ref(), "放弃并退出");
        assert_eq!(quit.cancel_text.as_ref(), "继续编辑");
        let update = leave_options(Leave::Update, 2);
        assert_eq!(
            update.message.as_ref(),
            "有 2 个窗口里的修改还没有保存，重启后会丢失。"
        );
        assert_eq!(update.confirm_text.as_ref(), "放弃并更新");
    }
}
