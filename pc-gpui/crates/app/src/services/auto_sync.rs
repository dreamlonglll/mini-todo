//! 自动同步定时器（旧 `MainView.startAutoSync` / `runAutoSync`，并对齐手机版与云端的近实时推送），基于 [`super::sync::run_sync`]：
//! - 周期轮询：间隔 `max(1, syncInterval || 15)` 分钟，`SyncMode::Smart { full: false }`（core 每第 10 轮自动无条件 GET）；
//! - 启动同步：自动同步开启时（应用启动或设置里刚从关闭切到开启）延迟 [`STARTUP_SYNC_DELAY`] 同步一次，避免抢占冷启动资源；
//! - 写后去抖：观察 `AppState.local_write_revision`，本地可同步数据写库成功后静默 [`WRITE_DEBOUNCE`]（最长攒 [`WRITE_MAX_DELAY`]）
//!   即自动推送一次；若触发时正在同步（手动同步或上一轮未结束），在 [`BUSY_RETRY_DELAY`] 后补推一次；
//! - 失败段只提示一次（`AppState.auto_sync_failing`），成功或手动同步成功后复位；"同步正在进行中"不算失败；
//!   提示显示在看得见的清单 / 日历窗口里（`services::notice`）；都看不见时先存着，任何一次同步成功后撤回（[`super::sync::run_sync`]）；
//! - 重叠调用只让最后一次生效（代次）：启动、设置窗口关闭、同步设置变化后都会重新 `start`。

use std::time::{Duration, Instant};

use gpui_kit::{App, Global, Subscription};
use mini_todo_core::sync::{self, SyncMode};

use super::notice;
use super::sync as sync_service;
use crate::db::spawn_db;
use crate::state::AppState;
use crate::ui::message::{self, MessageKind};

/// 开启自动同步后（启动 / 刚从关闭切到开启）首次同步前的短延迟，避开窗口初始化高峰
const STARTUP_SYNC_DELAY: Duration = Duration::from_secs(3);
/// 本地修改后静默多久再推送（连续编辑合并成一次同步）
const WRITE_DEBOUNCE: Duration = Duration::from_secs(3);
/// 持续连续修改时，从首次修改起最多攒多久就推送一次
const WRITE_MAX_DELAY: Duration = Duration::from_secs(15);
/// 同步正忙且存在未推送修改时的重试等待
const BUSY_RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Default)]
struct AutoSync {
    generation: u64,
    enabled: bool,
    write_observer: Option<Subscription>,
    last_write_rev: u64,
    dirty_since: Option<Instant>,
    debounce_generation: u64,
}

impl Global for AutoSync {}

/// 间隔（分钟）：`max(1, syncInterval || 15)`
pub fn interval_minutes(sync_interval: i32) -> u64 {
    let minutes = if sync_interval == 0 {
        15
    } else {
        sync_interval
    };
    minutes.max(1) as u64
}

/// 计算本地修改后的去抖等待时长：`min(debounce, max(0, max_delay - (now - dirty_since)))`
pub(crate) fn debounce_wait(
    now: Instant,
    dirty_since: Instant,
    debounce: Duration,
    max_delay: Duration,
) -> Duration {
    let elapsed = now.saturating_duration_since(dirty_since);
    let remaining = max_delay.saturating_sub(elapsed);
    debounce.min(remaining)
}

/// 按当前同步设置（重新）启动自动同步（`run()` 与设置窗口关闭后调用）
pub fn start(cx: &mut App) {
    ensure_write_observer(cx);
    let generation = {
        let global = cx.default_global::<AutoSync>();
        global.generation += 1;
        global.generation
    };
    let settings = spawn_db(cx, sync::get_settings);
    cx.spawn(async move |cx| {
        let settings = match settings.await {
            Ok(settings) => settings,
            Err(e) => {
                log::warn!("[sync] 读取同步设置失败，自动同步未启动: {e}");
                return;
            }
        };
        let enabled = settings.auto_sync && !settings.webdav_url.trim().is_empty();
        let (stale, should_startup_sync) = cx.update(|cx| {
            let global = cx.default_global::<AutoSync>();
            if global.generation != generation {
                return (true, false);
            }
            let was_enabled = global.enabled;
            global.enabled = enabled;
            if !enabled {
                global.dirty_since = None;
                global.debounce_generation += 1;
            }
            (false, enabled && !was_enabled)
        });
        if stale {
            return;
        }
        if !enabled {
            log::info!("[sync] 自动同步未开启");
            return;
        }
        let interval = Duration::from_secs(interval_minutes(settings.sync_interval) * 60);
        log::info!(
            "[sync] 自动同步每 {} 分钟一次（含启动同步与写后去抖推送）",
            interval.as_secs() / 60
        );
        if should_startup_sync {
            cx.background_executor().timer(STARTUP_SYNC_DELAY).await;
            if cx.update(|cx| cx.global::<AutoSync>().generation != generation) {
                return;
            }
            cx.update(run_auto_sync);
        }
        loop {
            cx.background_executor().timer(interval).await;
            if cx.update(|cx| cx.global::<AutoSync>().generation != generation) {
                break;
            }
            cx.update(run_auto_sync);
        }
    })
    .detach();
}

/// 停止自动同步（作废当前定时器与去抖推送）
pub fn stop(cx: &mut App) {
    let global = cx.default_global::<AutoSync>();
    global.generation += 1;
    global.enabled = false;
    global.dirty_since = None;
    global.debounce_generation += 1;
}

/// 观察 `AppState.local_write_revision`：可同步数据落库后去抖推送（只订阅一次）
fn ensure_write_observer(cx: &mut App) {
    if cx.default_global::<AutoSync>().write_observer.is_some() {
        return;
    }
    let state = AppState::global(cx);
    let initial_rev = state.read(cx).local_write_revision();
    let subscription = cx.observe(&state, |state, cx| {
        let rev = state.read(cx).local_write_revision();
        let should_schedule = {
            let global = cx.default_global::<AutoSync>();
            if global.last_write_rev == rev {
                false
            } else {
                global.last_write_rev = rev;
                global.enabled
            }
        };
        if should_schedule {
            cx.defer(schedule_write_sync);
        }
    });
    let global = cx.default_global::<AutoSync>();
    global.last_write_rev = initial_rev;
    global.write_observer = Some(subscription);
}

/// 本地可同步数据发生修改后安排去抖推送
fn schedule_write_sync(cx: &mut App) {
    let (wait, debounce_gen) = {
        let global = cx.default_global::<AutoSync>();
        if !global.enabled {
            return;
        }
        let now = Instant::now();
        let since = *global.dirty_since.get_or_insert(now);
        let wait = debounce_wait(now, since, WRITE_DEBOUNCE, WRITE_MAX_DELAY);
        global.debounce_generation += 1;
        (wait, global.debounce_generation)
    };
    spawn_debounced_sync(cx, wait, debounce_gen);
}

fn schedule_busy_retry(cx: &mut App, dirty_since: Instant) {
    let debounce_gen = {
        let global = cx.default_global::<AutoSync>();
        if !global.enabled {
            return;
        }
        global.dirty_since.get_or_insert(dirty_since);
        global.debounce_generation += 1;
        global.debounce_generation
    };
    spawn_debounced_sync(cx, BUSY_RETRY_DELAY, debounce_gen);
}

fn spawn_debounced_sync(cx: &mut App, wait: Duration, debounce_gen: u64) {
    cx.spawn(async move |cx| {
        if !wait.is_zero() {
            cx.background_executor().timer(wait).await;
        }
        cx.update(|cx| {
            let global = cx.default_global::<AutoSync>();
            if !global.enabled || global.debounce_generation != debounce_gen {
                return;
            }
            run_auto_sync(cx);
        });
    })
    .detach();
}

/// 自动同步的一次执行
fn run_auto_sync(cx: &mut App) {
    let dirty_since = {
        let global = cx.default_global::<AutoSync>();
        global.debounce_generation += 1;
        global.dirty_since.take()
    };
    if AppState::global(cx).read(cx).syncing {
        if let Some(since) = dirty_since {
            schedule_busy_retry(cx, since);
        }
        return;
    }
    let task = sync_service::run_sync(cx, SyncMode::Smart { full: false });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            let state = AppState::global(cx);
            match result {
                Ok(report) => {
                    state.update(cx, |state, _| state.auto_sync_failing = false);
                    if let Some(skipped) = sync_service::describe_skipped_records(&report) {
                        log::warn!("[sync] 自动同步: {skipped}");
                    }
                }
                Err(e) if sync_service::is_sync_busy_error(&e) => {
                    if let Some(since) = dirty_since {
                        schedule_busy_retry(cx, since);
                    }
                }
                Err(e) => {
                    let first = state.update(cx, |state, _| {
                        let first = !state.auto_sync_failing;
                        state.auto_sync_failing = true;
                        first
                    });
                    if first {
                        let detail = message::error_detail(&e);
                        let text = if detail.is_empty() {
                            "自动同步失败".to_string()
                        } else {
                            format!("自动同步失败：{detail}")
                        };
                        // 显示在看得见的清单 / 日历窗口里（以前固定在默认清单窗口，它隐藏时看不到）
                        notice::show_topic(
                            cx,
                            notice::Topic::AutoSyncFailed,
                            MessageKind::Error,
                            text,
                        );
                    }
                }
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_defaults_and_minimum() {
        assert_eq!(interval_minutes(0), 15);
        assert_eq!(interval_minutes(30), 30);
        assert_eq!(interval_minutes(-5), 1);
        assert_eq!(interval_minutes(1), 1);
    }

    #[test]
    fn debounce_wait_caps_at_max_delay() {
        let start = Instant::now();
        assert_eq!(
            debounce_wait(start, start, WRITE_DEBOUNCE, WRITE_MAX_DELAY),
            WRITE_DEBOUNCE
        );
        assert_eq!(
            debounce_wait(
                start + Duration::from_secs(13),
                start,
                WRITE_DEBOUNCE,
                WRITE_MAX_DELAY
            ),
            Duration::from_secs(2)
        );
        assert_eq!(
            debounce_wait(
                start + Duration::from_secs(20),
                start,
                WRITE_DEBOUNCE,
                WRITE_MAX_DELAY
            ),
            Duration::ZERO
        );
    }
}
