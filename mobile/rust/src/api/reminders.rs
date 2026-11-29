//! 提醒通知（手机版）。规则全在 core `reminder`（与 PC 同一套到期判断、重复推进、正文）。
//!
//! PC 是后台线程每分钟扫一次 `run_due`；手机进程随时会被杀，所以改成：
//! 1. [`upcoming_reminders`]：core 算出接下来的触发时刻，Dart 交给系统排程（AlarmManager），到点由系统弹出；
//! 2. [`settle_due_reminders`]：回到 App 时结算已到期的提醒（core `run_due`）——系统已经弹过的静默推进
//!    （重复 → 下一次，否则 `notified = 1`），没弹过的（例如别的设备同步来、触发时刻已过）返回给 Dart 立即补弹。
//!
//! core 的 `catch_up_missed_repeats`（PC 启动补发错过的重复提醒）选中的行是 `run_due` 选中的行的子集
//! （`notify_at <= now` 蕴含 `notify_at − 提前量 <= now`），这里只调 `run_due`。

use std::collections::HashSet;

use chrono::{Duration, Local};
use mini_todo_core::db::time::{format_canonical, parse_local_datetime_with, DefaultTime};
use mini_todo_core::reminder;
use mini_todo_core::Database;

use crate::state::db;

/// 一次提醒（排程用；结算返回的"要立即补弹"的也是它）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpcomingReminder {
    pub todo_id: i64,
    /// 通知标题（待办标题）
    pub title: String,
    /// 通知正文：描述，没有时为「待办事项提醒」（同 PC）
    pub body: String,
    /// 触发时刻 `YYYY-MM-DD HH:MM:SS`（本机墙钟）= 这一次的提醒时间 − 提前量
    pub fire_at: String,
}

/// 已经由系统弹出过的一次提醒：Dart 排过、触发时刻已过、系统里已经不再挂着的 (待办, 触发时刻)
pub struct ShownReminder {
    pub todo_id: i64,
    /// 排程时 [`UpcomingReminder::fire_at`] 的原值
    pub fire_at: String,
}

/// 往后看的天数上限（防止传入离谱的值）
const MAX_DAYS: u32 = 366;
/// 一次最多排的条数上限
const MAX_LIMIT: u32 = 500;
/// 结算时 `run_due` 最多跑几轮（见 [`settle`]）
const SETTLE_PASSES: usize = 8;

/// 接下来 `within_days` 天内要弹的提醒（按触发时刻排序，最多 `limit` 条）。纯读取
pub fn upcoming_reminders(within_days: u32, limit: u32) -> Result<Vec<UpcomingReminder>, String> {
    let now = Local::now().naive_local();
    let until = now + Duration::days(i64::from(within_days.clamp(1, MAX_DAYS)));
    Ok(
        reminder::upcoming(db()?, now, until, limit.min(MAX_LIMIT) as usize)?
            .into_iter()
            .map(|u| UpcomingReminder {
                todo_id: u.todo_id,
                title: u.title,
                body: u.body,
                fire_at: u.fire_at,
            })
            .collect(),
    )
}

/// 结算已到期的提醒（写库）：`shown` 里有的静默推进，其余到期的推进后返回给 Dart 立即补弹。
/// 同一条在一次结算里最多返回一次
pub fn settle_due_reminders(shown: Vec<ShownReminder>) -> Result<Vec<UpcomingReminder>, String> {
    settle(db()?, &shown)
}

/// [`settle_due_reminders`] 的实现（单测用内存库）。
///
/// `run_due` 一轮只推进一步：重复提醒带提前量、又隔了好几次才结算时，推进后的那一次可能也已经到点
/// （PC 下一分钟会再弹）。所以本轮有静默推进的话再跑一轮，直到没有可静默推进的为止：系统弹过的接着静默推进，
/// 没弹过的照常补弹。本轮已经补弹过的同一条不再补（交给 `run_due` 的"发送失败、下次重试"，下一次结算再看）。
fn settle(db: &Database, shown: &[ShownReminder]) -> Result<Vec<UpcomingReminder>, String> {
    let shown: HashSet<(i64, String)> = shown
        .iter()
        .filter_map(|s| {
            let at = parse_local_datetime_with(&s.fire_at, DefaultTime::Notify)?;
            Some((s.todo_id, format_canonical(&at)))
        })
        .collect();
    let mut to_show: Vec<UpcomingReminder> = Vec::new();
    let mut silent_total = 0usize;
    for _ in 0..SETTLE_PASSES {
        let mut silent = 0usize;
        reminder::run_due(db, &mut |r| {
            let fire_at = r.fire_time().map(|t| format_canonical(&t));
            if let Some(at) = &fire_at {
                if shown.contains(&(r.id, at.clone())) {
                    silent += 1;
                    return Ok(());
                }
            }
            if to_show.iter().any(|u| u.todo_id == r.id) {
                return Err("本次结算已经补发过这条提醒，下次再处理".to_string());
            }
            to_show.push(UpcomingReminder {
                todo_id: r.id,
                title: r.title.clone(),
                body: r.body().to_string(),
                fire_at: fire_at.unwrap_or_default(),
            });
            Ok(())
        })?;
        silent_total += silent;
        if silent == 0 {
            break;
        }
    }
    if silent_total > 0 || !to_show.is_empty() {
        log::info!(
            "[reminder] 结算到期提醒：系统已弹过、静默推进 {silent_total} 次，补弹 {} 条",
            to_show.len()
        );
    }
    Ok(to_show)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDateTime;

    fn canonical(t: NaiveDateTime) -> String {
        format_canonical(&t)
    }

    fn now() -> NaiveDateTime {
        Local::now().naive_local()
    }

    /// 插一条带提醒的待办；`repeat` 为 `Some("daily")` 等时开启重复
    fn insert(db: &Database, id: i64, notify_at: &str, before: i32, repeat: Option<&str>) {
        let (enabled, kind) = match repeat {
            Some(kind) => (1, format!("'{kind}'")),
            None => (0, "NULL".to_string()),
        };
        db.with_connection(|c| {
            c.execute(
                &format!(
                    "INSERT INTO todos (id, title, description, notify_at, notify_before,
                                        repeat_enabled, repeat_type, created_at, updated_at)
                     VALUES ({id}, '待办{id}', NULL, '{notify_at}', {before}, {enabled}, {kind},
                             '2026-01-01 00:00:00', '2026-01-01 00:00:00')"
                ),
                [],
            )
            .map(|_| ())
        })
        .unwrap();
    }

    fn state(db: &Database, id: i64) -> (String, bool) {
        db.with_connection(|c| {
            c.query_row(
                &format!("SELECT notify_at, notified FROM todos WHERE id = {id}"),
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)? != 0)),
            )
        })
        .unwrap()
    }

    fn shown(id: i64, fire_at: &str) -> ShownReminder {
        ShownReminder {
            todo_id: id,
            fire_at: fire_at.to_string(),
        }
    }

    #[test]
    fn shown_one_shot_reminders_are_marked_notified_silently() {
        let db = Database::new_in_memory().unwrap();
        let at = canonical(now() - Duration::minutes(10));
        insert(&db, 1, &at, 0, None);
        let due = settle(&db, &[shown(1, &at)]).unwrap();
        assert!(due.is_empty(), "系统已经弹过：不再补弹");
        assert_eq!(state(&db, 1), (at, true));
        assert!(settle(&db, &[]).unwrap().is_empty(), "已通知的不再选中");
    }

    #[test]
    fn unshown_due_reminders_are_returned_once_and_advanced() {
        let db = Database::new_in_memory().unwrap();
        let t = now();
        let at = canonical(t - Duration::minutes(3));
        // 提前 5 分钟：触发时刻 = 提醒时间 − 5 分钟
        insert(&db, 1, &at, 5, None);
        let fire = canonical(t - Duration::minutes(8));
        // 别的提醒（另一个时刻）弹过不算这一条的
        let due = settle(&db, &[shown(1, "2020-01-01 09:00:00")]).unwrap();
        assert_eq!(
            due,
            vec![UpcomingReminder {
                todo_id: 1,
                title: "待办1".into(),
                body: "待办事项提醒".into(),
                fire_at: fire.clone(),
            }]
        );
        assert!(state(&db, 1).1, "补弹后同 PC 标记已通知");
        assert!(settle(&db, &[]).unwrap().is_empty(), "不会重复补弹");
    }

    #[test]
    fn shown_repeats_advance_without_popping_again() {
        let db = Database::new_in_memory().unwrap();
        let at = canonical(now() - Duration::hours(1));
        insert(&db, 1, &at, 0, Some("daily"));
        // Dart 传来的是 T 格式也认（按规范格式比较）
        let due = settle(&db, &[shown(1, &at.replace(' ', "T"))]).unwrap();
        assert!(due.is_empty());
        let (next, notified) = state(&db, 1);
        assert!(!notified, "重复提醒推进到下一次");
        assert!(next > canonical(now()), "推进到明天：{next}");
    }

    /// 带提前量的每日提醒隔了一天才结算：第一轮推进出的"今天这一次"也已经到点。
    /// 系统弹过 → 接着静默推进到明天；没弹过 → 补弹今天这一次
    #[test]
    fn chained_due_occurrences_are_settled_in_one_go() {
        let base = now() + Duration::minutes(10) - Duration::days(1);
        let yesterday_fire = canonical(base - Duration::minutes(30));
        let today_fire = canonical(base + Duration::days(1) - Duration::minutes(30));
        let day_after = canonical(base + Duration::days(2));

        let db = Database::new_in_memory().unwrap();
        insert(&db, 1, &canonical(base), 30, Some("daily"));
        let due = settle(&db, &[shown(1, &yesterday_fire), shown(1, &today_fire)]).unwrap();
        assert!(due.is_empty(), "{due:?}");
        assert_eq!(state(&db, 1), (day_after.clone(), false));

        let db = Database::new_in_memory().unwrap();
        insert(&db, 1, &canonical(base), 30, Some("daily"));
        let due = settle(&db, &[shown(1, &yesterday_fire)]).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].fire_at, today_fire, "补弹的是今天这一次");
        assert_eq!(state(&db, 1), (day_after, false));
    }

    #[test]
    fn nothing_due_means_no_writes() {
        let db = Database::new_in_memory().unwrap();
        let at = canonical(now() + Duration::hours(2));
        insert(&db, 1, &at, 0, None);
        assert!(settle(&db, &[shown(1, &at)]).unwrap().is_empty());
        assert_eq!(state(&db, 1), (at, false), "没到点的不动");
    }
}
