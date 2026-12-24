//! 字段组版本（契约 `.trellis/spec/backend/sync-protocol.md` §3.3.1）：排序、提醒各有自己的版本，与整条记录分开合并。
//!
//! 谁新谁旧只由共享 crate 的 `field_stamp` 判定（cloud 用同一份）；这里负责 PC 的记录与它之间的转换：取出字段组、
//! 本地改动后定新版本、盖章 / 读章、把合并的结论套回记录。

use crate::db::models::{SubTask, Todo};
use crate::db::time::{normalize_datetime, superseding, DefaultTime};
use mini_todo_protocol::field_stamp::{
    format_stamp, needs_upload, read_stamp, resolve_remind, resolve_sort, sort_content,
    RemindFields, Resolved, Side, REMIND_STAMP_KEY, SORT_STAMP_KEY,
};
use serde_json::{Map, Value};

/// 一条记录里的一个字段组。两个时间都已规范化：记录版本无法识别时为空串（最旧），字段组版本无法识别时当作没有
struct Group<T> {
    updated_at: String,
    at: Option<String>,
    value: T,
}

impl<T> Group<T> {
    fn new(updated_at: &str, at: Option<&str>, value: T) -> Self {
        let canonical = |raw: &str| normalize_datetime(raw, DefaultTime::StartOfDay);
        Self {
            updated_at: canonical(updated_at).unwrap_or_default(),
            at: at.and_then(canonical),
            value,
        }
    }

    fn side<V>(&self, value: V) -> Side<'_, V> {
        Side {
            updated_at: &self.updated_at,
            at: self.at.as_deref(),
            value,
        }
    }
}

impl Group<i64> {
    fn resolve(&self, theirs: &Self) -> Resolved {
        resolve_sort(self.side(self.value), theirs.side(theirs.value))
    }
}

impl Group<RemindFields> {
    fn resolve(&self, theirs: &Self) -> Resolved {
        resolve_remind(self.side(&self.value), theirs.side(&theirs.value))
    }
}

fn todo_sort(t: &Todo) -> Group<i64> {
    Group::new(
        &t.updated_at,
        t.sort_updated_at.as_deref(),
        t.sort_order.into(),
    )
}

fn subtask_sort(s: &SubTask) -> Group<i64> {
    Group::new(
        &s.updated_at,
        s.sort_updated_at.as_deref(),
        s.sort_order.into(),
    )
}

fn todo_remind(t: &Todo) -> Group<RemindFields> {
    Group::new(
        &t.updated_at,
        t.remind_updated_at.as_deref(),
        remind_fields(t),
    )
}

/// `notify_at` 能识别的转成规范时间，否则同一个时刻的两种写法会被当成改过
fn remind_fields(t: &Todo) -> RemindFields {
    let notify_at =
        |raw: &String| normalize_datetime(raw, DefaultTime::Notify).unwrap_or_else(|| raw.clone());
    RemindFields {
        notify_at: t.notify_at.as_ref().map(notify_at),
        notify_before: t.notify_before.into(),
        notified: t.notified,
        repeat_enabled: t.repeat_enabled,
        repeat_type: t.repeat_type.clone(),
        repeat_interval: t.repeat_interval.into(),
        repeat_weekdays: t.repeat_weekdays.clone(),
        repeat_month_day: t.repeat_month_day.map(Into::into),
    }
}

/// 总是整组一起搬，不会拼出"甲的时间 + 乙的重复规则"
fn copy_remind_fields(from: &Todo, to: &mut Todo) {
    to.notify_at = from.notify_at.clone();
    to.notify_before = from.notify_before;
    to.notified = from.notified;
    to.repeat_enabled = from.repeat_enabled;
    to.repeat_type = from.repeat_type.clone();
    to.repeat_interval = from.repeat_interval;
    to.repeat_weekdays = from.repeat_weekdays.clone();
    to.repeat_month_day = from.repeat_month_day;
}

// ============================================================================
// 本地改动
// ============================================================================

/// 本机改动之后一个字段组的版本（契约 §3.3.1「谁刷新什么」）
///
/// - 这组真的变了：严格晚于原来的版本
/// - 没变、但记录要换新版本（`edited`）：还没有版本的先定为改之前的记录版本，否则它会跟着记录一起"变新"
/// - 都不是：不动
fn version_after<T>(old: Group<T>, changed: bool, edited: bool, now: &str) -> Option<String> {
    let current = old
        .at
        .clone()
        .or_else(|| Some(old.updated_at).filter(|at| !at.is_empty()));
    if changed {
        Some(superseding(now, current.as_deref().unwrap_or("")))
    } else if edited {
        current
    } else {
        old.at
    }
}

/// 给改过的待办定版本：`new` 是在库里的旧行 `old` 上改出来的，版本都还是旧的。
///
/// 排序、提醒、归属各自真的变了才刷新各自的版本；`updated_at` 只在排序与归属之外还有变化时刷新——只挪了位置 / 只换了清单
/// 就刷新它的话，本机还没同步的旧标题、旧描述会跟着"变新"，盖掉别的设备刚改好的内容
pub(crate) fn settle_todo_versions(old: &Todo, new: &mut Todo, now: &str) {
    let remind_changed = remind_fields(new) != remind_fields(old);
    if !remind_changed {
        // 可能只是写法不同（空串与 NULL、时间的两种格式）：不算改过，留着原来的写法
        copy_remind_fields(old, new);
    }
    let edited = Todo {
        sort_order: old.sort_order,
        list_id: old.list_id,
        ..new.clone()
    } != *old;

    let sort_changed = new.sort_order != old.sort_order;
    new.sort_updated_at = version_after(todo_sort(old), sort_changed, edited, now);
    new.remind_updated_at = version_after(todo_remind(old), remind_changed, edited, now);
    if new.list_id != old.list_id {
        let previous = old.list_updated_at.as_deref().unwrap_or("");
        new.list_updated_at = Some(superseding(now, previous));
    }
    if edited {
        new.updated_at = superseding(now, &old.updated_at);
    }
}

/// 给改过的子任务定版本，规则同 [`settle_todo_versions`]（子任务只有排序一组）
pub(crate) fn settle_subtask_versions(old: &SubTask, new: &mut SubTask, now: &str) {
    let edited = SubTask {
        sort_order: old.sort_order,
        ..new.clone()
    } != *old;
    let sort_changed = new.sort_order != old.sort_order;
    new.sort_updated_at = version_after(subtask_sort(old), sort_changed, edited, now);
    if edited {
        new.updated_at = superseding(now, &old.updated_at);
    }
}

// ============================================================================
// 同步文档里的章
// ============================================================================

/// 有版本的字段组按现在的内容盖章；没有版本的不写这个键
fn write_stamp(record: &mut Map<String, Value>, key: &str, at: Option<&str>, content: &str) {
    if let Some(at) = at {
        record.insert(key.to_string(), Value::from(format_stamp(at, content)));
    }
}

/// 一条本地待办（含子任务）在上传文档里的样子
pub(crate) fn todo_to_value(t: &Todo) -> Option<Value> {
    let mut value = serde_json::to_value(t).ok()?;
    let record = value.as_object_mut()?;
    let sort = todo_sort(t);
    write_stamp(
        record,
        SORT_STAMP_KEY,
        sort.at.as_deref(),
        &sort_content(sort.value),
    );
    let remind = todo_remind(t);
    write_stamp(
        record,
        REMIND_STAMP_KEY,
        remind.at.as_deref(),
        &remind.value.content(),
    );
    let subtasks = record.get_mut("subtasks")?.as_array_mut()?;
    for (subtask, value) in t.subtasks.iter().zip(subtasks) {
        let sort = subtask_sort(subtask);
        write_stamp(
            value.as_object_mut()?,
            SORT_STAMP_KEY,
            sort.at.as_deref(),
            &sort_content(sort.value),
        );
    }
    Some(value)
}

fn stamp_of<'a>(record: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

/// 从远端待办的章读出两个字段组的版本（`t` 已从 `record` 解析并规范化）
pub(super) fn read_todo_stamps(t: &mut Todo, record: &Map<String, Value>) {
    t.sort_updated_at = read_stamp(
        stamp_of(record, SORT_STAMP_KEY),
        &sort_content(t.sort_order.into()),
        &t.updated_at,
    );
    t.remind_updated_at = read_stamp(
        stamp_of(record, REMIND_STAMP_KEY),
        &remind_fields(t).content(),
        &t.updated_at,
    );
}

/// 从远端子任务的章读出排序的版本，同 [`read_todo_stamps`]
pub(super) fn read_subtask_stamps(s: &mut SubTask, record: &Map<String, Value>) {
    s.sort_updated_at = read_stamp(
        stamp_of(record, SORT_STAMP_KEY),
        &sort_content(s.sort_order.into()),
        &s.updated_at,
    );
}

// ============================================================================
// 合并
// ============================================================================

/// 把 `ours` / `theirs` 的两个字段组分别解出来，覆盖到记录级胜出的 `winner`（两者之一）上
pub(super) fn merge_todo_groups(ours: &Todo, theirs: &Todo, winner: &Todo) -> Todo {
    let mut merged = winner.clone();
    let sort = todo_sort(ours).resolve(&todo_sort(theirs));
    merged.sort_order = if sort.theirs { theirs } else { ours }.sort_order;
    merged.sort_updated_at = sort.at;
    let remind = todo_remind(ours).resolve(&todo_remind(theirs));
    copy_remind_fields(if remind.theirs { theirs } else { ours }, &mut merged);
    merged.remind_updated_at = remind.at;
    merged
}

/// 子任务的字段组合并，同 [`merge_todo_groups`]
pub(super) fn merge_subtask_groups(ours: &SubTask, theirs: &SubTask, winner: &SubTask) -> SubTask {
    let mut merged = winner.clone();
    let sort = subtask_sort(ours).resolve(&subtask_sort(theirs));
    merged.sort_order = if sort.theirs { theirs } else { ours }.sort_order;
    merged.sort_updated_at = sort.at;
    merged
}

/// 两份待办除了字段组的版本之外是否相同（只有版本不同时照样要存，但界面上没有变化）
pub(super) fn same_todo_content(a: &Todo, b: &Todo) -> bool {
    Todo {
        sort_updated_at: b.sort_updated_at.clone(),
        remind_updated_at: b.remind_updated_at.clone(),
        ..a.clone()
    } == *b
}

/// 同 [`same_todo_content`]
pub(super) fn same_subtask_content(a: &SubTask, b: &SubTask) -> bool {
    SubTask {
        sort_updated_at: b.sort_updated_at.clone(),
        ..a.clone()
    } == *b
}

fn group_needs_upload<T: PartialEq>(ours: &Group<T>, remote: &Group<T>) -> bool {
    needs_upload(
        ours.at.as_deref(),
        &ours.value,
        remote.at.as_deref(),
        &remote.value,
    )
}

/// 上传文档里的待办（合并之后的）与远端那一版相比，字段组要不要补传
pub(crate) fn todo_groups_need_upload(ours: &Todo, remote: &Todo) -> bool {
    group_needs_upload(&todo_sort(ours), &todo_sort(remote))
        || group_needs_upload(&todo_remind(ours), &todo_remind(remote))
}

/// 同 [`todo_groups_need_upload`]
pub(crate) fn subtask_groups_need_upload(ours: &SubTask, remote: &SubTask) -> bool {
    group_needs_upload(&subtask_sort(ours), &subtask_sort(remote))
}

/// 严格晚于远端这一版的版本：没有章的那一版在合并里可能按它的记录版本算，两个时间都要超过
fn version_beating<T>(remote: &Group<T>, now: &str) -> String {
    let at = remote.at.as_deref().unwrap_or("");
    superseding(now, at.max(&remote.updated_at))
}

/// 强制推送：远端那一版会赢的字段组，把本机的版本推到它之后，本机的排序 / 提醒才会在各端胜出。返回有没有改
pub(super) fn outrank_todo_groups(ours: &mut Todo, remote: &Todo, now: &str) -> bool {
    let (sort, remind) = (todo_sort(remote), todo_remind(remote));
    let sort_loses = todo_sort(ours).resolve(&sort).theirs;
    let remind_loses = todo_remind(ours).resolve(&remind).theirs;
    if sort_loses {
        ours.sort_updated_at = Some(version_beating(&sort, now));
    }
    if remind_loses {
        ours.remind_updated_at = Some(version_beating(&remind, now));
    }
    sort_loses || remind_loses
}

/// 同 [`outrank_todo_groups`]
pub(super) fn outrank_subtask_groups(ours: &mut SubTask, remote: &SubTask, now: &str) -> bool {
    let sort = subtask_sort(remote);
    let loses = subtask_sort(ours).resolve(&sort).theirs;
    if loses {
        ours.sort_updated_at = Some(version_beating(&sort, now));
    }
    loses
}
