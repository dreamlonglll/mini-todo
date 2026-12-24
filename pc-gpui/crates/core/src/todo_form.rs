//! 待办编辑表单 → 写库请求：PC 编辑窗口（`crates/app/src/windows/editor`）与手机编辑页（`mobile/rust/src/api/todos.rs`）
//! 共用的规则。
//!
//! 界面加载完待办就拍下整张表单（[`TodoForm`]）作为「加载时的值」，保存时用 [`changes`] 与当前表单比较，**只提交用户真的改过的
//! 字段**。窗口 / 页面开着的时候，同步、提醒到点、别的窗口都可能改这条待办，表单不会跟着变：没改过的字段一起提交，就会拿打开时的
//! 旧值盖掉它们，并以最新的 `updatedAt` 传到所有设备。
//!
//! 「加载时的值」必须是从表单里读出来的，不能直接用记录里的值：表单装不下的内容（提醒时间的秒、旧写法的图片地址、超出范围的
//! 提前量……）在填进表单时就变了，与记录比较会把它们当成用户的修改。

use crate::db::{CreateTodoRequest, UpdateTodoRequest};

/// 编辑表单里的全部值（新建与编辑共用）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoForm {
    /// 原样提交（不去首尾空白）；空白标题由界面拦下
    pub title: String,
    /// Markdown 存储形式（图片是 `minitodo-image://<文件名>`）；空串 = 没有描述
    pub description: String,
    /// `#RRGGBB`；`None` / 空串 = 清掉了选择（编辑时不改，新建时报错）
    pub color: Option<String>,
    /// 1 重要紧急 / 2 重要不紧急 / 3 紧急不重要 / 4 不紧急不重要
    pub quadrant: i32,
    /// 「清单」选择的清单。编辑已有待办时预选它的**有效**清单（归属未知的预选默认清单）
    pub list_id: i64,
    /// 规范时间 `YYYY-MM-DD HH:MM:SS`；`None` / 空串 = 没有填
    pub notify_at: Option<String>,
    /// 提前提醒的分钟数（开着重复时按 0 算）
    pub notify_before: i32,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub repeat_enabled: bool,
    /// `daily` / `weekly` / `monthly`
    pub repeat_type: String,
    pub repeat_interval: i32,
    /// 周重复：1 = 周一 … 7 = 周日
    pub repeat_weekdays: Vec<i32>,
    /// 月重复：1~31
    pub repeat_month_day: i32,
}

/// 什么都不改的更新请求（`UpdateTodoRequest { title: Some(..), ..empty_update() }`）
pub fn empty_update() -> UpdateTodoRequest {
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

/// 新建请求：总是写具体的清单（契约 §12-6）。标题空白 / 没有颜色时报错
pub fn create_request(form: &TodoForm) -> Result<CreateTodoRequest, String> {
    if form.title.trim().is_empty() {
        return Err("标题不能为空".to_string());
    }
    let color = form.picked_color().ok_or("颜色不能为空")?;
    Ok(CreateTodoRequest {
        title: form.title.clone(),
        description: (!form.description.is_empty()).then(|| form.description.clone()),
        color: color.to_string(),
        quadrant: form.quadrant,
        notify_at: filled(&form.notify_at).map(str::to_string),
        notify_before: Some(form.effective_notify_before()),
        start_time: filled(&form.start_time).map(str::to_string),
        end_time: filled(&form.end_time).map(str::to_string),
        list_id: Some(form.list_id),
    })
}

/// 按 `form` 新建之后库里已经有的内容：[`create_request`] 不带重复设置，开了重复提醒的要接着按
/// `changes(&as_created(form), form)` 再更新一次；这次更新没成功时，它就是之后再保存用的「加载时的值」
pub fn as_created(form: &TodoForm) -> TodoForm {
    TodoForm {
        repeat_enabled: false,
        notify_before: form.effective_notify_before(),
        ..form.clone()
    }
}

/// 编辑已有待办：`loaded`（加载时的值）→ `edited`（现在的表单）改了哪些字段；`None` = 没有要写的，界面不写库、直接关闭。
///
/// - 提醒时间没改就不发：core 收到 `notify_at` 会把 `notified` 复位，已经提醒过的会再弹一次、已经推进的重复提醒会被拨回去。
///   例外是**刚开启重复**：连同提醒时间一起发，已经提醒过的待办才会重新开始
/// - 没填的时间 / 关掉的重复走 `clear_*`
/// - 重复规则只发改过的；刚开启重复、换了重复方式时，这种方式的参数即使与加载时相同也要发（表单里没显示过的参数是补的
///   默认值，库里可能根本没有）
/// - 清单只在用户改了下拉时才发：归属未知的待办预选的是默认清单，没改就提交会把未知写成已知，以最新的版本盖掉别的设备上
///   真实的归属（契约 §12-6 / §13）
pub fn changes(loaded: &TodoForm, edited: &TodoForm) -> Option<UpdateTodoRequest> {
    let (mut notify_at, clear_notify_at) = time_change(&loaded.notify_at, &edited.notify_at);
    let (start_time, clear_start_time) = time_change(&loaded.start_time, &edited.start_time);
    let (end_time, clear_end_time) = time_change(&loaded.end_time, &edited.end_time);

    let repeat = edited.repeat_enabled;
    let repeat_started = repeat && !loaded.repeat_enabled;
    let type_changed = repeat_started || edited.repeat_type != loaded.repeat_type;
    let is_type = |name: &str| repeat && edited.repeat_type == name;
    if repeat_started && notify_at.is_none() {
        notify_at = filled(&edited.notify_at).map(str::to_string);
    }
    // 一个都没选不发：core 保留原来的
    let weekdays = Some(edited.weekdays()).filter(|days| {
        is_type(WEEKLY) && !days.is_empty() && (type_changed || *days != loaded.weekdays())
    });

    let request = UpdateTodoRequest {
        title: changed(&loaded.title, &edited.title),
        // 清空时发空串：缺省是"不修改"
        description: changed(&loaded.description, &edited.description),
        color: edited
            .picked_color()
            .filter(|color| loaded.picked_color() != Some(color))
            .map(str::to_string),
        quadrant: changed(&loaded.quadrant, &edited.quadrant),
        notify_at,
        notify_before: changed(
            &loaded.effective_notify_before(),
            &edited.effective_notify_before(),
        ),
        clear_notify_at,
        start_time,
        end_time,
        clear_start_time,
        clear_end_time,
        repeat_enabled: repeat_started.then_some(true),
        repeat_type: (repeat && type_changed).then(|| edited.repeat_type.clone()),
        repeat_interval: (repeat && (repeat_started || edited.interval() != loaded.interval()))
            .then(|| edited.interval()),
        repeat_weekdays: weekdays,
        repeat_month_day: (is_type(MONTHLY)
            && (type_changed || edited.month_day() != loaded.month_day()))
        .then(|| edited.month_day()),
        clear_repeat: loaded.repeat_enabled && !repeat,
        list_id: changed(&loaded.list_id, &edited.list_id),
        ..empty_update()
    };
    (!is_empty(&request)).then_some(request)
}

fn changed<T: PartialEq + Clone>(loaded: &T, edited: &T) -> Option<T> {
    (loaded != edited).then(|| edited.clone())
}

/// 时间字段：（要写的新值，是否清空）
fn time_change(loaded: &Option<String>, edited: &Option<String>) -> (Option<String>, bool) {
    match (filled(loaded), filled(edited)) {
        (Some(_), None) => (None, true),
        (loaded, edited) if loaded == edited => (None, false),
        (_, edited) => (edited.map(str::to_string), false),
    }
}

/// 什么都不改的请求（core `todo::update` 会拒绝它）
fn is_empty(request: &UpdateTodoRequest) -> bool {
    // 逐个列出：以后加了字段这里编译不过，不会把"只改了新字段"当成没改
    let UpdateTodoRequest {
        title,
        description,
        color,
        quadrant,
        notify_at,
        notify_before,
        completed,
        sort_order,
        clear_notify_at,
        start_time,
        end_time,
        clear_start_time,
        clear_end_time,
        repeat_enabled,
        repeat_type,
        repeat_interval,
        repeat_weekdays,
        repeat_month_day,
        clear_repeat,
        list_id,
    } = request;
    let texts = [
        title,
        description,
        color,
        notify_at,
        start_time,
        end_time,
        repeat_type,
        repeat_weekdays,
    ];
    let numbers = [
        quadrant,
        notify_before,
        sort_order,
        repeat_interval,
        repeat_month_day,
    ];
    texts.iter().all(|v| v.is_none())
        && numbers.iter().all(|v| v.is_none())
        && completed.is_none()
        && repeat_enabled.is_none()
        && list_id.is_none()
        && !(*clear_notify_at || *clear_start_time || *clear_end_time || *clear_repeat)
}

const WEEKLY: &str = "weekly";
const MONTHLY: &str = "monthly";

impl TodoForm {
    /// 实际写库的提前量：开了重复提醒时不用提前量
    fn effective_notify_before(&self) -> i32 {
        if self.repeat_enabled {
            0
        } else {
            self.notify_before.max(0)
        }
    }

    fn picked_color(&self) -> Option<&str> {
        self.color.as_deref().filter(|c| !c.is_empty())
    }

    fn interval(&self) -> i32 {
        self.repeat_interval.max(1)
    }

    fn month_day(&self) -> i32 {
        self.repeat_month_day.clamp(1, 31)
    }

    /// 存储形式 `"1,3,5"`（排序去重，去掉超出范围的；一个没选是空串）
    fn weekdays(&self) -> String {
        let mut days: Vec<i32> = self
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
    }
}

/// 空串视为没有填
fn filled(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Database, Todo};
    use crate::todo;

    /// 一条有提醒、有描述的待办在表单里的样子
    fn form() -> TodoForm {
        TodoForm {
            title: "买菜".into(),
            description: "鸡蛋、牛奶".into(),
            color: Some("#F59E0B".into()),
            quadrant: 2,
            list_id: 7,
            notify_at: Some("2026-12-01 09:30:00".into()),
            notify_before: 15,
            start_time: Some("2026-12-01 00:00:00".into()),
            end_time: Some("2026-12-02 23:59:00".into()),
            repeat_enabled: false,
            repeat_type: "daily".into(),
            repeat_interval: 1,
            repeat_weekdays: vec![],
            repeat_month_day: 1,
        }
    }

    fn weekly() -> TodoForm {
        TodoForm {
            repeat_enabled: true,
            repeat_type: "weekly".into(),
            repeat_weekdays: vec![1, 3],
            notify_before: 0,
            ..form()
        }
    }

    /// 请求里带了哪些字段（`None` 与 `false` 不算），按字母序
    fn sent(request: &UpdateTodoRequest) -> Vec<String> {
        let serde_json::Value::Object(map) = serde_json::to_value(request).unwrap() else {
            panic!("请求不是对象");
        };
        let mut keys: Vec<String> = map
            .into_iter()
            .filter(|(_, v)| !v.is_null() && *v != serde_json::Value::Bool(false))
            .map(|(k, _)| k)
            .collect();
        keys.sort();
        keys
    }

    /// 从 `loaded` 改成 `edit` 之后的样子，要提交的请求
    fn edit(loaded: &TodoForm, edit: impl FnOnce(&mut TodoForm)) -> Option<UpdateTodoRequest> {
        let mut edited = loaded.clone();
        edit(&mut edited);
        changes(loaded, &edited)
    }

    #[test]
    fn create_writes_a_concrete_list_and_skips_an_empty_description() {
        let mut f = form();
        f.title = " 标题 ".into();
        f.description.clear();
        f.list_id = 1;
        let request = create_request(&f).unwrap();
        assert_eq!(request.title, " 标题 ", "标题不去空白");
        assert_eq!(request.description, None, "空描述不写");
        assert_eq!(request.notify_before, Some(15));
        assert_eq!(request.list_id, Some(1), "默认清单也写 1");
        assert_eq!(create_request(&weekly()).unwrap().notify_before, Some(0));
    }

    #[test]
    fn create_rejects_a_blank_title_or_a_missing_color() {
        let mut f = form();
        f.title = "  ".into();
        assert_eq!(create_request(&f).unwrap_err(), "标题不能为空");
        for color in [None, Some(String::new())] {
            let f = TodoForm { color, ..form() };
            assert_eq!(create_request(&f).unwrap_err(), "颜色不能为空");
        }
    }

    #[test]
    fn unchanged_form_has_nothing_to_send() {
        assert!(changes(&form(), &form()).is_none());
        assert!(changes(&weekly(), &weekly()).is_none());
        // 关着重复时动过的重复设置写不进库：也算没改
        let request = edit(&form(), |f| {
            f.repeat_type = "monthly".into();
            f.repeat_month_day = 9;
        });
        assert!(request.is_none());
    }

    #[test]
    fn only_the_changed_fields_are_sent() {
        let request = edit(&form(), |f| f.title = "买菜（改）".into()).unwrap();
        assert_eq!(sent(&request), ["title"]);
        assert_eq!(request.title.as_deref(), Some("买菜（改）"));

        let request = edit(&form(), |f| f.description.clear()).unwrap();
        assert_eq!(sent(&request), ["description"]);
        assert_eq!(request.description.as_deref(), Some(""), "清空要发空串");

        let request = edit(&form(), |f| {
            f.color = Some("#6366F1".into());
            f.quadrant = 1;
        })
        .unwrap();
        assert_eq!(sent(&request), ["color", "quadrant"]);
        assert_eq!(request.color.as_deref(), Some("#6366F1"));

        let request = edit(&form(), |f| f.end_time = Some("2026-12-03 23:59:00".into())).unwrap();
        assert_eq!(sent(&request), ["endTime"]);

        // 颜色被清掉：不改
        assert!(edit(&form(), |f| f.color = None).is_none());
    }

    #[test]
    fn repeating_reminder_keeps_its_schedule_when_only_the_title_changes() {
        // 重发提醒时间会复位 `notified`，把编辑期间已经推进的重复提醒拨回去再弹一次
        let request = edit(&weekly(), |f| f.title = "周会".into()).unwrap();
        assert_eq!(sent(&request), ["title"]);
    }

    #[test]
    fn notify_time_is_sent_only_when_it_changed() {
        let request = edit(&form(), |f| f.notify_before = 30).unwrap();
        assert_eq!(sent(&request), ["notifyBefore"]);
        let request = edit(&form(), |f| {
            f.notify_at = Some("2026-12-01 10:00:00".into())
        })
        .unwrap();
        assert_eq!(sent(&request), ["notifyAt"]);
        assert_eq!(request.notify_at.as_deref(), Some("2026-12-01 10:00:00"));
    }

    #[test]
    fn cleared_times_set_the_clear_flags() {
        let request = edit(&form(), |f| {
            f.notify_at = None;
            f.start_time = Some(String::new());
            f.end_time = None;
        })
        .unwrap();
        assert_eq!(
            sent(&request),
            ["clearEndTime", "clearNotifyAt", "clearStartTime"]
        );
    }

    #[test]
    fn enabling_repeat_sends_the_whole_rule_and_restarts_the_reminder() {
        let request = edit(&form(), |f| {
            f.repeat_enabled = true;
            f.repeat_type = "weekly".into();
            f.repeat_weekdays = vec![5, 1, 3, 1, 9];
        })
        .unwrap();
        // 连同没改过的提醒时间：已经提醒过的待办要重新开始
        assert_eq!(
            sent(&request),
            [
                "notifyAt",
                "notifyBefore",
                "repeatEnabled",
                "repeatInterval",
                "repeatType",
                "repeatWeekdays"
            ]
        );
        assert_eq!(request.notify_at.as_deref(), Some("2026-12-01 09:30:00"));
        assert_eq!(request.notify_before, Some(0), "重复提醒不用提前量");
        assert_eq!(request.repeat_interval, Some(1), "没改过的间隔也要写进去");
        assert_eq!(request.repeat_weekdays.as_deref(), Some("1,3,5"));
    }

    #[test]
    fn changing_the_repeat_rule_does_not_resend_the_notify_time() {
        let request = edit(&weekly(), |f| f.repeat_interval = 2).unwrap();
        assert_eq!(sent(&request), ["repeatInterval"]);
        let request = edit(&weekly(), |f| f.repeat_weekdays = vec![3, 1, 5]).unwrap();
        assert_eq!(sent(&request), ["repeatWeekdays"]);
        // 只是点选的先后不同
        assert!(edit(&weekly(), |f| f.repeat_weekdays = vec![3, 1]).is_none());
        // 一个没选：不发（库里保留原来的）
        assert!(edit(&weekly(), |f| f.repeat_weekdays.clear()).is_none());

        // 换方式时连同新方式的参数，即使它和表单里原来（没显示出来）的一样：库里可能根本没有
        let request = edit(&weekly(), |f| f.repeat_type = "monthly".into()).unwrap();
        assert_eq!(sent(&request), ["repeatMonthDay", "repeatType"]);
        assert_eq!(request.repeat_month_day, Some(1));
        // 看不见的参数不提交
        let request = edit(&weekly(), |f| {
            f.repeat_type = "daily".into();
            f.repeat_weekdays = vec![2];
        })
        .unwrap();
        assert_eq!(sent(&request), ["repeatType"]);
    }

    #[test]
    fn turning_repeat_off_keeps_the_picked_advance_notice() {
        let request = edit(&weekly(), |f| f.repeat_enabled = false).unwrap();
        assert_eq!(sent(&request), ["clearRepeat"]);
        let request = edit(&weekly(), |f| {
            f.repeat_enabled = false;
            f.notify_before = 15;
        })
        .unwrap();
        assert_eq!(sent(&request), ["clearRepeat", "notifyBefore"]);
        assert_eq!(request.notify_before, Some(15));
        // 库里的重复提醒带着提前量（云端写的）：关掉重复后表单里显示的就是它，要真的写进去（core 默认会归零）
        let loaded = TodoForm {
            notify_before: 15,
            ..weekly()
        };
        let request = edit(&loaded, |f| f.repeat_enabled = false).unwrap();
        assert_eq!(request.notify_before, Some(15));
    }

    #[test]
    fn list_is_sent_only_when_the_user_changed_it() {
        // 归属未知的待办预选默认清单：没改就不提交，否则未知会被写成 1，以最新的版本盖掉别的设备上真实的归属
        let unknown = TodoForm {
            list_id: 1,
            ..form()
        };
        let request = edit(&unknown, |f| f.title = "改".into()).unwrap();
        assert_eq!(request.list_id, None);
        let request = edit(&unknown, |f| f.list_id = 7).unwrap();
        assert_eq!(sent(&request), ["listId"]);
        assert_eq!(request.list_id, Some(7));
        // 从别的清单改到默认清单：提交 1
        assert_eq!(edit(&form(), |f| f.list_id = 1).unwrap().list_id, Some(1));
    }

    #[test]
    fn out_of_range_repeat_values_are_clamped() {
        let request = edit(&form(), |f| {
            f.repeat_enabled = true;
            f.repeat_type = "monthly".into();
            f.repeat_interval = 0;
            f.repeat_month_day = 40;
        })
        .unwrap();
        assert_eq!(request.repeat_interval, Some(1));
        assert_eq!(request.repeat_month_day, Some(31));
        assert_eq!(request.repeat_weekdays, None);
    }

    #[test]
    fn repeat_settings_follow_right_after_creating() {
        // 没开重复：新建一次就写全了
        assert!(changes(&as_created(&form()), &form()).is_none());
        let f = TodoForm {
            notify_before: 15,
            ..weekly()
        };
        let created = as_created(&f);
        let request = changes(&created, &f).unwrap();
        assert_eq!(
            sent(&request),
            [
                "notifyAt",
                "repeatEnabled",
                "repeatInterval",
                "repeatType",
                "repeatWeekdays"
            ]
        );
        // 重复设置没保存上、用户改成不重复再保存：新建时提前量按重复写成了 0，这次要把选的 15 分钟写进去
        let request = edit(&created, |f| f.notify_before = 15).unwrap();
        assert_eq!(sent(&request), ["notifyBefore"]);
    }

    // ---- 与 `todo::update` 合起来：编辑期间别处改过这条待办 ----

    fn test_db() -> Database {
        Database::new_in_memory().expect("创建内存库失败")
    }

    /// 界面把记录填进表单再读出来的样子（时间本来就是规范格式）
    fn load(todo: &Todo) -> TodoForm {
        TodoForm {
            title: todo.title.clone(),
            description: todo.description.clone().unwrap_or_default(),
            color: Some(todo.color.clone()),
            quadrant: todo.quadrant,
            list_id: todo.list_id.unwrap_or(1),
            notify_at: todo.notify_at.clone(),
            notify_before: todo.notify_before,
            start_time: todo.start_time.clone(),
            end_time: todo.end_time.clone(),
            repeat_enabled: todo.repeat_enabled,
            repeat_type: todo.repeat_type.clone().unwrap_or_else(|| "daily".into()),
            repeat_interval: todo.repeat_interval,
            repeat_weekdays: todo
                .repeat_weekdays
                .iter()
                .flat_map(|w| w.split(','))
                .filter_map(|d| d.parse().ok())
                .collect(),
            repeat_month_day: todo.repeat_month_day.unwrap_or(1),
        }
    }

    #[test]
    fn saving_a_title_keeps_what_others_changed_meanwhile() {
        let db = test_db();
        let form = TodoForm {
            list_id: 1,
            ..form()
        };
        let created = todo::create(&db, &create_request(&form).unwrap()).unwrap();
        let loaded = load(&created);

        // 窗口开着时，同步进来别的设备写的描述与提醒
        let elsewhere = UpdateTodoRequest {
            description: Some("PC 上写的新描述".into()),
            notify_at: Some("2027-01-05 08:00:00".into()),
            ..empty_update()
        };
        todo::update(&db, created.id, &elsewhere).unwrap();

        let request = edit(&loaded, |f| f.title = "改过的标题".into()).unwrap();
        let saved = todo::update(&db, created.id, &request).unwrap();
        assert_eq!(saved.title, "改过的标题");
        assert_eq!(saved.description.as_deref(), Some("PC 上写的新描述"));
        assert_eq!(saved.notify_at.as_deref(), Some("2027-01-05 08:00:00"));
    }

    #[test]
    fn saving_a_repeating_todo_does_not_rewind_an_advanced_reminder() {
        let db = test_db();
        let form = TodoForm {
            list_id: 1,
            ..weekly()
        };
        let created = todo::create(&db, &create_request(&form).unwrap()).unwrap();
        let repeat = changes(&as_created(&form), &form).unwrap();
        let loaded = load(&todo::update(&db, created.id, &repeat).unwrap());
        assert!(loaded.repeat_enabled);

        // 窗口开着时到点提醒过，已经推进到下一次
        db.with_connection(|conn| {
            conn.execute(
                "UPDATE todos SET notify_at = '2026-12-02 09:30:00' WHERE id = ?1",
                [created.id],
            )
        })
        .unwrap();

        let request = edit(&loaded, |f| f.title = "周会".into()).unwrap();
        let saved = todo::update(&db, created.id, &request).unwrap();
        assert_eq!(saved.notify_at.as_deref(), Some("2026-12-02 09:30:00"));
    }
}
