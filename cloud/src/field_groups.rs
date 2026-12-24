//! 排序与提醒的字段组版本（同步契约 §3.3.1）：从记录 JSON 里读出这两组字段和它们的版本，合并、盖章、写回。
//!
//! 哪一边新只由共享 crate `mini_todo_protocol::field_stamp` 判定（PC 用的是同一份），这里只管 JSON ⇄ 字段。
//! `data_json` 里的 `sortStamp` / `remindStamp` 就是同步文档里的章；读取口径必须与 PC 的 `Todo` / `SubTask` 反序列化一致
//! （`pc-gpui/crates/core/src/db/models.rs`），否则两端算出的内容对不上，章会被误判成"盖章之后又被改过"。

use chrono::NaiveTime;
use chrono_tz::Tz;
use mini_todo_protocol::field_stamp::{
    format_stamp, needs_upload, read_stamp, resolve_remind, resolve_sort, sort_content,
    RemindFields, Resolved, Side, REMIND_STAMP_KEY, SORT_STAMP_KEY,
};
use serde_json::{json, Map, Value};

use crate::time::{bump_updated_at, normalize_datetime};

/// 一组字段现在的内容与版本。`at = None`：没有版本，跟着记录的 `updatedAt` 走。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Group<T> {
    value: T,
    at: Option<String>,
}

/// 一条记录的两组字段。某组为 `None`：读不出来（类型不对、`updatedAt` 无法识别——PC 会把整条记录当作无法识别），
/// 不参与合并；子任务没有提醒，那一组总是 `None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldGroups {
    updated_at: String,
    sort: Option<Group<i64>>,
    remind: Option<Group<RemindFields>>,
}

impl FieldGroups {
    /// `updated_at` 是记录的版本（任意可识别的写法；无法识别视为空串 = 最旧）。
    pub fn of(obj: &Map<String, Value>, is_todo: bool, updated_at: &str, tz: Tz) -> Self {
        let updated_at = normalize_datetime(updated_at, tz, NaiveTime::MIN).unwrap_or_default();
        if updated_at.is_empty() {
            return Self::default();
        }
        let stamp = |key: &str, content: &str| {
            read_stamp(obj.get(key).and_then(Value::as_str), content, &updated_at)
        };
        let sort = sort_order(obj).map(|value| Group {
            at: stamp(SORT_STAMP_KEY, &sort_content(value)),
            value,
        });
        let remind = remind_fields(obj, tz)
            .filter(|_| is_todo)
            .map(|value| Group {
                at: stamp(REMIND_STAMP_KEY, &value.content()),
                value,
            });
        FieldGroups {
            updated_at,
            sort,
            remind,
        }
    }

    /// 不是 JSON 对象的记录：只有版本，两组都读不出。
    pub fn unreadable(updated_at: &str, tz: Tz) -> Self {
        FieldGroups {
            updated_at: normalize_datetime(updated_at, tz, NaiveTime::MIN).unwrap_or_default(),
            ..Self::default()
        }
    }

    /// 规范化后的记录版本（空串 = 无法识别）。
    pub fn updated_at(&self) -> &str {
        &self.updated_at
    }

    /// 合并两个版本：各组分别判定。只有一侧读得出时取它。
    pub fn merge(&self, theirs: &Self) -> Self {
        FieldGroups {
            sort: merge_group(
                self,
                theirs,
                |g| g.sort.as_ref(),
                |ours, theirs| resolve_sort(by_value(ours), by_value(theirs)),
            ),
            remind: merge_group(self, theirs, |g| g.remind.as_ref(), resolve_remind),
            updated_at: self.updated_at.clone().max(theirs.updated_at.clone()),
        }
    }

    /// 合并的结果是 `self` 时，远端那一版要不要补传：内容不同、版本更旧，或读不出来（PC 会跳过那条记录）。
    pub fn missing_from(&self, remote: &Self) -> bool {
        fn behind<T: PartialEq>(merged: Option<&Group<T>>, remote: Option<&Group<T>>) -> bool {
            match (merged, remote) {
                (Some(m), Some(r)) => {
                    needs_upload(m.at.as_deref(), &m.value, r.at.as_deref(), &r.value)
                }
                (Some(_), None) => true,
                // 两侧都读不出：补传了还是读不出，会一直重推
                (None, _) => false,
            }
        }
        behind(self.sort.as_ref(), remote.sort.as_ref())
            || behind(self.remind.as_ref(), remote.remind.as_ref())
    }

    /// 把两组写进记录 JSON 并盖章；没有版本就去掉章。字段内容本来就一样时不碰，保留原来的写法。
    pub fn write_to(&self, obj: &mut Map<String, Value>, tz: Tz) {
        if let Some(Group { value, at }) = &self.sort {
            if sort_order(obj) != Some(*value) {
                obj.insert("sortOrder".into(), json!(value));
            }
            set_stamp(obj, SORT_STAMP_KEY, at.as_deref(), &sort_content(*value));
        }
        if let Some(Group { value, at }) = &self.remind {
            if remind_fields(obj, tz).as_ref() != Some(value) {
                for (key, v) in [
                    ("notifyAt", json!(value.notify_at)),
                    ("notifyBefore", json!(value.notify_before)),
                    ("notified", json!(value.notified)),
                    ("repeatEnabled", json!(value.repeat_enabled)),
                    ("repeatType", json!(value.repeat_type)),
                    ("repeatInterval", json!(value.repeat_interval)),
                    ("repeatWeekdays", json!(value.repeat_weekdays)),
                    ("repeatMonthDay", json!(value.repeat_month_day)),
                ] {
                    obj.insert(key.into(), v);
                }
            }
            set_stamp(obj, REMIND_STAMP_KEY, at.as_deref(), &value.content());
        }
    }

    /// 本地改写记录之后重新盖章：`self` 是改之前的样子，`obj` 是改好的记录、版本为 `updated_at`。
    ///
    /// - 值真的变了的组：版本严格递增（没有版本时从记录改之前的版本算起）
    /// - 没变的组：版本不动；没有版本而记录版本往前走了，就定为记录**改之前**的版本，免得旧内容跟着变新
    pub fn restamp(
        &self,
        obj: &mut Map<String, Value>,
        is_todo: bool,
        updated_at: &str,
        now: &str,
        tz: Tz,
    ) {
        let mut next = Self::of(obj, is_todo, updated_at, tz);
        let bumped = next.updated_at != self.updated_at;
        if let Some(g) = &mut next.sort {
            g.at = self.next_version(self.sort.as_ref(), &g.value, bumped, now, tz);
        }
        if let Some(g) = &mut next.remind {
            g.at = self.next_version(self.remind.as_ref(), &g.value, bumped, now, tz);
        }
        next.write_to(obj, tz);
    }

    fn next_version<T: PartialEq>(
        &self,
        before: Option<&Group<T>>,
        value: &T,
        record_bumped: bool,
        now: &str,
        tz: Tz,
    ) -> Option<String> {
        let at = before.and_then(|g| g.at.clone());
        if before.is_some_and(|g| g.value == *value) {
            at.or_else(|| record_bumped.then(|| self.updated_at.clone()))
        } else {
            Some(bump_updated_at(
                now,
                &[at.as_deref().unwrap_or(&self.updated_at)],
                tz,
            ))
        }
    }
}

/// 新建的记录：两组的版本 = 新建时刻。
pub fn stamp_new_record(obj: &mut Map<String, Value>, is_todo: bool, created_at: &str, tz: Tz) {
    let mut groups = FieldGroups::of(obj, is_todo, created_at, tz);
    let at = Some(groups.updated_at.clone());
    if let Some(g) = &mut groups.sort {
        g.at.clone_from(&at);
    }
    if let Some(g) = &mut groups.remind {
        g.at = at;
    }
    groups.write_to(obj, tz);
}

/// 章只在各端之间传，不出现在 API 响应里：客户端会把读到的记录整条写回来。
pub fn strip_stamps(obj: &mut Map<String, Value>) {
    obj.remove(SORT_STAMP_KEY);
    obj.remove(REMIND_STAMP_KEY);
}

fn merge_group<T: Clone>(
    ours: &FieldGroups,
    theirs: &FieldGroups,
    group: impl Fn(&FieldGroups) -> Option<&Group<T>>,
    resolve: impl Fn(Side<'_, &T>, Side<'_, &T>) -> Resolved,
) -> Option<Group<T>> {
    let (o, t) = match (group(ours), group(theirs)) {
        (Some(o), Some(t)) => (o, t),
        (Some(only), None) => return Some(carry(only, ours, theirs)),
        (None, Some(only)) => return Some(carry(only, theirs, ours)),
        (None, None) => return None,
    };
    fn side<'a, T>(record: &'a FieldGroups, group: &'a Group<T>) -> Side<'a, &'a T> {
        Side {
            updated_at: &record.updated_at,
            at: group.at.as_deref(),
            value: &group.value,
        }
    }
    let resolved = resolve(side(ours, o), side(theirs, t));
    Some(Group {
        value: if resolved.theirs { &t.value } else { &o.value }.clone(),
        at: resolved.at,
    })
}

/// 只有 `from` 读得出这一组：取它。记录是另一侧（更新）的，没有版本的组要先定为 `from` 的记录版本，
/// 否则这份旧内容会跟着那边的 `updatedAt` 变新。
fn carry<T: Clone>(group: &Group<T>, from: &FieldGroups, other: &FieldGroups) -> Group<T> {
    let mut group = group.clone();
    if group.at.is_none() && other.updated_at > from.updated_at {
        group.at = Some(from.updated_at.clone());
    }
    group
}

fn by_value<'a>(side: Side<'a, &i64>) -> Side<'a, i64> {
    Side {
        updated_at: side.updated_at,
        at: side.at,
        value: *side.value,
    }
}

fn set_stamp(obj: &mut Map<String, Value>, key: &str, at: Option<&str>, content: &str) {
    match at {
        Some(at) => {
            obj.insert(key.into(), json!(format_stamp(at, content)));
        }
        None => {
            obj.remove(key);
        }
    }
}

// ---- 读取口径 = PC 模型的 serde：缺失取默认值；`null` 只有 `Option` 字段收；类型 / 范围不对 → 读不出 ----

/// i32 字段（PC 的整数字段都是 i32，小数与超范围的都反序列化失败）。
fn int(v: &Value) -> Option<i64> {
    v.as_i64().filter(|n| i32::try_from(*n).is_ok())
}

fn int_or(obj: &Map<String, Value>, key: &str, default: i64) -> Option<i64> {
    obj.get(key).map_or(Some(default), int)
}

fn flag(obj: &Map<String, Value>, key: &str) -> Option<bool> {
    obj.get(key).map_or(Some(false), Value::as_bool)
}

/// `Option<T>` 字段：缺失 / `null` → `Some(None)`；读不出 → `None`。
fn optional<T>(
    obj: &Map<String, Value>,
    key: &str,
    read: impl Fn(&Value) -> Option<T>,
) -> Option<Option<T>> {
    match obj.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(v) => read(v).map(Some),
    }
}

fn sort_order(obj: &Map<String, Value>) -> Option<i64> {
    int_or(obj, "sortOrder", 0)
}

fn remind_fields(obj: &Map<String, Value>, tz: Tz) -> Option<RemindFields> {
    let text = |v: &Value| v.as_str().map(str::to_string);
    let notify_at = match optional(obj, "notifyAt", text)? {
        Some(raw) if !raw.trim().is_empty() => {
            let default_time = crate::model::TimeField::NotifyAt.default_time();
            Some(normalize_datetime(&raw, tz, default_time)?)
        }
        _ => None,
    };
    Some(RemindFields {
        notify_at,
        notify_before: int_or(obj, "notifyBefore", 0)?,
        notified: flag(obj, "notified")?,
        repeat_enabled: flag(obj, "repeatEnabled")?,
        repeat_type: optional(obj, "repeatType", text)?,
        repeat_interval: int_or(obj, "repeatInterval", 1)?,
        repeat_weekdays: optional(obj, "repeatWeekdays", text)?,
        repeat_month_day: optional(obj, "repeatMonthDay", int)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: &str = "2026-12-24 09:00:00";
    const T1: &str = "2026-12-24 10:00:00";
    const T2: &str = "2026-12-24 11:00:00";

    fn tz() -> Tz {
        "Asia/Shanghai".parse().unwrap()
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn todo(v: Value, updated_at: &str) -> FieldGroups {
        FieldGroups::of(&obj(v), true, updated_at, tz())
    }

    /// core `db/models.rs` 的 `Todo` 里这两组字段的反序列化属性，照抄；改了那边要同步改这里。
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PcTodo {
        notify_at: Option<String>,
        #[serde(default)]
        notify_before: i32,
        #[serde(default)]
        notified: bool,
        #[serde(default)]
        sort_order: i32,
        #[serde(default)]
        repeat_enabled: bool,
        #[serde(default)]
        repeat_type: Option<String>,
        #[serde(default = "one")]
        repeat_interval: i32,
        #[serde(default)]
        repeat_weekdays: Option<String>,
        #[serde(default)]
        repeat_month_day: Option<i32>,
    }

    fn one() -> i32 {
        1
    }

    /// PC 合并远端时读到的内容（`parse.rs` 的 `normalize_todo`：空白的提醒时间 = 没有，无法识别 = 整条作废）。
    fn pc_contents(v: &Value) -> Option<(String, String)> {
        let t: PcTodo = serde_json::from_value(v.clone()).ok()?;
        let nine = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
        let notify_at = match t.notify_at.filter(|s| !s.trim().is_empty()) {
            Some(s) => Some(normalize_datetime(&s, tz(), nine)?),
            None => None,
        };
        let remind = RemindFields {
            notify_at,
            notify_before: t.notify_before.into(),
            notified: t.notified,
            repeat_enabled: t.repeat_enabled,
            repeat_type: t.repeat_type,
            repeat_interval: t.repeat_interval.into(),
            repeat_weekdays: t.repeat_weekdays,
            repeat_month_day: t.repeat_month_day.map(i64::from),
        };
        Some((sort_content(t.sort_order.into()), remind.content()))
    }

    /// 任意一个字段取各种写法时，云端从 JSON 读出的内容都与 PC 模型逐字一致；PC 读不出的云端也读不出。
    #[test]
    fn contents_match_the_pc_model_for_every_json_shape() {
        let values = [
            json!(null),
            json!(true),
            json!(false),
            json!(0),
            json!(-3),
            json!(15),
            json!(2.0),
            json!(1.5),
            json!(3_000_000_000_i64),
            json!(""),
            json!("  "),
            json!("weekly"),
            json!("1,3,5"),
            json!("2026-12-25"),
            json!("2026-12-25T18:00"),
            json!("2026-12-25 18:00:00"),
            json!("2026-12-25T10:00:00Z"),
            json!([1]),
            json!({}),
        ];
        let base = json!({
            "notifyAt": "2026-12-25 09:00:00", "notifyBefore": 5, "notified": true, "sortOrder": 7,
            "repeatEnabled": true, "repeatType": "daily", "repeatInterval": 2,
            "repeatWeekdays": "1,2", "repeatMonthDay": 31
        });
        let mut samples = vec![json!({}), base.clone()];
        for key in base.as_object().unwrap().keys() {
            let mut missing = base.clone();
            missing.as_object_mut().unwrap().remove(key);
            samples.push(missing);
            for v in &values {
                let mut sample = base.clone();
                sample[key] = v.clone();
                samples.push(sample);
            }
        }
        let mut readable = 0;
        for sample in &samples {
            let o = obj(sample.clone());
            let ours = sort_order(&o)
                .zip(remind_fields(&o, tz()))
                .map(|(sort, remind)| (sort_content(sort), remind.content()));
            assert_eq!(ours, pc_contents(sample), "{}", sample);
            readable += usize::from(ours.is_some());
        }
        assert!(readable > 40, "样例大多读不出就测不到什么: {}", readable);

        // 固定样例：缺字段的记录 = PC 模型的默认值
        assert_eq!(
            remind_fields(&obj(json!({})), tz()).unwrap().content(),
            "|0|0|0||1||"
        );
        let full = remind_fields(&obj(base), tz()).unwrap();
        assert_eq!(full.content(), "2026-12-25 09:00:00|5|1|1|daily|2|1,2|31");
    }

    /// 新建 / 编辑各刷新哪个版本（契约 §3.3.1「谁刷新什么」）。
    #[test]
    fn restamp_moves_only_the_versions_that_changed() {
        let stamps = |o: &Map<String, Value>| {
            let at = |key: &str| {
                o.get(key)
                    .and_then(Value::as_str)
                    .map(|s| s.split_once('|').unwrap().0.to_string())
            };
            (at(SORT_STAMP_KEY), at(REMIND_STAMP_KEY))
        };
        let some = |s: &str| Some(s.to_string());
        let edit = |base: &Value, patch: Value, updated_at: &str| {
            let before = todo(base.clone(), T0);
            let mut next = obj(base.clone());
            crate::util::merge_json_shallow(&mut next, &obj(patch));
            before.restamp(&mut next, true, updated_at, T2, tz());
            let read = FieldGroups::of(&next, true, updated_at, tz());
            let versions = stamps(&next);
            assert_eq!(read.sort.unwrap().at, versions.0, "章与内容对得上");
            assert_eq!(read.remind.unwrap().at, versions.1, "章与内容对得上");
            versions
        };

        let mut fresh = obj(json!({"sortOrder": 3, "notifyAt": "2026-12-25 09:00:00"}));
        stamp_new_record(&mut fresh, true, T0, tz());
        assert_eq!(fresh[SORT_STAMP_KEY], format!("{T0}|3"));
        assert_eq!(
            fresh[REMIND_STAMP_KEY],
            format!("{T0}|2026-12-25 09:00:00|0|0|0||1||")
        );

        // 没有版本的记录：改标题时两组都定为改之前的版本；只改排序（记录版本没动）时提醒仍然没有版本
        let bare = json!({"sortOrder": 3, "title": "a"});
        assert_eq!(edit(&bare, json!({"title": "b"}), T2), (some(T0), some(T0)));
        assert_eq!(edit(&bare, json!({"sortOrder": 4}), T0), (some(T2), None));
        // 有版本的：只动变了的那组
        let stamped = Value::Object(fresh);
        assert_eq!(
            edit(&stamped, json!({"title": "b"}), T2),
            (some(T0), some(T0))
        );
        assert_eq!(
            edit(&stamped, json!({"sortOrder": 4}), T0),
            (some(T2), some(T0))
        );
        assert_eq!(
            edit(&stamped, json!({"notified": true}), T2),
            (some(T0), some(T2))
        );
        // 空串与没有值是一回事
        assert_eq!(
            edit(&stamped, json!({"repeatType": ""}), T2),
            (some(T0), some(T0))
        );

        // 版本严格递增：旧版本比"现在"还新（别的设备时钟偏快）时 +1 秒
        let ahead = json!({"sortOrder": 3, "sortStamp": "2026-12-24 12:00:00|3"});
        let after = edit(&ahead, json!({"sortOrder": 4}), T0).0;
        assert_eq!(after, some("2026-12-24 12:00:01"));

        // 旧版 cloud 只改字段、不改章：版本是那次修改（记录的 updatedAt），再改标题时照它定下来
        let edited_by_old_cloud = json!({"sortOrder": 9, "sortStamp": "2026-12-23 08:00:00|3"});
        assert_eq!(
            edit(&edited_by_old_cloud, json!({"title": "b"}), T2).0,
            some(T0)
        );

        // 读不出的那组被修好：算改过
        let broken = json!({"sortOrder": 3, "notifyBefore": null});
        assert_eq!(
            edit(&broken, json!({"notifyBefore": 0}), T2),
            (some(T0), some(T2))
        );
    }

    #[test]
    fn a_side_that_cannot_be_read_takes_no_part() {
        let ok = todo(
            json!({"sortOrder": 3, "notifyAt": "2026-12-25 09:00:00"}),
            T0,
        );
        let bad = todo(json!({"sortOrder": "3", "notifyBefore": null}), T1);
        assert_eq!((&bad.sort, &bad.remind), (&None, &None));
        for merged in [ok.merge(&bad), bad.merge(&ok)] {
            let sort = merged.sort.as_ref().unwrap();
            assert_eq!(sort.value, 3);
            assert_eq!(
                sort.at.as_deref(),
                Some(T0),
                "记录是另一侧的：先定下这份内容自己的版本，不跟着变新"
            );
            assert_eq!(merged.updated_at(), T1);
            assert!(merged.missing_from(&bad), "补传一次把它修好");
            assert!(!merged.missing_from(&merged));
        }
        let older_bad = todo(json!({"sortOrder": "3", "notifyBefore": null}), "");
        assert_eq!(ok.merge(&older_bad), ok, "记录还是自己的：不用定");

        let both = bad.merge(&bad);
        assert_eq!((&both.sort, &both.remind), (&None, &None));
        assert!(!both.missing_from(&bad), "两侧都读不出：不反复补传");
        // 写回时一个字节都不动
        let raw = obj(json!({"sortOrder": "3", "sortStamp": "x"}));
        let mut o = raw.clone();
        todo(Value::Object(raw.clone()), T0).write_to(&mut o, tz());
        assert_eq!(o["sortOrder"], "3");
        assert_eq!(o["sortStamp"], "x");
    }

    /// 内容本来就一样时不改写法（缺的键不补、空串不变成 null），只管章。
    #[test]
    fn writing_back_equal_content_keeps_the_original_shape() {
        let mut o = obj(json!({"title": "t", "notifyAt": "", "repeatType": ""}));
        let newer = todo(json!({"sortStamp": format!("{T0}|0")}), T0);
        todo(json!({}), T0).merge(&newer).write_to(&mut o, tz());
        assert_eq!(
            Value::Object(o),
            json!({"title": "t", "notifyAt": "", "repeatType": "", "sortStamp": format!("{T0}|0")})
        );
    }
}
