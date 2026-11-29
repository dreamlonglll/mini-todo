//! 编辑表单 → core 请求。规则照搬 PC `pc-gpui/crates/app/src/windows/editor/save.rs`
//! （`build_create_request` / `build_update_request` / `list_change`），两边改动要同步。

use mini_todo_core::db::time::{normalize_datetime, parse_local_datetime_with, DefaultTime};
use mini_todo_core::db::{CreateTodoRequest, UpdateTodoRequest};

use crate::api::todos::{TodoForm, TodoOriginal};

/// 什么都不改的更新请求
pub(crate) fn empty_update() -> UpdateTodoRequest {
    UpdateTodoRequest {
        title: None,
        description: None,
        color: None,
        quadrant: None,
        notify_at: None,
        notify_before: None,
        completed: None,
        sort_order: None,
        clear_notify_at: false,
        start_time: None,
        end_time: None,
        clear_start_time: false,
        clear_end_time: false,
        repeat_enabled: None,
        repeat_type: None,
        repeat_interval: None,
        repeat_weekdays: None,
        repeat_month_day: None,
        clear_repeat: false,
        list_id: None,
    }
}

/// 新建：总是写具体的清单（契约 §12-6）
pub(crate) fn create_request(form: &TodoForm) -> Result<CreateTodoRequest, String> {
    if form.title.trim().is_empty() {
        return Err("标题不能为空".to_string());
    }
    if form.color.is_empty() {
        return Err("颜色不能为空".to_string());
    }
    Ok(CreateTodoRequest {
        title: form.title.clone(),
        description: (!form.description.is_empty()).then(|| form.description.clone()),
        color: form.color.clone(),
        quadrant: form.quadrant,
        notify_at: form.notify_at.clone(),
        notify_before: Some(notify_before(form)),
        start_time: form.start_time.clone(),
        end_time: form.end_time.clone(),
        list_id: Some(form.list_id),
    })
}

/// 编辑：只在用户真的改了时清除 / 提交提醒时间与清单
pub(crate) fn update_request(form: &TodoForm, original: &TodoOriginal) -> UpdateTodoRequest {
    let clear_notify_at = original.notify_at.is_some() && form.notify_at.is_none();
    let clear_start_time = original.start_time.is_some() && form.start_time.is_none();
    let clear_end_time = original.end_time.is_some() && form.end_time.is_none();
    let clear_repeat = original.repeat_enabled && !form.repeat_enabled;
    // 提醒时间没改就不发（core 收到 notifyAt 会把 notified 复位，已提醒过的待办改个标题会再弹一次）
    let notify_unchanged =
        same_notify_minute(form.notify_at.as_deref(), original.notify_at.as_deref())
            && original
                .notify_at
                .as_deref()
                .map(|s| normalize_datetime(s, DefaultTime::Notify))
                == original.notify_at.as_deref().map(|s| Some(s.to_string()));
    let repeat = form.repeat_enabled;
    let send_notify_at = form.notify_at.is_some() && (!notify_unchanged || repeat);
    let weekdays = {
        let mut days: Vec<i32> = form
            .repeat_weekdays
            .iter()
            .copied()
            .filter(|d| (1..=7).contains(d))
            .collect();
        days.sort_unstable();
        days.dedup();
        days.iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    UpdateTodoRequest {
        title: Some(form.title.clone()),
        // 清空时也发空串：core 把缺省当"不修改"
        description: Some(form.description.clone()),
        color: (!form.color.is_empty()).then(|| form.color.clone()),
        quadrant: Some(form.quadrant),
        notify_at: if send_notify_at {
            form.notify_at.clone()
        } else {
            None
        },
        notify_before: Some(notify_before(form)),
        clear_notify_at,
        start_time: form.start_time.clone(),
        end_time: form.end_time.clone(),
        clear_start_time,
        clear_end_time,
        clear_repeat,
        repeat_enabled: repeat.then_some(true),
        repeat_type: repeat.then(|| form.repeat_type.clone()),
        repeat_interval: repeat.then_some(form.repeat_interval.max(1)),
        repeat_weekdays: (repeat && form.repeat_type == "weekly" && !weekdays.is_empty())
            .then_some(weekdays),
        repeat_month_day: (repeat && form.repeat_type == "monthly")
            .then_some(form.repeat_month_day.clamp(1, 31)),
        list_id: list_change(form.list_id, original.list_id),
        ..empty_update()
    }
}

/// 开了重复提醒时不用提前量
fn notify_before(form: &TodoForm) -> i32 {
    if form.repeat_enabled {
        0
    } else {
        form.notify_before.max(0)
    }
}

/// 用户改了「清单」（选择与预选不同）才带上，否则 `None` 不动归属：归属未知的待办预选的是默认清单，
/// 没改就带 `Some(1)` 会把未知写成已知、以最新的版本盖掉别的设备上真实的归属（契约 §12-6 / §13）
fn list_change(selected: i64, original: i64) -> Option<i64> {
    (selected != original).then_some(selected)
}

/// 两个提醒时间是否落在同一分钟（都为空也算相同；仅日期按 09:00）
fn same_notify_minute(a: Option<&str>, b: Option<&str>) -> bool {
    let blank = |v: Option<&str>| v.is_none_or(|s| s.trim().is_empty());
    if blank(a) && blank(b) {
        return true;
    }
    let parse = |v: Option<&str>| {
        v.filter(|s| !s.trim().is_empty())
            .and_then(|s| parse_local_datetime_with(s, DefaultTime::Notify))
    };
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => {
            a.and_utc().timestamp().div_euclid(60) == b.and_utc().timestamp().div_euclid(60)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> TodoForm {
        TodoForm {
            title: "买菜".into(),
            description: String::new(),
            color: "#F59E0B".into(),
            quadrant: 4,
            list_id: 1,
            notify_at: None,
            notify_before: 15,
            start_time: None,
            end_time: None,
            repeat_enabled: false,
            repeat_type: "daily".into(),
            repeat_interval: 1,
            repeat_weekdays: vec![],
            repeat_month_day: 1,
        }
    }

    fn original() -> TodoOriginal {
        TodoOriginal {
            notify_at: None,
            start_time: None,
            end_time: None,
            repeat_enabled: false,
            list_id: 1,
        }
    }

    #[test]
    fn create_writes_a_concrete_list_and_rejects_blank_titles() {
        let mut f = form();
        f.list_id = 7;
        let req = create_request(&f).unwrap();
        assert_eq!(req.list_id, Some(7));
        assert_eq!(req.description, None, "空描述不写");
        assert_eq!(req.notify_before, Some(15));

        f.title = "  ".into();
        assert!(create_request(&f).is_err());
    }

    #[test]
    fn repeat_reminders_drop_the_advance_notice() {
        let mut f = form();
        f.repeat_enabled = true;
        assert_eq!(create_request(&f).unwrap().notify_before, Some(0));
        assert_eq!(update_request(&f, &original()).notify_before, Some(0));
    }

    #[test]
    fn unchanged_list_is_not_sent() {
        let req = update_request(&form(), &original());
        assert_eq!(req.list_id, None, "没改清单就不动归属（未知保持未知）");

        let mut f = form();
        f.list_id = 9;
        assert_eq!(update_request(&f, &original()).list_id, Some(9));
    }

    #[test]
    fn unchanged_notify_time_is_not_resent() {
        let mut f = form();
        f.notify_at = Some("2026-12-01 09:30:00".into());
        let mut o = original();
        o.notify_at = Some("2026-12-01 09:30:00".into());
        let req = update_request(&f, &o);
        assert_eq!(
            req.notify_at, None,
            "提醒时间没改：不发，免得已提醒过的再弹"
        );
        assert!(!req.clear_notify_at);

        f.notify_at = Some("2026-12-01 10:00:00".into());
        assert_eq!(
            update_request(&f, &o).notify_at.as_deref(),
            Some("2026-12-01 10:00:00")
        );

        // 库里是旧格式（没规范化过）：照发一次，让 core 规范化
        o.notify_at = Some("2026-12-01T09:30".into());
        f.notify_at = Some("2026-12-01 09:30:00".into());
        assert!(update_request(&f, &o).notify_at.is_some());
    }

    #[test]
    fn clearing_fields_sets_the_clear_flags() {
        let f = form();
        let o = TodoOriginal {
            notify_at: Some("2026-12-01 09:30:00".into()),
            start_time: Some("2026-12-01 00:00:00".into()),
            end_time: Some("2026-12-01 23:59:00".into()),
            repeat_enabled: true,
            list_id: 1,
        };
        let req = update_request(&f, &o);
        assert!(req.clear_notify_at && req.clear_start_time && req.clear_end_time);
        assert!(req.clear_repeat);
        assert_eq!(req.repeat_enabled, None);
    }

    #[test]
    fn weekly_repeat_sends_sorted_unique_weekdays() {
        let mut f = form();
        f.repeat_enabled = true;
        f.repeat_type = "weekly".into();
        f.repeat_weekdays = vec![5, 1, 3, 1, 9];
        let req = update_request(&f, &original());
        assert_eq!(req.repeat_weekdays.as_deref(), Some("1,3,5"));
        assert_eq!(req.repeat_month_day, None);
        assert_eq!(req.repeat_type.as_deref(), Some("weekly"));
    }
}
