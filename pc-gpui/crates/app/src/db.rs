//! 数据库全局句柄与"后台执行阻塞的 core 调用"帮助函数。
//!
//! core 的函数全部阻塞（SQLite / 文件 / 网络），一律放 `background_executor` 执行，结果回前台。
//!
//! ```ignore
//! let task = db::spawn_db(cx, move |db| mini_todo_core::todo::get(db, id));
//! cx.spawn(async move |this, cx| {
//!     let todo = task.await?;               // Result<Todo, String>
//!     this.update(cx, |this, cx| { this.todo = Some(todo); cx.notify(); })
//! }).detach();
//! ```
//!
//! 退出进程一律走 [`quit_after_pending`]：后台线程随进程退出被直接结束，正在执行的写事务来不及提交（下次打开回滚），
//! 所以先等已发起的 [`spawn_db`] / [`spawn_db_arc`] 调用跑完再 `cx.quit()`。用户点的退出先经 `windows::unsaved::request_quit`
//! （检查有没有未保存的修改），再到这里。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{App, Global, Task};
use mini_todo_core::Database;

/// 已发起、还没结束的 [`spawn_db`] / [`spawn_db_arc`] 调用数（排队中的也算）
static PENDING: AtomicUsize = AtomicUsize::new(0);

/// 退出前最多等多久（正常的写库是毫秒级；超时照样退出，只记警告）
const QUIT_WAIT: Duration = Duration::from_secs(3);
/// 等待时检查的间隔
const QUIT_POLL: Duration = Duration::from_millis(15);

/// 计数守卫：建出来时 +1，随后台任务一起结束（跑完，或任务没开始就被丢弃）时 -1
struct PendingGuard;

impl PendingGuard {
    fn new() -> Self {
        PENDING.fetch_add(1, Ordering::SeqCst);
        PendingGuard
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        PENDING.fetch_sub(1, Ordering::SeqCst);
    }
}

fn pending() -> usize {
    PENDING.load(Ordering::SeqCst)
}

/// 进程内唯一的数据库（core 的 `Database` 内部是 `Mutex<Connection>`）
#[derive(Clone)]
pub struct Db(pub Arc<Database>);

impl Global for Db {}

impl Db {
    pub fn init(cx: &mut App, database: Arc<Database>) {
        cx.set_global(Db(database));
    }

    /// 取数据库（`Arc` 克隆，可以带进后台任务）
    pub fn get(cx: &App) -> Arc<Database> {
        cx.global::<Db>().0.clone()
    }
}

/// 在后台线程池执行阻塞的 core 调用，返回前台可 `await` 的任务。
///
/// `Task` 被 drop 即取消（后台闭包已开始执行时会跑完，但结果被丢弃）；不关心结果时 `.detach()`。
pub fn spawn_db<T, F>(cx: &App, f: F) -> Task<Result<T, String>>
where
    T: Send + 'static,
    F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
{
    let db = Db::get(cx);
    let guard = PendingGuard::new();
    cx.background_executor().spawn(async move {
        let _guard = guard;
        f(&db)
    })
}

/// 同 [`spawn_db`]，但闭包拿到 `Arc<Database>`（需要再传给 core 的 `watch` 之类函数时用）
pub fn spawn_db_arc<T, F>(cx: &App, f: F) -> Task<Result<T, String>>
where
    T: Send + 'static,
    F: FnOnce(Arc<Database>) -> Result<T, String> + Send + 'static,
{
    let db = Db::get(cx);
    let guard = PendingGuard::new();
    cx.background_executor().spawn(async move {
        let _guard = guard;
        f(db)
    })
}

/// 退出进程（`windows::unsaved::request_quit`、Linux 关掉最后一个窗口）：先等已发起的 [`spawn_db`] / [`spawn_db_arc`] 调用
/// 跑完（最多 [`QUIT_WAIT`]），再 `cx.quit()`。关窗时的几何 / 隐藏属性就是这样在退出前写进库的。
/// 不等 [`spawn_io`]（WebDAV 同步等可能很久；同步是单事务，被打断下次重来）
pub fn quit_after_pending(cx: &mut App) {
    cx.spawn(async move |cx| {
        wait_pending_db(cx).await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// 静默升级重启前调用：先等已发起的 [`spawn_db`] / [`spawn_db_arc`] 写库完成（最多 [`QUIT_WAIT`]），
/// 再在后台执行 `before_quit`（如拉起静默更新进程）；只有 `before_quit` 返回 `Ok(())` 时才退出应用，
/// 返回 `Err` 时把错误交回 `on_error`、应用保持运行。
pub fn wait_pending_then_quit(
    cx: &mut App,
    before_quit: impl FnOnce() -> Result<(), String> + Send + 'static,
    on_error: impl FnOnce(String, &mut App) + 'static,
) {
    cx.spawn(async move |cx| {
        wait_pending_db(cx).await;
        let result = cx
            .background_executor()
            .spawn(async move { before_quit() })
            .await;
        cx.update(|cx| match result {
            Ok(()) => cx.quit(),
            Err(err) => on_error(err, cx),
        });
    })
    .detach();
}

async fn wait_pending_db(cx: &gpui_kit::AsyncApp) {
    let deadline = Instant::now() + QUIT_WAIT;
    while pending() > 0 && Instant::now() < deadline {
        cx.background_executor().timer(QUIT_POLL).await;
    }
    let left = pending();
    if left > 0 {
        log::warn!("[app] 退出时还有 {left} 个数据库操作没完成（已等 {QUIT_WAIT:?}）");
    }
}

/// 在独立命名的 OS 线程执行长耗时阻塞 I/O（网络请求、WebDAV 同步、大目录清理等），
/// 避免占满 GPUI `background_executor` 的共享工作线程池。
pub fn spawn_io<T, F>(cx: &App, name: &'static str, f: F) -> Task<Result<T, String>>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err(format!("后台任务 {name} 异常中止")));
            let _ = tx.send_blocking(result);
        });
    cx.background_executor().spawn(async move {
        if let Err(e) = spawned {
            return Err(format!("启动后台线程 {name} 失败: {e}"));
        }
        rx.recv()
            .await
            .unwrap_or_else(|_| Err(format!("后台线程 {name} 未返回结果")))
    })
}

/// 同 [`spawn_io`]，并把全局数据库句柄传给闭包。
pub fn spawn_io_db<T, F>(cx: &App, name: &'static str, f: F) -> Task<Result<T, String>>
where
    T: Send + 'static,
    F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
{
    let db = Db::get(cx);
    spawn_io(cx, name, move || f(&db))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 守卫随任务结束归还计数（任务跑完、或排队中被丢弃都一样）：退出时等的就是这个数归零。
    /// 别的测试不会并行建守卫（app 的单测里没有 `App`），所以可以直接比较全局计数
    #[test]
    fn pending_guard_counts_until_dropped() {
        let before = pending();
        let a = PendingGuard::new();
        let b = PendingGuard::new();
        assert_eq!(pending(), before + 2);
        drop(a);
        assert_eq!(pending(), before + 1);
        let moved = std::thread::spawn(move || drop(b));
        moved.join().unwrap();
        assert_eq!(pending(), before);
    }
}
