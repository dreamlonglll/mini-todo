//! 记录字段契约（跨端契约 K6），以 PC 端 `Todo` / `SubTask` 强类型模型为准
//! （`pc-gpui/crates/core/src/db/models.rs`；旧 Tauri 版的同名文件与它一致）。
//!
//! PC 合并远端时用强类型反序列化：未知字段直接丢弃，类型不符的记录整条跳过（两端从此
//! 分叉）。云端存的是原始 JSON（KV-style），所以每条进入缓存的路径都要守住契约：
//!
//! - API 写入：`validate_todo_input` / `validate_subtask_input`——只接受契约字段，
//!   别名先归一化（`dueDate`→`endTime`、`priority`→`color`、`notes`→`description`），
//!   时间统一成 K1 规范格式；未知字段 / 类型错误 → 400 并列出字段
//! - 存量数据：`normalize_stored_todo` / `normalize_stored_subtask`——启动后（第一次
//!   成功 pull 之后）一次性把旧版 API 写进来的别名字段、错误类型修好
//! - 合并远端：`canonicalize_record_times`——只统一时间格式，不改语义、不动未知字段
//!   （未知字段可能是更新版本 PC 加的新字段，必须原样保留）
//!
//! 读取响应由 `todo_view` 附加派生字段 `priority`（由 color 映射，自定义颜色为 null）
//! 与 `seq`；派生字段永不入库。排序 / 提醒的章（`sortStamp` / `remindStamp`，见
//! `crate::field_groups`）反过来：只入库与同步，响应里不带、写入时忽略。

use chrono::{NaiveTime, TimeDelta};
use chrono_tz::Tz;
use mini_todo_protocol::field_stamp::{REMIND_STAMP_KEY, SORT_STAMP_KEY};
use serde_json::{json, Map, Value};

use crate::field_groups;
use crate::time::{normalize_datetime, parse_datetime, CANONICAL_FORMAT};

/// 高 / 中 / 低优先级在 PC 端对应的颜色（PC 编辑窗口的预设色，`pc-gpui/crates/app/src/windows/editor/mod.rs`
/// 的 `PRESET_COLORS`）。
pub const COLOR_HIGH: &str = "#EF4444";
pub const COLOR_MEDIUM: &str = "#F59E0B";
pub const COLOR_LOW: &str = "#10B981";
/// 新建待办的默认颜色（与 PC 端 `DEFAULT_COLOR` 一致）。
pub const DEFAULT_TODO_COLOR: &str = COLOR_LOW;
/// PC 反序列化时缺 `color` 的默认值（`models.rs::default_color`）。
pub const PC_FALLBACK_COLOR: &str = COLOR_MEDIUM;
/// 修复缺失 / 非字符串标题时使用的标题（PC 要求 title 必填）。
const UNTITLED: &str = "（无标题）";

// =============================================================================
// 优先级（派生自 color）
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    High,
    Medium,
    Low,
}

impl Priority {
    /// `high` / `medium` / `low`，大小写不敏感。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "high" => Some(Priority::High),
            "medium" => Some(Priority::Medium),
            "low" => Some(Priority::Low),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::High => "high",
            Priority::Medium => "medium",
            Priority::Low => "low",
        }
    }

    pub fn color(self) -> &'static str {
        match self {
            Priority::High => COLOR_HIGH,
            Priority::Medium => COLOR_MEDIUM,
            Priority::Low => COLOR_LOW,
        }
    }

    /// 三种优先级色（大小写不敏感）→ 优先级；其它颜色返回 `None`。
    pub fn from_color(color: &str) -> Option<Self> {
        [Priority::High, Priority::Medium, Priority::Low]
            .into_iter()
            .find(|p| p.color().eq_ignore_ascii_case(color.trim()))
    }
}

/// 记录在 PC 端呈现的颜色：缺失 / null 时 PC 用 `#F59E0B`。非字符串返回 `None`。
fn effective_color(todo: &Map<String, Value>) -> Option<&str> {
    match todo.get("color") {
        None | Some(Value::Null) => Some(PC_FALLBACK_COLOR),
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => None,
    }
}

/// 派生优先级：由 color 映射，自定义颜色为 `None`。
pub fn derived_priority(todo: &Map<String, Value>) -> Option<Priority> {
    effective_color(todo).and_then(Priority::from_color)
}

/// API 响应里的 todo：附加派生字段 `priority` 与（有的话）`seq`，去掉章。清单未知（`listId` 缺失或
/// null，契约 §12）时 `listId` / `listUpdatedAt` 都不带出。不改动其它字段。
pub fn todo_view(mut v: Value, seq: Option<i64>) -> Value {
    if let Value::Object(obj) = &mut v {
        field_groups::strip_stamps(obj);
        let p = derived_priority(obj).map(Priority::as_str);
        obj.insert("priority".into(), json!(p));
        if let Some(seq) = seq {
            obj.insert("seq".into(), json!(seq));
        }
        if list_id_state(obj) == ListIdState::Unknown {
            obj.remove("listId");
            obj.remove("listUpdatedAt");
        }
    }
    v
}

/// API 响应里的 subtask：去掉章。
pub fn subtask_view(mut v: Value) -> Value {
    if let Value::Object(obj) = &mut v {
        field_groups::strip_stamps(obj);
    }
    v
}

/// todo 记录里 `listId` 的状态（契约 §12 修订 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListIdState {
    /// JSON 整数（含 1）。
    Known(i64),
    /// 缺失或 `null`：写入方不认识清单（旧版本设备 / 旧格式文档）。**不等于** 默认清单：读侧按
    /// 默认清单显示 / 过滤，但从不写回成 1，合并时也不会覆盖别人已知的值。
    Unknown,
    /// 其它类型（字符串等）：PC 会把整条记录当作无法识别。
    Invalid,
}

/// 读出记录 JSON 的 `listId` 状态。
pub fn list_id_state(obj: &Map<String, Value>) -> ListIdState {
    match obj.get("listId") {
        None | Some(Value::Null) => ListIdState::Unknown,
        Some(v) => v.as_i64().map_or(ListIdState::Invalid, ListIdState::Known),
    }
}

/// 待办的清单归属 `(listId, listUpdatedAt)`（契约 §13 修订 2）：`listId` 这一个字段有自己的版本
/// `listUpdatedAt`，合并时按它做字段级 LWW，与记录级的 `updatedAt` 无关。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ownership {
    /// `listId` 缺失或 null：最旧。
    Unknown,
    /// `listId` 已知；`at` 是规范化后的 `listUpdatedAt`，缺失或无法解析时为 `None`（比有时间的旧）。
    Known { list_id: i64, at: Option<String> },
}

impl Ownership {
    /// 新旧比较的键（§13-3）：未知 < 已知但没有时间 < 已知且有时间（按时间比）；一样新但 `listId`
    /// 不同时 `listId` 大的算新（确定性规则，两端结论相同）。规范时间按字符串比较即按时间比较。
    fn rank(&self) -> (u8, &str, i64) {
        match self {
            Ownership::Unknown => (0, "", i64::MIN),
            Ownership::Known { list_id, at: None } => (1, "", *list_id),
            Ownership::Known {
                list_id,
                at: Some(at),
            } => (2, at.as_str(), *list_id),
        }
    }

    /// 是否比 `other` 新（完全相同不算）。
    pub fn newer_than(&self, other: &Ownership) -> bool {
        self.rank() > other.rank()
    }

    pub fn is_known(&self) -> bool {
        matches!(self, Ownership::Known { .. })
    }
}

/// 记录参与归属合并的归属；**畸形记录**（`listId` 类型不对，或记录的 `updatedAt` 缺失 / 无法解析）
/// 返回 `None`：不参与归属合并，谁都不从它采纳（§13-11）。
pub fn ownership_of(obj: &Map<String, Value>, tz: Tz) -> Option<Ownership> {
    let updated_at = obj.get("updatedAt").and_then(Value::as_str)?;
    normalize_datetime(updated_at, tz, NaiveTime::MIN)?;
    match list_id_state(obj) {
        ListIdState::Invalid => None,
        ListIdState::Unknown => Some(Ownership::Unknown),
        ListIdState::Known(list_id) => Some(Ownership::Known {
            list_id,
            at: obj
                .get("listUpdatedAt")
                .and_then(Value::as_str)
                .and_then(|s| normalize_datetime(s, tz, NaiveTime::MIN)),
        }),
    }
}

/// 两个（参与归属合并的）版本里更新的那个；都不参与时 `None`。一样新时取 `a`。
pub fn newest_ownership(a: Option<&Ownership>, b: Option<&Ownership>) -> Option<Ownership> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.newer_than(a) { b } else { a }.clone()),
        (Some(x), None) | (None, Some(x)) => Some(x.clone()),
        (None, None) => None,
    }
}

/// 把归属写进记录 JSON：未知 → 两个键都去掉；已知 → 写 `listId`，有时间就写 `listUpdatedAt`、否则去掉它。
pub fn apply_ownership(obj: &mut Map<String, Value>, owner: &Ownership) {
    match owner {
        Ownership::Unknown => {
            obj.remove("listId");
            obj.remove("listUpdatedAt");
        }
        Ownership::Known { list_id, at } => {
            obj.insert("listId".into(), json!(list_id));
            match at {
                Some(at) => {
                    obj.insert("listUpdatedAt".into(), json!(at));
                }
                None => {
                    obj.remove("listUpdatedAt");
                }
            }
        }
    }
}

/// 记录 JSON 里的 `updatedAt`（字符串时）。
pub fn json_updated_at(obj: &Map<String, Value>) -> Option<&str> {
    obj.get("updatedAt").and_then(Value::as_str)
}

/// `data_json` 原文里的 `updatedAt`；不是 JSON 对象或没有该字段时为 `None`。
pub fn data_json_updated_at(data_json: &str) -> Option<String> {
    match serde_json::from_str::<Value>(data_json) {
        Ok(Value::Object(obj)) => json_updated_at(&obj).map(str::to_string),
        _ => None,
    }
}

// =============================================================================
// 象限
// =============================================================================

/// 象限的字符串别名（大小写不敏感）。`important_urgent` 是历史上接受过的写法。
const QUADRANT_ALIASES: &[(&str, i64)] = &[
    ("urgent_important", 1),
    ("important_urgent", 1),
    ("important_not_urgent", 2),
    ("urgent_not_important", 3),
    ("not_urgent_not_important", 4),
];

/// 接受 `"1"`–`"4"` 或别名。
pub fn parse_quadrant_str(s: &str) -> Option<i64> {
    let t = s.trim();
    if let Ok(n) = t.parse::<i64>() {
        return (1..=4).contains(&n).then_some(n);
    }
    let lower = t.to_ascii_lowercase();
    QUADRANT_ALIASES
        .iter()
        .find(|(a, _)| *a == lower)
        .map(|(_, n)| *n)
}

// =============================================================================
// 时间字段
// =============================================================================

/// 带业务语义的时间字段：决定仅日期输入的默认时刻（K1，与 PC 编辑器一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeField {
    StartTime,
    EndTime,
    NotifyAt,
}

impl TimeField {
    pub fn default_time(self) -> NaiveTime {
        match self {
            TimeField::StartTime => NaiveTime::MIN,
            TimeField::EndTime => NaiveTime::from_hms_opt(23, 59, 0).expect("valid time"),
            TimeField::NotifyAt => NaiveTime::from_hms_opt(9, 0, 0).expect("valid time"),
        }
    }
}

/// todo 上的业务时间字段。
const TODO_TIME_FIELDS: &[(&str, TimeField)] = &[
    ("notifyAt", TimeField::NotifyAt),
    ("startTime", TimeField::StartTime),
    ("endTime", TimeField::EndTime),
];

/// 记录的元信息时间字段（默认时刻 00:00:00）。
const META_TIME_FIELDS: &[&str] = &["createdAt", "updatedAt"];

const DATETIME_HINT: &str = "must be a date/time string 'YYYY-MM-DD HH:MM:SS' (also accepted: \
     'YYYY-MM-DD', 'YYYY-MM-DD HH:MM', 'YYYY-MM-DDTHH:MM[:SS]', optional Z/±HH:MM), \
     or null / \"\" to clear";

// =============================================================================
// 输入校验
// =============================================================================

/// 写入方式：创建时 `title` 必填。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    Create,
    Update,
}

/// 校验失败的详情：未知字段与类型错误。`message()` 生成给客户端的说明。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub unknown: Vec<String>,
    /// `(字段, 说明)`
    pub invalid: Vec<(String, String)>,
    /// 允许写入的字段（含别名），出错时一并告诉客户端。
    pub allowed: Vec<&'static str>,
}

impl ValidationError {
    fn is_empty(&self) -> bool {
        self.unknown.is_empty() && self.invalid.is_empty()
    }

    fn invalid(&mut self, field: &str, msg: impl Into<String>) {
        self.invalid.push((field.to_string(), msg.into()));
    }

    pub fn message(&self) -> String {
        let mut parts = Vec::new();
        if !self.unknown.is_empty() {
            parts.push(format!(
                "unknown field(s): {}; allowed: {}",
                self.unknown.join(", "),
                self.allowed.join(", ")
            ));
        }
        for (field, msg) in &self.invalid {
            parts.push(format!("{}: {}", field, msg));
        }
        parts.join("; ")
    }
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Title,
    NullableString,
    Color,
    Quadrant,
    DateTime(TimeField),
    NonNegativeInt,
    Bool,
    Int,
    RepeatType,
    PositiveInt,
    Weekdays,
    MonthDay,
    /// 待办所属清单的 id（i64 ≥ 1；是否指向未删除的清单由 API 层查库判断）。`null` 不接受：
    /// 写入只能把清单设成已知（契约 §12-6），响应里也从不带出 `listId: null`。
    ListId,
    /// 64 位整数（清单的 `sortOrder`：PC 端是 i64）。
    LongInt,
    /// 清单名称（契约 §6：去首尾空白、非空、≤ 50 个字）。
    ListName,
}

/// todo 可写字段（K6）。
const TODO_FIELDS: &[(&str, Kind)] = &[
    ("title", Kind::Title),
    ("description", Kind::NullableString),
    ("color", Kind::Color),
    ("quadrant", Kind::Quadrant),
    ("notifyAt", Kind::DateTime(TimeField::NotifyAt)),
    ("startTime", Kind::DateTime(TimeField::StartTime)),
    ("endTime", Kind::DateTime(TimeField::EndTime)),
    ("notifyBefore", Kind::NonNegativeInt),
    ("notified", Kind::Bool),
    ("completed", Kind::Bool),
    ("sortOrder", Kind::Int),
    ("repeatEnabled", Kind::Bool),
    ("repeatType", Kind::RepeatType),
    ("repeatInterval", Kind::PositiveInt),
    ("repeatWeekdays", Kind::Weekdays),
    ("repeatMonthDay", Kind::MonthDay),
    ("listId", Kind::ListId),
];

/// todo 输入别名：`(别名, 规范字段)`。同时给了规范字段时以规范字段为准。
const TODO_ALIASES: &[(&str, &str)] = &[
    ("dueDate", "endTime"),
    ("priority", "color"),
    ("notes", "description"),
];

/// 服务端维护的字段与只读派生字段：写入时忽略（方便客户端"读出来改完整包写回"）。
/// `listUpdatedAt` 是清单归属的版本（契约 §13-2），只在显式设置清单时由服务端刷新；两个章同样只由服务端盖。
const TODO_IGNORED: &[&str] = &[
    "id",
    "createdAt",
    "updatedAt",
    "listUpdatedAt",
    SORT_STAMP_KEY,
    REMIND_STAMP_KEY,
    "seq",
    "subtasks",
    "subtaskCount",
];

/// subtask 可写字段（K6）。`parentId` 单独处理：只能等于当前父待办。
const SUBTASK_FIELDS: &[(&str, Kind)] = &[
    ("title", Kind::Title),
    ("content", Kind::NullableString),
    ("completed", Kind::Bool),
    ("sortOrder", Kind::Int),
];

const SUBTASK_IGNORED: &[&str] = &["id", "createdAt", "updatedAt", SORT_STAMP_KEY];

/// 清单可写字段（契约 §10）。
const LIST_FIELDS: &[(&str, Kind)] = &[("name", Kind::ListName), ("sortOrder", Kind::LongInt)];

const LIST_IGNORED: &[&str] = &["id", "createdAt", "updatedAt"];

fn as_i32(v: &Value) -> Option<i64> {
    v.as_i64().filter(|n| i32::try_from(*n).is_ok())
}

/// 把 `"1, 3,5"` / `[1, 3, 5]` 规范成 `"1,3,5"`（升序去重）；空列表 → `None`。
fn normalize_weekdays(v: &Value) -> Result<Option<String>, ()> {
    let mut days: Vec<i64> = match v {
        Value::String(s) if s.trim().is_empty() => return Ok(None),
        Value::String(s) => s
            .split(',')
            .filter(|p| !p.trim().is_empty())
            .map(|p| p.trim().parse::<i64>().map_err(|_| ()))
            .collect::<Result<_, _>>()?,
        Value::Array(items) => items
            .iter()
            .map(|i| i.as_i64().ok_or(()))
            .collect::<Result<_, _>>()?,
        _ => return Err(()),
    };
    if days.iter().any(|d| !(1..=7).contains(d)) {
        return Err(());
    }
    days.sort_unstable();
    days.dedup();
    if days.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        days.iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(","),
    ))
}

/// 按字段类型校验并规范化一个值。`Err` 是给客户端看的说明。
fn coerce(kind: Kind, v: &Value, tz: Tz) -> Result<Value, String> {
    match kind {
        Kind::Title => match v.as_str() {
            Some(s) if !s.trim().is_empty() => Ok(json!(s)),
            _ => Err("must be a non-empty string".into()),
        },
        Kind::NullableString => match v {
            Value::Null | Value::String(_) => Ok(v.clone()),
            _ => Err("must be a string or null".into()),
        },
        Kind::Color => match v.as_str().map(str::trim) {
            Some(s) if is_hex_color(s) => Ok(json!(s.to_ascii_uppercase())),
            _ => Err("must be a hex color '#RRGGBB', e.g. \"#EF4444\"".into()),
        },
        Kind::Quadrant => {
            let n = match v {
                Value::Number(_) => v.as_i64().filter(|n| (1..=4).contains(n)),
                Value::String(s) => parse_quadrant_str(s),
                _ => None,
            };
            n.map(|n| json!(n)).ok_or_else(|| {
                "must be 1-4 or one of urgent_important, important_not_urgent, \
                 urgent_not_important, not_urgent_not_important"
                    .into()
            })
        }
        Kind::DateTime(field) => match v {
            Value::Null => Ok(Value::Null),
            Value::String(s) if s.trim().is_empty() => Ok(Value::Null),
            Value::String(s) => normalize_datetime(s, tz, field.default_time())
                .map(Value::String)
                .ok_or_else(|| DATETIME_HINT.into()),
            _ => Err(DATETIME_HINT.into()),
        },
        Kind::NonNegativeInt => as_i32(v)
            .filter(|n| *n >= 0)
            .map(|n| json!(n))
            .ok_or_else(|| "must be an integer >= 0".into()),
        Kind::Bool => v
            .as_bool()
            .map(|b| json!(b))
            .ok_or_else(|| "must be true or false".into()),
        Kind::Int => as_i32(v)
            .map(|n| json!(n))
            .ok_or_else(|| "must be an integer (32-bit)".into()),
        Kind::RepeatType => match v {
            Value::Null => Ok(Value::Null),
            Value::String(s) if s.trim().is_empty() => Ok(Value::Null),
            Value::String(s) => {
                let lower = s.trim().to_ascii_lowercase();
                if matches!(lower.as_str(), "daily" | "weekly" | "monthly") {
                    Ok(json!(lower))
                } else {
                    Err("must be daily, weekly, monthly or null".into())
                }
            }
            _ => Err("must be daily, weekly, monthly or null".into()),
        },
        Kind::PositiveInt => as_i32(v)
            .filter(|n| *n >= 1)
            .map(|n| json!(n))
            .ok_or_else(|| "must be an integer >= 1".into()),
        Kind::Weekdays => {
            if v.is_null() {
                return Ok(Value::Null);
            }
            normalize_weekdays(v).map(|d| json!(d)).map_err(|_| {
                "must be weekdays 1-7 (1 = Monday) as \"1,3,5\" or [1, 3, 5], or null".into()
            })
        }
        Kind::MonthDay => match v {
            Value::Null => Ok(Value::Null),
            _ => v
                .as_i64()
                .filter(|d| (1..=31).contains(d))
                .map(|d| json!(d))
                .ok_or_else(|| "must be an integer 1-31 or null".into()),
        },
        Kind::ListId => v
            .as_i64()
            .filter(|id| *id >= 1)
            .map(|id| json!(id))
            .ok_or_else(|| "must be a list id: an integer >= 1 (see GET /lists)".into()),
        Kind::LongInt => v
            .as_i64()
            .map(|n| json!(n))
            .ok_or_else(|| "must be an integer".into()),
        Kind::ListName => match v.as_str() {
            Some(s) => normalize_list_name(s)
                .map(|name| json!(name))
                .map_err(String::from),
            None => Err("must be a string".into()),
        },
    }
}

fn is_hex_color(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7 && b[0] == b'#' && b[1..].iter().all(u8::is_ascii_hexdigit)
}

fn allowed_list(
    fields: &[(&'static str, Kind)],
    aliases: &[(&'static str, &'static str)],
) -> Vec<&'static str> {
    fields
        .iter()
        .map(|(f, _)| *f)
        .chain(aliases.iter().map(|(a, _)| *a))
        .collect()
}

/// 校验 `POST /todos` / `PATCH /todos/:id` 的 body，返回只含规范字段、值已规范化的补丁。
///
/// - 未知字段、类型错误 → `Err`（列出全部问题与允许的字段）
/// - 别名：`dueDate`→`endTime`（仅日期 → 23:59:00）、`priority`(high/medium/low)→`color`、
///   `notes`→`description`；同时给了规范字段时以规范字段为准；`priority: null` 忽略
///   （读出的派生值对自定义颜色是 null，原样写回不报错）
/// - `id` / `createdAt` / `updatedAt` / `seq` / `subtasks` / `subtaskCount` 与各版本字段忽略
/// - 创建时 `title` 必填
/// - `listId` 只校验类型（整数 ≥ 1）；是否指向未删除的清单要查库，由 API 层判断
///   （不存在 → [`list_not_found_error`]）。不带 `listId` 的 PATCH 不改变清单（已知还是已知、
///   未知还是未知，契约 §12-6）
pub fn validate_todo_input(
    body: &Value,
    mode: WriteMode,
    tz: Tz,
) -> Result<Map<String, Value>, ValidationError> {
    let mut err = ValidationError {
        allowed: allowed_list(TODO_FIELDS, TODO_ALIASES),
        ..Default::default()
    };
    let Value::Object(input) = body else {
        err.invalid("body", "must be a JSON object");
        return Err(err);
    };

    let mut out = Map::new();
    let mut alias_values: Vec<(&str, Value)> = Vec::new();
    for (key, value) in input {
        if TODO_IGNORED.contains(&key.as_str()) {
            continue;
        }
        if let Some((_, kind)) = TODO_FIELDS.iter().find(|(f, _)| f == key) {
            match coerce(*kind, value, tz) {
                Ok(v) => {
                    out.insert(key.clone(), v);
                }
                Err(msg) => err.invalid(key, msg),
            }
            continue;
        }
        match key.as_str() {
            "dueDate" => match coerce(Kind::DateTime(TimeField::EndTime), value, tz) {
                Ok(v) => alias_values.push(("endTime", v)),
                Err(msg) => err.invalid(key, msg),
            },
            "priority" => match value {
                Value::Null => {}
                Value::String(s) => match Priority::parse(s) {
                    Some(p) => alias_values.push(("color", json!(p.color()))),
                    None => err.invalid(key, "must be high, medium, low (or null)"),
                },
                _ => err.invalid(key, "must be high, medium, low (or null)"),
            },
            "notes" => match coerce(Kind::NullableString, value, tz) {
                Ok(v) => alias_values.push(("description", v)),
                Err(msg) => err.invalid(key, msg),
            },
            _ => err.unknown.push(key.clone()),
        }
    }
    for (canonical, v) in alias_values {
        out.entry(canonical.to_string()).or_insert(v);
    }
    if mode == WriteMode::Create && !out.contains_key("title") && !input.contains_key("title") {
        err.invalid("title", "is required");
    }
    if err.is_empty() {
        Ok(out)
    } else {
        Err(err)
    }
}

/// PATCH 的别名补充规则：body 里同时有别名与规范字段时，规范字段**没有改动**（等于当前
/// 存储值）而别名给出了不同的值 → 以别名为准。
///
/// 典型场景是"读出来改完整包写回"：客户端把读到的对象里的 `priority` 改成 `high` 再整包
/// PATCH，对象里还带着原来的 `color`。按"规范字段优先"会静默忽略这次修改；规范字段确实
/// 被改过时仍以规范字段为准（K6）。`body` 必须已经通过 `validate_todo_input`。
pub fn apply_shadowed_aliases(
    patch: &mut Map<String, Value>,
    body: &Value,
    current: &Map<String, Value>,
    tz: Tz,
) {
    let Value::Object(input) = body else {
        return;
    };
    for (alias, canonical) in TODO_ALIASES {
        let (Some(alias_raw), true) = (input.get(*alias), input.contains_key(*canonical)) else {
            continue;
        };
        let unchanged =
            patch.get(*canonical) == Some(current.get(*canonical).unwrap_or(&Value::Null));
        if !unchanged {
            continue;
        }
        let alias_value = match *alias {
            "priority" => alias_raw
                .as_str()
                .and_then(Priority::parse)
                .map(|p| json!(p.color())),
            "dueDate" => coerce(Kind::DateTime(TimeField::EndTime), alias_raw, tz).ok(),
            "notes" => coerce(Kind::NullableString, alias_raw, tz).ok(),
            _ => None,
        };
        if let Some(v) = alias_value {
            patch.insert(canonical.to_string(), v);
        }
    }
}

/// 校验 `POST /todos/:id/subtasks` / `PATCH /subtasks/:id` 的 body。
///
/// `parentId` 不是可写字段：给了且不等于 `parent_id`（当前 / 路径里的父待办）→ 400；
/// 等于时忽略（客户端原样写回读到的对象）。
pub fn validate_subtask_input(
    body: &Value,
    mode: WriteMode,
    parent_id: i64,
) -> Result<Map<String, Value>, ValidationError> {
    let mut err = ValidationError {
        allowed: allowed_list(SUBTASK_FIELDS, &[]),
        ..Default::default()
    };
    let Value::Object(input) = body else {
        err.invalid("body", "must be a JSON object");
        return Err(err);
    };
    // 子任务没有时间类字段，时区不影响校验
    let tz = chrono_tz::UTC;
    let mut out = Map::new();
    for (key, value) in input {
        if SUBTASK_IGNORED.contains(&key.as_str()) {
            continue;
        }
        if key == "parentId" {
            let same = match value {
                Value::Number(_) => value.as_i64() == Some(parent_id),
                Value::String(s) => s.trim().parse::<i64>().ok() == Some(parent_id),
                _ => false,
            };
            if !same {
                err.invalid(
                    key,
                    format!(
                        "cannot be changed (subtask belongs to todo {}); delete it and create a new one under the other todo",
                        parent_id
                    ),
                );
            }
            continue;
        }
        match SUBTASK_FIELDS.iter().find(|(f, _)| f == key) {
            Some((_, kind)) => match coerce(*kind, value, tz) {
                Ok(v) => {
                    out.insert(key.clone(), v);
                }
                Err(msg) => err.invalid(key, msg),
            },
            None => err.unknown.push(key.clone()),
        }
    }
    if mode == WriteMode::Create && !input.contains_key("title") {
        err.invalid("title", "is required");
    }
    if err.is_empty() {
        Ok(out)
    } else {
        Err(err)
    }
}

/// 待办的 `listId` 指向不存在（含已删除）的清单时的 400（契约 §10：`清单不存在`）。
pub fn list_not_found_error() -> ValidationError {
    ValidationError {
        unknown: Vec::new(),
        invalid: vec![("listId".to_string(), LIST_NOT_FOUND.to_string())],
        allowed: allowed_list(TODO_FIELDS, TODO_ALIASES),
    }
}

/// 校验 `POST /lists` / `PATCH /lists/:id` 的 body：只接受 `name` / `sortOrder`
/// （`id` / `createdAt` / `updatedAt` 忽略，其它字段 400）。`name` 按契约 §6 去首尾空白后
/// 写入；创建时必填。重名（要查库）由 API 层判断。
pub fn validate_list_input(
    body: &Value,
    mode: WriteMode,
) -> Result<Map<String, Value>, ValidationError> {
    let mut err = ValidationError {
        allowed: allowed_list(LIST_FIELDS, &[]),
        ..Default::default()
    };
    let Value::Object(input) = body else {
        err.invalid("body", "must be a JSON object");
        return Err(err);
    };
    // 清单没有业务时间字段，时区不影响校验
    let tz = chrono_tz::UTC;
    let mut out = Map::new();
    for (key, value) in input {
        if LIST_IGNORED.contains(&key.as_str()) {
            continue;
        }
        match LIST_FIELDS.iter().find(|(f, _)| f == key) {
            Some((_, kind)) => match coerce(*kind, value, tz) {
                Ok(v) => {
                    out.insert(key.clone(), v);
                }
                Err(msg) => err.invalid(key, msg),
            },
            None => err.unknown.push(key.clone()),
        }
    }
    if mode == WriteMode::Create && !input.contains_key("name") {
        err.invalid("name", "is required");
    }
    if err.is_empty() {
        Ok(out)
    } else {
        Err(err)
    }
}

/// 新建 todo 的完整记录（PC 导出的形态，所有字段齐全），再叠加已校验的补丁。新建总是已知归属：
/// `listId` 缺省为默认清单，`listUpdatedAt = now`（契约 §12-6 / §13-2）；排序与提醒的版本同样是 `now`。
pub fn new_todo_record(id: i64, patch: &Map<String, Value>, now: &str) -> Map<String, Value> {
    let mut obj = json!({
        "id": id,
        "title": "",
        "description": null,
        "color": DEFAULT_TODO_COLOR,
        "quadrant": 4,
        "notifyAt": null,
        "notifyBefore": 0,
        "notified": false,
        "completed": false,
        "sortOrder": 0,
        "startTime": null,
        "endTime": null,
        "createdAt": now,
        "updatedAt": now,
        "repeatEnabled": false,
        "repeatType": null,
        "repeatInterval": 1,
        "repeatWeekdays": null,
        "repeatMonthDay": null,
        "listId": DEFAULT_LIST_ID,
        "listUpdatedAt": now,
    })
    .as_object()
    .cloned()
    .unwrap_or_default();
    crate::util::merge_json_shallow(&mut obj, patch);
    // 补丁里的时间已经是规范格式，时区不影响盖章
    field_groups::stamp_new_record(&mut obj, true, now, chrono_tz::UTC);
    obj
}

/// 新建 subtask 的完整记录（PC 导出的形态），再叠加已校验的补丁。
pub fn new_subtask_record(
    id: i64,
    parent_id: i64,
    patch: &Map<String, Value>,
    now: &str,
) -> Map<String, Value> {
    let mut obj = json!({
        "id": id,
        "parentId": parent_id,
        "title": "",
        "content": null,
        "completed": false,
        "sortOrder": 0,
        "createdAt": now,
        "updatedAt": now,
    })
    .as_object()
    .cloned()
    .unwrap_or_default();
    crate::util::merge_json_shallow(&mut obj, patch);
    field_groups::stamp_new_record(&mut obj, false, now, chrono_tz::UTC);
    obj
}

/// 除了排序与清单归属（各有自己的版本）之外还有没有别的改动。没有就不刷新整条记录的 `updatedAt`
/// （同步契约 §3.3.1）：刷新了，云端手里还没更新的旧标题就会跟着"变新"，盖掉别的设备刚改好的内容。
pub fn changed_beyond_order_and_list(
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> bool {
    before
        .keys()
        .chain(after.keys())
        .filter(|key| !matches!(key.as_str(), "sortOrder" | "listId" | "listUpdatedAt"))
        .any(|key| before.get(key) != after.get(key))
}

/// 把已校验的补丁应用到现有 todo 上，并按 PC 的规则联动（`now` 是 `tz` 下的本地墙钟）：
/// - `notifyAt` 改了 → `notified = false`（新时间要重新提醒，与 PC `todo::update` 一致）
/// - 只改了 `notifyBefore`、不是重复提醒，且新的触发时刻还没到 → `notified = false`
///   （已经过了就不动，免得改完立刻补弹一次；与 PC 同一条规则）
/// - 以上两条在客户端把 `notified` 改成**与原值不同**的值时不生效，以客户端为准。与原值相同
///   只是"读出来改几个字段后整包写回"原样带回来的，不算指定，否则提醒会被静默吞掉
/// - 开启重复（`repeatEnabled: true`）而没显式给 `notifyBefore` → `notifyBefore = 0`
///   （重复提醒按 notifyAt 准点触发，与 PC 一致）
pub fn apply_todo_patch(
    obj: &mut Map<String, Value>,
    patch: &Map<String, Value>,
    now: &str,
    tz: Tz,
) {
    let notify_changed = patch
        .get("notifyAt")
        .is_some_and(|new| obj.get("notifyAt").unwrap_or(&Value::Null) != new);
    let notify_before_changed =
        patch.contains_key("notifyBefore") && notify_before(patch) != notify_before(obj);
    let notified = |o: &Map<String, Value>| o.get("notified") == Some(&json!(true));
    let notified_by_client = patch.contains_key("notified") && notified(patch) != notified(obj);
    crate::util::merge_json_shallow(obj, patch);
    let rearm = notify_changed || (notify_before_changed && reminder_is_ahead(obj, now, tz));
    if rearm && !notified_by_client {
        obj.insert("notified".into(), json!(false));
    }
    if patch.get("repeatEnabled") == Some(&json!(true)) && !patch.contains_key("notifyBefore") {
        obj.insert("notifyBefore".into(), json!(0));
    }
}

/// 提前量（分钟）；缺失 / null 按 0。
fn notify_before(obj: &Map<String, Value>) -> i64 {
    obj.get("notifyBefore").and_then(Value::as_i64).unwrap_or(0)
}

/// 非重复提醒的触发时刻（`notifyAt` 减提前量）是否严格晚于 `now`。没有合法的 `notifyAt`
/// 或开启了重复都返回 `false`。
fn reminder_is_ahead(obj: &Map<String, Value>, now: &str, tz: Tz) -> bool {
    if obj.get("repeatEnabled") == Some(&json!(true)) {
        return false;
    }
    let fire_at = obj
        .get("notifyAt")
        .and_then(Value::as_str)
        .and_then(|s| parse_datetime(s, tz, TimeField::NotifyAt.default_time()))
        .and_then(|at| at.checked_sub_signed(TimeDelta::try_minutes(notify_before(obj))?));
    match (fire_at, parse_datetime(now, tz, NaiveTime::MIN)) {
        (Some(fire_at), Some(now)) => fire_at > now,
        _ => false,
    }
}

// =============================================================================
// 待办清单（多清单；契约 .trellis/tasks/11-09-multi-list-windows/contract.md）
// =============================================================================

/// 默认清单的 id（契约 §2）：固定为 1，可改名、不可删除；`entityId = 1` 的清单墓碑一律忽略。
pub const DEFAULT_LIST_ID: i64 = 1;
/// 默认清单的初始名字（与 PC 迁移 v31 建出的一致）。
pub const DEFAULT_LIST_NAME: &str = "待办清单";
/// 默认清单的初始 `createdAt` / `updatedAt`：固定的早时间，两端各自建出的 id 1 不互相"抢"，
/// 任何一次改名（新的 `updatedAt` 一定晚于它）都胜出。
pub const DEFAULT_LIST_TIME: &str = "2000-01-01 00:00:00";
/// 清单名称的长度上限（去首尾空白后按 `char` 计，契约 §6）。
pub const LIST_NAME_MAX_CHARS: usize = 50;
/// 与 PC 一致的错误文案（契约 §6 / §10）。
pub const LIST_NAME_EMPTY: &str = "清单名称不能为空";
pub const LIST_NAME_TOO_LONG: &str = "清单名称不能超过 50 个字";
pub const LIST_NOT_FOUND: &str = "清单不存在";

/// 规范化清单名称（契约 §6）：去首尾空白；空 → [`LIST_NAME_EMPTY`]，超过
/// [`LIST_NAME_MAX_CHARS`] 个字 → [`LIST_NAME_TOO_LONG`]。
pub fn normalize_list_name(raw: &str) -> Result<String, &'static str> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(LIST_NAME_EMPTY);
    }
    if name.chars().count() > LIST_NAME_MAX_CHARS {
        return Err(LIST_NAME_TOO_LONG);
    }
    Ok(name.to_string())
}

/// 同名比较用的键（契约 §6）：去首尾空白后不区分大小写（Unicode 小写）。
pub fn list_name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// 清单记录的完整形态（同步文档 `todoLists` 的元素）：`{id, name, sortOrder, createdAt, updatedAt}`。
pub fn new_list_record(id: i64, name: &str, sort_order: i64, now: &str) -> Map<String, Value> {
    json!({
        "id": id,
        "name": name,
        "sortOrder": sort_order,
        "createdAt": now,
        "updatedAt": now,
    })
    .as_object()
    .cloned()
    .unwrap_or_default()
}

/// 默认清单的初始记录：`name = "待办清单"`、`sortOrder = 0`、时间都是 [`DEFAULT_LIST_TIME`]。
pub fn default_list_record() -> Map<String, Value> {
    new_list_record(DEFAULT_LIST_ID, DEFAULT_LIST_NAME, 0, DEFAULT_LIST_TIME)
}

/// 还是初始值的默认清单（id 1、规范化后的 `updatedAt` 不晚于 [`DEFAULT_LIST_TIME`]）：每个写入方
/// 都会按同样的值补建它，所以远端缺它不算"远端落后"，本地只有它也不算"有待同步的内容"
/// ——否则每个还没有清单信息的远端文档都会触发一次没有意义的上传。
pub fn is_pristine_default_list(id: &str, canonical_updated_at: &str) -> bool {
    id.parse::<i64>() == Ok(DEFAULT_LIST_ID) && canonical_updated_at <= DEFAULT_LIST_TIME
}

// =============================================================================
// 存量数据归一化
// =============================================================================

/// 一条记录归一化的结果。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NormalizeOutcome {
    /// 改变了 PC 看到的内容（别名转换、修复会让 PC 反序列化失败的类型等）：
    /// 必须刷新 `updatedAt` 并标脏，让修复传播出去。
    pub semantic: bool,
    /// 只改了表示形式（时间格式、去掉 PC 不认识的冗余键）：原地改写即可，不刷新
    /// `updatedAt`——否则会用一次纯格式修改在 LWW 里压过 PC 还没同步上来的真实编辑。
    pub format: bool,
}

/// 仅格式的时间规范化：可解析的非规范时间串 → 规范格式；空串、无法解析的值、非字符串
/// 一律不动。返回是否改动。合并远端记录时用（不改语义，不动其它字段）。提醒章里的内容本来就按
/// 规范时间算，改了 `notifyAt` 的写法不用重新盖章。
pub fn canonicalize_record_times(obj: &mut Map<String, Value>, is_todo: bool, tz: Tz) -> bool {
    let mut changed = false;
    let fields: Vec<(&str, NaiveTime)> = if is_todo {
        TODO_TIME_FIELDS
            .iter()
            .map(|(f, k)| (*f, k.default_time()))
            .chain(META_TIME_FIELDS.iter().map(|f| (*f, NaiveTime::MIN)))
            .chain(std::iter::once(("listUpdatedAt", NaiveTime::MIN)))
            .collect()
    } else {
        META_TIME_FIELDS
            .iter()
            .map(|f| (*f, NaiveTime::MIN))
            .collect()
    };
    for (field, default_time) in fields {
        let Some(Value::String(s)) = obj.get(field) else {
            continue;
        };
        if s.trim().is_empty() || is_canonical(s) {
            continue;
        }
        if let Some(canonical) = normalize_datetime(s, tz, default_time) {
            obj.insert(field.to_string(), json!(canonical));
            changed = true;
        }
    }
    changed
}

fn is_canonical(s: &str) -> bool {
    chrono::NaiveDateTime::parse_from_str(s, CANONICAL_FORMAT).is_ok() && s.len() == 19
}

fn bool_like(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
        _ => false,
    }
}

fn int_like(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
    .filter(|n| i32::try_from(*n).is_ok())
}

struct Fixer<'a> {
    obj: &'a mut Map<String, Value>,
    out: NormalizeOutcome,
    tz: Tz,
}

impl Fixer<'_> {
    fn set(&mut self, field: &str, v: Value, semantic: bool) {
        if self.obj.get(field) == Some(&v) {
            return;
        }
        self.obj.insert(field.to_string(), v);
        if semantic {
            self.out.semantic = true;
        } else {
            self.out.format = true;
        }
    }

    fn remove(&mut self, field: &str) -> Option<Value> {
        let v = self.obj.remove(field);
        if v.is_some() {
            // PC 从不认识这些键（往返会被丢掉），删掉只是表示形式的变化
            self.out.format = true;
        }
        v
    }

    fn id(&mut self, row_id: &str) {
        let Ok(id) = row_id.parse::<i64>() else {
            return;
        };
        if self.obj.get("id").and_then(Value::as_i64) != Some(id) {
            self.set("id", json!(id), true);
        }
    }

    fn title(&mut self) {
        match self.obj.get("title") {
            Some(Value::String(_)) => {}
            Some(Value::Number(n)) => {
                let s = n.to_string();
                self.set("title", json!(s), true);
            }
            Some(Value::Bool(b)) => {
                let s = b.to_string();
                self.set("title", json!(s), true);
            }
            _ => self.set("title", json!(UNTITLED), true),
        }
    }

    /// 可空字符串字段：非字符串的值转成字符串（数组 / 对象序列化成 JSON）。
    fn nullable_string(&mut self, field: &str) {
        match self.obj.get(field) {
            None | Some(Value::Null) | Some(Value::String(_)) => {}
            Some(other) => {
                let s = match other {
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    v => v.to_string(),
                };
                self.set(field, json!(s), true);
            }
        }
    }

    fn color(&mut self) {
        match self.obj.get("color") {
            None => {}
            Some(Value::String(s)) if is_hex_color(s.trim()) => {
                let up = s.trim().to_ascii_uppercase();
                self.set("color", json!(up), false);
            }
            _ => self.set("color", json!(PC_FALLBACK_COLOR), true),
        }
    }

    fn quadrant(&mut self) {
        let fixed = match self.obj.get("quadrant") {
            None => return,
            Some(v @ Value::Number(_)) => match v.as_i64() {
                Some(n) if (1..=4).contains(&n) => return,
                _ => int_like(v).filter(|n| (1..=4).contains(n)).unwrap_or(4),
            },
            Some(Value::String(s)) => parse_quadrant_str(s).unwrap_or(4),
            Some(_) => 4,
        };
        self.set("quadrant", json!(fixed), true);
    }

    fn bool_field(&mut self, field: &str) {
        match self.obj.get(field) {
            None | Some(Value::Bool(_)) => {}
            Some(v) => {
                let b = bool_like(v);
                self.set(field, json!(b), true);
            }
        }
    }

    fn int_field(&mut self, field: &str, default: i64, min: Option<i64>) {
        let Some(v) = self.obj.get(field) else {
            return;
        };
        if v.as_i64()
            .is_some_and(|n| i32::try_from(n).is_ok() && min.is_none_or(|m| n >= m))
        {
            return;
        }
        let fixed = int_like(v)
            .filter(|n| min.is_none_or(|m| *n >= m))
            .unwrap_or(default);
        self.set(field, json!(fixed), true);
    }

    fn nullable_int_field(&mut self, field: &str, range: std::ops::RangeInclusive<i64>) {
        match self.obj.get(field) {
            None | Some(Value::Null) => {}
            Some(v) => {
                if v.as_i64().is_some_and(|n| range.contains(&n)) {
                    return;
                }
                let fixed = int_like(v).filter(|n| range.contains(n));
                self.set(field, json!(fixed), true);
            }
        }
    }

    fn time_field(&mut self, field: &str, default_time: NaiveTime) {
        match self.obj.get(field) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if s.trim().is_empty() => self.set(field, Value::Null, true),
            Some(Value::String(s)) => {
                if is_canonical(s) {
                    return;
                }
                match normalize_datetime(s, self.tz, default_time) {
                    Some(c) => self.set(field, json!(c), false),
                    None => {
                        tracing::warn!(
                            target: "minitodo_cloud::model",
                            "drop unparseable {} {:?}", field, s
                        );
                        self.set(field, Value::Null, true);
                    }
                }
            }
            Some(_) => self.set(field, Value::Null, true),
        }
    }

    /// createdAt / updatedAt：PC 要求是字符串。坏值改成 `fallback`（规范格式）。
    fn meta_time(&mut self, field: &str, fallback: &str) {
        match self.obj.get(field) {
            None => {}
            Some(Value::String(s)) if is_canonical(s) => {}
            Some(Value::String(s)) => match normalize_datetime(s, self.tz, NaiveTime::MIN) {
                Some(c) => self.set(field, json!(c), false),
                None => self.set(field, json!(fallback), true),
            },
            Some(_) => self.set(field, json!(fallback), true),
        }
    }

    fn repeat_type(&mut self) {
        match self.obj.get("repeatType") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => {
                let t = s.trim().to_ascii_lowercase();
                if t.is_empty() {
                    self.set("repeatType", Value::Null, true);
                } else if matches!(t.as_str(), "daily" | "weekly" | "monthly") && t != *s {
                    self.set("repeatType", json!(t), true);
                }
            }
            Some(_) => self.set("repeatType", Value::Null, true),
        }
    }

    fn weekdays(&mut self) {
        match self.obj.get("repeatWeekdays") {
            None | Some(Value::Null) | Some(Value::String(_)) => {}
            Some(v) => {
                let fixed = normalize_weekdays(v).ok().flatten();
                self.set("repeatWeekdays", json!(fixed), true);
            }
        }
    }

    /// `listId`（契约 §12）：缺失 = 未知，不替它补值；`null` 也是未知，统一成缺失（仅格式）。
    /// 字符串 / 小数 / 布尔会让 PC 整条反序列化失败：读得出整数的改成整数，读不出的去掉
    /// （变成未知，**不**猜成默认清单）。
    fn list_id(&mut self) {
        let fixed = match self.obj.get("listId") {
            None => return,
            Some(Value::Null) => {
                self.remove("listId");
                return;
            }
            Some(v) if v.as_i64().is_some() => return,
            Some(Value::Number(n)) => n
                .as_f64()
                .filter(|f| f.fract() == 0.0 && f.abs() < 9.0e15)
                .map(|f| f as i64),
            Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
            Some(_) => None,
        };
        match fixed {
            Some(id) => self.set("listId", json!(id), true),
            None => {
                self.obj.remove("listId");
                self.out.semantic = true;
            }
        }
    }

    /// `listUpdatedAt`（契约 §13）：只在清单已知时有意义——未知时去掉（仅格式）；null 去掉（仅格式）；
    /// 可解析的时间统一成规范格式（仅格式），无法解析的字符串不动（等同"已知但没有时间"）；
    /// 数字 / 布尔等会让 PC 整条反序列化失败，去掉（语义修复）。存量缺它的已知归属不补时间。
    fn list_updated_at(&mut self) {
        let unknown = list_id_state(self.obj) == ListIdState::Unknown;
        let canonical = match self.obj.get("listUpdatedAt") {
            None => return,
            Some(Value::String(s)) if !unknown => {
                if is_canonical(s) {
                    return;
                }
                match normalize_datetime(s, self.tz, NaiveTime::MIN) {
                    Some(c) => c,
                    None => return,
                }
            }
            Some(v) if unknown || v.is_null() => {
                self.remove("listUpdatedAt");
                return;
            }
            Some(_) => {
                self.obj.remove("listUpdatedAt");
                self.out.semantic = true;
                return;
            }
        };
        self.set("listUpdatedAt", json!(canonical), false);
    }
}

/// 归一化缓存里的一条 todo（存量数据修复，见模块注释）。`row_id` 是表主键，
/// `row_updated_at` 是 `updated_at` 列（规范格式），坏的 createdAt / updatedAt 用它兜底。
///
/// 旧版 API 写进来的别名字段：
/// - `priority`：能识别的优先级且当前颜色缺失 / 无效 / 是三种优先级色之一 → `color` =
///   优先级色（缓存里还留着 `priority` 说明 PC 没有编辑过这条——PC 往返会丢掉它——所以
///   它代表 AI 最近一次明确的意图；旧版 API 新建时 color 默认 `#10B981` 并非用户选择）；
///   当前是自定义颜色时保留颜色
/// - `dueDate` → `endTime`（同理以 `dueDate` 为准：旧版 API 的过滤 / 排序都以它为主）
/// - `notes` → `description`（description 为空时直接替换，否则追加在后面，不丢内容）
///
/// 字段类型修复只针对会让 PC 反序列化整条失败的情况；未知字段原样保留（可能是更新版本
/// PC 的新字段）。
pub fn normalize_stored_todo(
    obj: &mut Map<String, Value>,
    tz: Tz,
    row_id: &str,
    row_updated_at: &str,
) -> NormalizeOutcome {
    let mut f = Fixer {
        obj,
        out: NormalizeOutcome::default(),
        tz,
    };

    // ---- 旧版 API 的别名字段 ----
    if let Some(p) = f.remove("priority") {
        if let Some(priority) = p.as_str().and_then(Priority::parse) {
            let keep_custom = match f.obj.get("color") {
                Some(Value::String(c)) => {
                    is_hex_color(c.trim()) && Priority::from_color(c).is_none()
                }
                _ => false,
            };
            if !keep_custom {
                f.set("color", json!(priority.color()), true);
            }
        }
    }
    if let Some(due) = f.remove("dueDate") {
        match due {
            Value::String(s) if !s.trim().is_empty() => {
                match normalize_datetime(&s, tz, TimeField::EndTime.default_time()) {
                    Some(c) => f.set("endTime", json!(c), true),
                    None => tracing::warn!(
                        target: "minitodo_cloud::model",
                        "todo {}: drop unparseable legacy dueDate {:?}", row_id, s
                    ),
                }
            }
            _ => {}
        }
    }
    if let Some(notes) = f.remove("notes") {
        let notes = match notes {
            Value::String(s) => s,
            Value::Null => String::new(),
            other => other.to_string(),
        };
        if !notes.trim().is_empty() {
            let merged = match f.obj.get("description") {
                Some(Value::String(d)) if !d.trim().is_empty() => {
                    if d.contains(notes.trim()) {
                        d.clone()
                    } else {
                        format!("{}\n\n{}", d, notes)
                    }
                }
                _ => notes,
            };
            f.set("description", json!(merged), true);
        }
    }
    // 只读 / 派生字段不入库
    f.remove("seq");
    f.remove("subtaskCount");
    f.remove("subtasks");

    // ---- PC 强类型反序列化会失败的类型 ----
    f.id(row_id);
    f.title();
    f.nullable_string("description");
    f.color();
    f.quadrant();
    f.int_field("notifyBefore", 0, None);
    f.bool_field("notified");
    f.bool_field("completed");
    f.int_field("sortOrder", 0, None);
    f.bool_field("repeatEnabled");
    f.repeat_type();
    f.int_field("repeatInterval", 1, Some(1));
    f.weekdays();
    f.nullable_int_field("repeatMonthDay", 1..=31);
    f.list_id();
    f.list_updated_at();

    // ---- 时间：可解析的统一成规范格式（仅格式），坏值置空（语义修复） ----
    for (field, kind) in TODO_TIME_FIELDS {
        f.time_field(field, kind.default_time());
    }
    let fallback = row_updated_at.to_string();
    f.meta_time("createdAt", &fallback);
    f.meta_time("updatedAt", &fallback);

    f.out
}

/// 归一化缓存里的一条 subtask。`parentId` 对齐到所属 todo（行的 `todo_id` 列；
/// 嵌套关系就是父子关系，PC 合并时也以外层 todo 为准，所以这只是表示形式的修正）。
pub fn normalize_stored_subtask(
    obj: &mut Map<String, Value>,
    tz: Tz,
    row_id: &str,
    row_todo_id: &str,
    row_updated_at: &str,
) -> NormalizeOutcome {
    let mut f = Fixer {
        obj,
        out: NormalizeOutcome::default(),
        tz,
    };
    f.id(row_id);
    if let Ok(parent) = row_todo_id.parse::<i64>() {
        if f.obj.get("parentId").and_then(Value::as_i64) != Some(parent) {
            f.set("parentId", json!(parent), false);
        }
    }
    f.title();
    f.nullable_string("content");
    f.bool_field("completed");
    f.int_field("sortOrder", 0, None);
    let fallback = row_updated_at.to_string();
    f.meta_time("createdAt", &fallback);
    f.meta_time("updatedAt", &fallback);
    f.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz() -> Tz {
        "Asia/Shanghai".parse().unwrap()
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn todo_ok(v: Value) -> Map<String, Value> {
        validate_todo_input(&v, WriteMode::Update, tz()).expect("valid")
    }

    fn todo_err(v: Value) -> ValidationError {
        validate_todo_input(&v, WriteMode::Update, tz()).expect_err("invalid")
    }

    // ------------------------------------------------------------------ 优先级

    #[test]
    fn priority_color_mapping() {
        assert_eq!(Priority::parse(" HIGH "), Some(Priority::High));
        assert_eq!(Priority::parse("urgent"), None);
        assert_eq!(Priority::from_color("#ef4444"), Some(Priority::High));
        assert_eq!(Priority::from_color("#F59E0B"), Some(Priority::Medium));
        assert_eq!(Priority::from_color("#10b981"), Some(Priority::Low));
        assert_eq!(Priority::from_color("#3B82F6"), None);
        assert_eq!(
            derived_priority(&obj(json!({"color": "#EF4444"}))),
            Some(Priority::High)
        );
        // 缺 color：PC 按 #F59E0B 呈现
        assert_eq!(derived_priority(&obj(json!({}))), Some(Priority::Medium));
        assert_eq!(derived_priority(&obj(json!({"color": 3}))), None);
    }

    #[test]
    fn todo_view_adds_derived_fields_only() {
        let v = todo_view(
            json!({"id": 1, "color": "#3B82F6", "priority": "high"}),
            Some(7),
        );
        assert_eq!(v["priority"], Value::Null, "自定义颜色的派生优先级为 null");
        assert_eq!(v["seq"], 7);
        let v = todo_view(json!({"id": 1, "color": "#10B981"}), None);
        assert_eq!(v["priority"], "low");
        assert!(v.get("seq").is_none());
    }

    #[test]
    fn quadrant_parsing() {
        assert_eq!(parse_quadrant_str("2"), Some(2));
        assert_eq!(parse_quadrant_str("5"), None);
        assert_eq!(parse_quadrant_str("Urgent_Important"), Some(1));
        assert_eq!(parse_quadrant_str("important_urgent"), Some(1));
        assert_eq!(parse_quadrant_str("not_urgent_not_important"), Some(4));
        assert_eq!(parse_quadrant_str("soon"), None);
    }

    // ------------------------------------------------------------------ 校验矩阵

    #[test]
    fn valid_todo_fields_are_normalized() {
        let p = todo_ok(json!({
            "title": "写周报",
            "description": null,
            "color": "#ef4444",
            "quadrant": "important_not_urgent",
            "notifyAt": "2026-05-20",
            "startTime": "2026-05-20T08:30",
            "endTime": "2026-05-20T10:00:00Z",
            "notifyBefore": 15,
            "notified": false,
            "completed": true,
            "sortOrder": -3,
            "repeatEnabled": true,
            "repeatType": "Weekly",
            "repeatInterval": 2,
            "repeatWeekdays": "5, 1,3,3",
            "repeatMonthDay": null,
            "listId": 1731000000000123_i64
        }));
        assert_eq!(p["listId"], 1731000000000123_i64);
        assert_eq!(p["color"], "#EF4444");
        assert_eq!(p["quadrant"], 2);
        assert_eq!(
            p["notifyAt"], "2026-05-20 09:00:00",
            "仅日期的 notifyAt → 09:00"
        );
        assert_eq!(p["startTime"], "2026-05-20 08:30:00");
        assert_eq!(p["endTime"], "2026-05-20 18:00:00", "Z → 上海墙钟");
        assert_eq!(p["repeatType"], "weekly");
        assert_eq!(p["repeatWeekdays"], "1,3,5");
        assert_eq!(p["sortOrder"], -3);
        assert_eq!(p.len(), 17);
    }

    #[test]
    fn date_only_defaults_per_field() {
        let p = todo_ok(json!({"startTime": "2026-05-20", "endTime": "2026-05-20"}));
        assert_eq!(p["startTime"], "2026-05-20 00:00:00");
        assert_eq!(p["endTime"], "2026-05-20 23:59:00");
        let p = todo_ok(json!({"dueDate": "2026-05-21"}));
        assert_eq!(p["endTime"], "2026-05-21 23:59:00");
        assert!(p.get("dueDate").is_none());
    }

    #[test]
    fn empty_string_clears_nullable_fields() {
        let p = todo_ok(
            json!({"notifyAt": "", "endTime": "  ", "repeatType": "", "repeatWeekdays": ""}),
        );
        for f in ["notifyAt", "endTime", "repeatType", "repeatWeekdays"] {
            assert_eq!(p[f], Value::Null, "{}", f);
        }
        let p = todo_ok(json!({"repeatWeekdays": [7, 1]}));
        assert_eq!(p["repeatWeekdays"], "1,7");
        let p = todo_ok(json!({"repeatWeekdays": []}));
        assert_eq!(p["repeatWeekdays"], Value::Null);
    }

    #[test]
    fn aliases_map_to_canonical_fields_and_canonical_wins() {
        let p = todo_ok(json!({"priority": "High", "notes": "n", "dueDate": "2026-05-20 18:00"}));
        assert_eq!(p["color"], COLOR_HIGH);
        assert_eq!(p["description"], "n");
        assert_eq!(p["endTime"], "2026-05-20 18:00:00");
        assert!(p.get("priority").is_none() && p.get("notes").is_none());

        let p = todo_ok(json!({
            "priority": "high", "color": "#3B82F6",
            "notes": "alias", "description": "canonical",
            "dueDate": "2026-05-20", "endTime": "2026-05-22 10:00:00"
        }));
        assert_eq!(p["color"], "#3B82F6");
        assert_eq!(p["description"], "canonical");
        assert_eq!(p["endTime"], "2026-05-22 10:00:00");

        // 读出的派生 priority 为 null 时原样写回不报错，也不改颜色
        let p = todo_ok(json!({"priority": null, "title": "x"}));
        assert!(p.get("color").is_none());
    }

    #[test]
    fn alias_applies_when_canonical_field_is_unchanged() {
        let current =
            obj(json!({"color": "#10B981", "endTime": "2026-05-20 23:59:00", "description": "d"}));
        // 读出来改了 priority / dueDate / notes，color / endTime / description 原样带回
        let body = json!({
            "color": "#10B981", "priority": "high",
            "endTime": "2026-05-20 23:59:00", "dueDate": "2026-06-01",
            "description": "d", "notes": "new notes"
        });
        let mut p = todo_ok(body.clone());
        assert_eq!(p["color"], "#10B981", "校验阶段规范字段优先");
        apply_shadowed_aliases(&mut p, &body, &current, tz());
        assert_eq!(p["color"], COLOR_HIGH);
        assert_eq!(p["endTime"], "2026-06-01 23:59:00");
        assert_eq!(p["description"], "new notes");

        // 规范字段确实改了 → 仍以规范字段为准
        let body = json!({"color": "#3B82F6", "priority": "high"});
        let mut p = todo_ok(body.clone());
        apply_shadowed_aliases(&mut p, &body, &current, tz());
        assert_eq!(p["color"], "#3B82F6");
        // 派生值为 null 的 priority 原样写回：不动颜色
        let body = json!({"color": "#10B981", "priority": null});
        let mut p = todo_ok(body.clone());
        apply_shadowed_aliases(&mut p, &body, &current, tz());
        assert_eq!(p["color"], "#10B981");
    }

    #[test]
    fn server_fields_are_ignored() {
        let p = todo_ok(json!({
            "id": 5, "createdAt": "x", "updatedAt": "y", "seq": 3,
            "subtasks": [{"title": "s"}], "subtaskCount": 1, "completed": true,
            "sortStamp": "x|1", "remindStamp": 5
        }));
        assert_eq!(p, obj(json!({"completed": true})));
    }

    #[test]
    fn unknown_fields_are_rejected_with_allowed_list() {
        let e = todo_err(json!({"title": "x", "tags": ["a"], "due": "2026-05-20"}));
        assert_eq!(e.unknown, vec!["due", "tags"]);
        let msg = e.message();
        assert!(msg.contains("unknown field(s): due, tags"), "{}", msg);
        assert!(msg.contains("allowed:") && msg.contains("endTime") && msg.contains("dueDate"));
    }

    #[test]
    fn type_errors_name_the_field() {
        for (body, field) in [
            (json!({"title": ""}), "title"),
            (json!({"title": null}), "title"),
            (json!({"title": 3}), "title"),
            (json!({"description": 1}), "description"),
            (json!({"color": null}), "color"),
            (json!({"color": "red"}), "color"),
            (json!({"color": "#12345"}), "color"),
            (json!({"quadrant": 0}), "quadrant"),
            (json!({"quadrant": "urgent"}), "quadrant"),
            (json!({"quadrant": 1.5}), "quadrant"),
            (json!({"notifyAt": "tomorrow"}), "notifyAt"),
            (json!({"startTime": 20260520}), "startTime"),
            (json!({"endTime": "2026-02-30"}), "endTime"),
            (json!({"notifyBefore": -1}), "notifyBefore"),
            (json!({"notifyBefore": "5"}), "notifyBefore"),
            (json!({"notified": "true"}), "notified"),
            (json!({"completed": null}), "completed"),
            (json!({"completed": 1}), "completed"),
            (json!({"sortOrder": 3_000_000_000_i64}), "sortOrder"),
            (json!({"sortOrder": 1.5}), "sortOrder"),
            (json!({"repeatEnabled": "yes"}), "repeatEnabled"),
            (json!({"repeatType": "yearly"}), "repeatType"),
            (json!({"repeatInterval": 0}), "repeatInterval"),
            (json!({"repeatInterval": null}), "repeatInterval"),
            (json!({"repeatWeekdays": "1,8"}), "repeatWeekdays"),
            (json!({"repeatWeekdays": "mon"}), "repeatWeekdays"),
            (json!({"repeatMonthDay": 32}), "repeatMonthDay"),
            (json!({"priority": "urgent"}), "priority"),
            (json!({"dueDate": "someday"}), "dueDate"),
            (json!({"notes": 5}), "notes"),
            (json!({"listId": 0}), "listId"),
            (json!({"listId": -5}), "listId"),
            (json!({"listId": "5"}), "listId"),
            (json!({"listId": 1.5}), "listId"),
            (json!({"listId": null}), "listId"),
        ] {
            let e = todo_err(body.clone());
            assert_eq!(e.invalid.len(), 1, "{} -> {:?}", body, e);
            assert_eq!(e.invalid[0].0, field, "{}", body);
            assert!(e.message().starts_with(field), "{}", e.message());
        }
    }

    #[test]
    fn all_problems_are_reported_together() {
        let e = todo_err(json!({"color": "x", "quadrant": 9, "foo": 1}));
        assert_eq!(e.unknown, vec!["foo"]);
        assert_eq!(e.invalid.len(), 2);
    }

    #[test]
    fn create_requires_title_and_body_must_be_object() {
        let e =
            validate_todo_input(&json!({"completed": true}), WriteMode::Create, tz()).unwrap_err();
        assert!(
            e.message().contains("title: is required"),
            "{}",
            e.message()
        );
        let e = validate_todo_input(&json!([1]), WriteMode::Create, tz()).unwrap_err();
        assert!(e.message().contains("body"));
        assert!(validate_todo_input(&json!({}), WriteMode::Update, tz()).is_ok());
    }

    #[test]
    fn subtask_validation_and_parent_guard() {
        let p = validate_subtask_input(
            &json!({"title": "s", "content": null, "completed": true, "sortOrder": 2,
                    "id": 1, "createdAt": "x", "updatedAt": "y", "parentId": 5,
                    "sortStamp": "x|1"}),
            WriteMode::Create,
            5,
        )
        .unwrap();
        assert_eq!(p.len(), 4);
        // parentId 字符串形式且相同 → 忽略
        assert!(validate_subtask_input(&json!({"parentId": "5"}), WriteMode::Update, 5).is_ok());
        let e = validate_subtask_input(&json!({"parentId": 6}), WriteMode::Update, 5).unwrap_err();
        assert_eq!(e.invalid[0].0, "parentId");
        assert!(e.message().contains("cannot be changed"));
        let e = validate_subtask_input(&json!({"done": true}), WriteMode::Update, 5).unwrap_err();
        assert_eq!(e.unknown, vec!["done"]);
        assert!(e
            .message()
            .contains("allowed: title, content, completed, sortOrder"));
        let e = validate_subtask_input(&json!({"content": "c"}), WriteMode::Create, 5).unwrap_err();
        assert_eq!(e.invalid[0].0, "title");
        let e =
            validate_subtask_input(&json!({"completed": "yes"}), WriteMode::Update, 5).unwrap_err();
        assert_eq!(e.invalid[0].0, "completed");
    }

    #[test]
    fn new_records_have_full_pc_shape() {
        let p = todo_ok(json!({"title": "t", "priority": "high"}));
        let r = new_todo_record(42, &p, "2026-05-13 10:00:00");
        assert_eq!(r["id"], 42);
        assert_eq!(r["title"], "t");
        assert_eq!(r["color"], COLOR_HIGH);
        assert_eq!(r["quadrant"], 4);
        assert_eq!(r["repeatInterval"], 1);
        assert_eq!(r["createdAt"], "2026-05-13 10:00:00");
        assert_eq!(r["listId"], DEFAULT_LIST_ID, "不指定清单时进默认清单");
        assert_eq!(
            r["listUpdatedAt"], "2026-05-13 10:00:00",
            "新建总是已知归属，归属版本 = 新建时刻（契约 §13-2）"
        );
        assert_eq!(r["sortStamp"], "2026-05-13 10:00:00|0");
        assert_eq!(r["remindStamp"], "2026-05-13 10:00:00||0|0|0||1||");
        assert_eq!(
            r.len(),
            23,
            "与 PC Todo 字段一一对应（不含 subtasks），加两个章"
        );
        assert!(r.get("priority").is_none());

        let s = new_subtask_record(7, 42, &obj(json!({"title": "s"})), "2026-05-13 10:00:00");
        assert_eq!(s["parentId"], 42);
        assert_eq!(s["sortStamp"], "2026-05-13 10:00:00|0");
        assert_eq!(s.len(), 9);
    }

    /// 现在 = 2026-05-20 08:00:00 时应用补丁。
    fn patched(base: Value, patch: Value) -> Map<String, Value> {
        let mut t = obj(base);
        apply_todo_patch(&mut t, &obj(patch), "2026-05-20 08:00:00", tz());
        t
    }

    #[test]
    fn patch_resets_notified_when_notify_time_changes() {
        let base = json!({"notifyAt": "2026-05-20 09:00:00", "notified": true, "notifyBefore": 15});
        let t = patched(base.clone(), json!({"notifyAt": "2026-05-20 09:00:00"}));
        assert_eq!(t["notified"], true, "同一时间原样写回不重置");
        let t = patched(base.clone(), json!({"notifyAt": "2026-05-21 09:00:00"}));
        assert_eq!(t["notified"], false);
        let t = patched(base.clone(), json!({"notifyAt": null}));
        assert_eq!(t["notified"], false);
        let t = patched(
            base.clone(),
            json!({"notifyAt": "2026-05-22 09:00:00", "notified": true}),
        );
        assert_eq!(t["notified"], false, "与原值相同的 notified 是原样带回的");
        let mut unnotified = base.clone();
        unnotified["notified"] = json!(false);
        let t = patched(
            unnotified,
            json!({"notifyAt": "2026-05-22 09:00:00", "notified": true}),
        );
        assert_eq!(t["notified"], true, "显式改了的 notified 优先");
        let t = patched(base, json!({"repeatEnabled": true}));
        assert_eq!(t["notifyBefore"], 0, "开启重复 → 准点提醒");
        assert_eq!(t["notified"], true);
    }

    #[test]
    fn patch_resets_notified_when_notify_before_moves_the_reminder_ahead_of_now() {
        // 09:00 的提醒提前 120 分钟，07:00 已经提醒过；现在 08:00
        let base =
            json!({"notifyAt": "2026-05-20 09:00:00", "notified": true, "notifyBefore": 120});
        let notified =
            |base: &Value, patch: Value| patched(base.clone(), patch)["notified"].clone();

        assert_eq!(notified(&base, json!({"notifyBefore": 59})), false);
        assert_eq!(
            notified(&base, json!({"notifyBefore": 60})),
            true,
            "触发时刻正好是现在：不算晚于现在"
        );
        assert_eq!(notified(&base, json!({"notifyBefore": 180})), true);
        assert_eq!(
            notified(&base, json!({"notifyBefore": 120, "title": "x"})),
            true,
            "提前量没变"
        );
        assert_eq!(
            notified(&base, json!({"notifyBefore": 5, "notified": true})),
            false,
            "整包写回带回的原值不算显式指定"
        );
        assert_eq!(
            notified(&base, json!({"notifyBefore": 5, "repeatEnabled": true})),
            true,
            "重复提醒由 PC 自己推进，不在这里复位"
        );

        let mut unnotified = base.clone();
        unnotified["notified"] = json!(false);
        assert_eq!(
            notified(&unnotified, json!({"notifyBefore": 5, "notified": true})),
            true,
            "显式改了的 notified 优先"
        );

        // 缺失 / null 的提前量按 0：改成 0 不算改动，改成 5 才算
        for missing in [
            json!({"notifyAt": "2026-05-20 09:00:00", "notified": true}),
            json!({"notifyAt": "2026-05-20 09:00:00", "notified": true, "notifyBefore": null}),
        ] {
            assert_eq!(notified(&missing, json!({"notifyBefore": 0})), true);
            assert_eq!(notified(&missing, json!({"notifyBefore": 5})), false);
        }

        // 没有合法的提醒时间
        for bad in [json!(null), json!("someday")] {
            let t = json!({"notifyAt": bad, "notified": true, "notifyBefore": 120});
            assert_eq!(notified(&t, json!({"notifyBefore": 5})), true);
        }
    }

    // ------------------------------------------------------------------ 存量归一化

    fn norm_todo(v: Value) -> (Map<String, Value>, NormalizeOutcome) {
        let mut o = obj(v);
        let out = normalize_stored_todo(&mut o, tz(), "1", "2026-05-13 10:00:00");
        (o, out)
    }

    fn pc_shaped() -> Value {
        json!({
            "id": 1, "title": "t", "description": null, "color": "#10B981", "quadrant": 4,
            "notifyAt": null, "notifyBefore": 0, "notified": false, "completed": false,
            "sortOrder": 0, "startTime": null, "endTime": "2026-05-20 23:59:00",
            "createdAt": "2026-05-13 10:00:00", "updatedAt": "2026-05-13 10:00:00",
            "repeatEnabled": false, "repeatType": null, "repeatInterval": 1,
            "repeatWeekdays": null, "repeatMonthDay": null, "futurePcField": {"x": 1}
        })
    }

    #[test]
    fn pc_shaped_record_is_untouched() {
        let (o, out) = norm_todo(pc_shaped());
        assert_eq!(out, NormalizeOutcome::default());
        assert_eq!(Value::Object(o), pc_shaped(), "未知字段原样保留");
        let (_, out) = norm_todo(json!({"id": 1, "title": "minimal"}));
        assert_eq!(
            out,
            NormalizeOutcome::default(),
            "缺字段由 PC 的 serde 默认值补齐，不需要修"
        );
    }

    #[test]
    fn legacy_priority_overrides_old_default_color_but_not_custom_color() {
        // 旧版 API 新建：priority=high，color 是默认的 #10B981
        let (o, out) =
            norm_todo(json!({"id": 1, "title": "t", "priority": "high", "color": "#10B981"}));
        assert!(out.semantic);
        assert_eq!(o["color"], COLOR_HIGH);
        assert!(o.get("priority").is_none());
        // 自定义颜色保留
        let (o, out) =
            norm_todo(json!({"id": 1, "title": "t", "priority": "high", "color": "#3B82F6"}));
        assert!(!out.semantic && out.format);
        assert_eq!(o["color"], "#3B82F6");
        // 颜色本来就一致：只是去掉冗余键
        let (o, out) =
            norm_todo(json!({"id": 1, "title": "t", "priority": "low", "color": "#10B981"}));
        assert_eq!(
            out,
            NormalizeOutcome {
                semantic: false,
                format: true
            }
        );
        assert_eq!(o["color"], COLOR_LOW);
        // 不认识的优先级：丢掉
        let (o, _) =
            norm_todo(json!({"id": 1, "title": "t", "priority": "urgent", "color": "#10B981"}));
        assert_eq!(o["color"], COLOR_LOW);
        assert!(o.get("priority").is_none());
    }

    #[test]
    fn legacy_due_date_and_notes_are_folded_in() {
        let (o, out) =
            norm_todo(json!({"id": 1, "title": "t", "dueDate": "2026-05-20", "notes": "n"}));
        assert!(out.semantic);
        assert_eq!(o["endTime"], "2026-05-20 23:59:00");
        assert_eq!(o["description"], "n");
        assert!(o.get("dueDate").is_none() && o.get("notes").is_none());

        let (o, _) = norm_todo(json!({
            "id": 1, "title": "t", "dueDate": "2026-05-21 18:00", "endTime": "2026-05-20 23:59:00",
            "description": "desc", "notes": "more"
        }));
        assert_eq!(
            o["endTime"], "2026-05-21 18:00:00",
            "旧版 API 以 dueDate 为准"
        );
        assert_eq!(o["description"], "desc\n\nmore", "不丢 notes 的内容");

        let (o, out) = norm_todo(json!({"id": 1, "title": "t", "dueDate": "someday"}));
        assert!(o.get("dueDate").is_none() && o.get("endTime").is_none());
        assert!(!out.semantic && out.format);
    }

    #[test]
    fn types_that_break_pc_deserialization_are_repaired() {
        let (o, out) = norm_todo(json!({
            "id": "1", "title": null, "description": 5, "color": null,
            "quadrant": "urgent_important", "notifyBefore": null, "notified": 1,
            "completed": "true", "sortOrder": 2.0, "repeatEnabled": null,
            "repeatType": "Daily", "repeatInterval": 0, "repeatWeekdays": [3, 1],
            "repeatMonthDay": "15", "notifyAt": "", "startTime": "garbage",
            "createdAt": null, "updatedAt": "2026-05-13T10:00:00"
        }));
        assert!(out.semantic);
        assert_eq!(o["id"], 1);
        assert_eq!(o["title"], UNTITLED);
        assert_eq!(o["description"], "5");
        assert_eq!(o["color"], PC_FALLBACK_COLOR);
        assert_eq!(o["quadrant"], 1);
        assert_eq!(o["notifyBefore"], 0);
        assert_eq!(o["notified"], true);
        assert_eq!(o["completed"], true);
        assert_eq!(o["sortOrder"], 2);
        assert_eq!(o["repeatEnabled"], false);
        assert_eq!(o["repeatType"], "daily");
        assert_eq!(o["repeatInterval"], 1);
        assert_eq!(o["repeatWeekdays"], "1,3");
        assert_eq!(o["repeatMonthDay"], 15);
        assert_eq!(o["notifyAt"], Value::Null);
        assert_eq!(o["startTime"], Value::Null);
        assert_eq!(o["createdAt"], "2026-05-13 10:00:00");
        assert_eq!(o["updatedAt"], "2026-05-13 10:00:00");
    }

    #[test]
    fn time_format_only_changes_are_not_semantic() {
        let (o, out) = norm_todo(json!({
            "id": 1, "title": "t", "color": "#ef4444",
            "notifyAt": "2026-05-20T09:00", "endTime": "2026-05-20",
            "createdAt": "2026-05-13T08:00:00", "seq": 3, "subtaskCount": 2
        }));
        assert_eq!(
            out,
            NormalizeOutcome {
                semantic: false,
                format: true
            }
        );
        assert_eq!(o["notifyAt"], "2026-05-20 09:00:00");
        assert_eq!(o["endTime"], "2026-05-20 23:59:00");
        assert_eq!(o["createdAt"], "2026-05-13 08:00:00");
        assert_eq!(o["color"], "#EF4444");
        assert!(o.get("seq").is_none() && o.get("subtaskCount").is_none());
    }

    #[test]
    fn subtask_normalization() {
        let mut s = obj(json!({
            "id": 9, "parentId": 999, "title": "s", "content": null, "completed": 0,
            "sortOrder": 1, "createdAt": "2026-05-13T08:00:00", "updatedAt": "2026-05-13 10:00:00",
            "extra": true
        }));
        let out = normalize_stored_subtask(&mut s, tz(), "9", "5", "2026-05-13 10:00:00");
        assert!(out.semantic, "completed: 0 → false 是语义修复");
        assert_eq!(s["parentId"], 5);
        assert_eq!(s["completed"], false);
        assert_eq!(s["createdAt"], "2026-05-13 08:00:00");
        assert_eq!(s["extra"], true);
        let mut ok = obj(json!({"id": 9, "parentId": 5, "title": "s", "completed": false}));
        assert_eq!(
            normalize_stored_subtask(&mut ok, tz(), "9", "5", "x"),
            NormalizeOutcome::default()
        );
    }

    #[test]
    fn canonicalize_times_is_format_only() {
        let mut t = obj(json!({
            "notifyAt": "2026-05-20T09:00", "startTime": "", "endTime": "garbage",
            "createdAt": "2026-05-13 08:00:00", "updatedAt": "2026-05-13T10:00:00+08:00",
            "title": "2026-05-20T09:00"
        }));
        assert!(canonicalize_record_times(&mut t, true, tz()));
        assert_eq!(t["notifyAt"], "2026-05-20 09:00:00");
        assert_eq!(t["startTime"], "", "空串不动");
        assert_eq!(t["endTime"], "garbage", "坏值不动（合并时不改语义）");
        assert_eq!(t["updatedAt"], "2026-05-13 10:00:00");
        assert_eq!(t["title"], "2026-05-20T09:00");
        assert!(!canonicalize_record_times(&mut t, true, tz()), "幂等");
        let mut s = obj(json!({"notifyAt": "2026-05-20T09:00"}));
        assert!(
            !canonicalize_record_times(&mut s, false, tz()),
            "子任务没有业务时间字段"
        );
    }

    // ------------------------------------------------------------------ 清单（契约 §6 / §10）

    #[test]
    fn list_names_are_trimmed_and_bounded() {
        assert_eq!(normalize_list_name("  工作 \t").as_deref(), Ok("工作"));
        assert_eq!(
            normalize_list_name("　工作　").as_deref(),
            Ok("工作"),
            "全角空格也去掉"
        );
        assert_eq!(normalize_list_name("我的 清单").as_deref(), Ok("我的 清单"));
        assert_eq!(normalize_list_name("   "), Err(LIST_NAME_EMPTY));
        let fifty = "清".repeat(50);
        assert_eq!(
            normalize_list_name(&format!(" {} ", fifty)),
            Ok(fifty.clone())
        );
        assert_eq!(
            normalize_list_name(&format!("{}a", fifty)),
            Err(LIST_NAME_TOO_LONG)
        );
        assert_eq!(list_name_key(" Work "), list_name_key("wORK"));
        assert_ne!(list_name_key("工作"), list_name_key("工作 2"));
    }

    #[test]
    fn list_input_validation() {
        let p = validate_list_input(
            &json!({"name": "  工作 ", "sortOrder": 3, "id": 9, "createdAt": "x", "updatedAt": "y"}),
            WriteMode::Create,
        )
        .unwrap();
        assert_eq!(p, obj(json!({"name": "工作", "sortOrder": 3})));
        assert!(validate_list_input(&json!({"sortOrder": -1}), WriteMode::Update).is_ok());
        assert!(
            validate_list_input(&json!({"sortOrder": 3_000_000_000_i64}), WriteMode::Update)
                .is_ok(),
            "清单的 sortOrder 在 PC 端是 i64"
        );

        let e = validate_list_input(&json!({"sortOrder": 1}), WriteMode::Create).unwrap_err();
        assert!(e.message().contains("name: is required"), "{}", e.message());
        let e = validate_list_input(&json!({"name": " "}), WriteMode::Update).unwrap_err();
        assert_eq!(
            e.invalid,
            vec![("name".to_string(), LIST_NAME_EMPTY.to_string())]
        );
        let e =
            validate_list_input(&json!({"name": "x".repeat(51)}), WriteMode::Update).unwrap_err();
        assert_eq!(e.invalid[0].1, LIST_NAME_TOO_LONG);
        let e = validate_list_input(
            &json!({"name": 5, "sortOrder": "1", "color": "#FFFFFF"}),
            WriteMode::Update,
        )
        .unwrap_err();
        assert_eq!(e.unknown, vec!["color"]);
        assert_eq!(e.invalid.len(), 2);
        assert!(
            e.message().contains("allowed: name, sortOrder"),
            "{}",
            e.message()
        );
        assert!(validate_list_input(&json!([1]), WriteMode::Create).is_err());
    }

    #[test]
    fn list_records_and_default_list() {
        let r = new_list_record(7, "工作", 2, "2026-11-01 10:00:00");
        assert_eq!(
            Value::Object(r),
            json!({"id": 7, "name": "工作", "sortOrder": 2,
                   "createdAt": "2026-11-01 10:00:00", "updatedAt": "2026-11-01 10:00:00"})
        );
        assert_eq!(
            Value::Object(default_list_record()),
            json!({"id": 1, "name": "待办清单", "sortOrder": 0,
                   "createdAt": "2000-01-01 00:00:00", "updatedAt": "2000-01-01 00:00:00"})
        );
        assert!(is_pristine_default_list("1", DEFAULT_LIST_TIME));
        assert!(is_pristine_default_list("1", ""), "无法解析的时间视为最旧");
        assert!(!is_pristine_default_list("1", "2026-11-01 10:00:00"));
        assert!(!is_pristine_default_list("2", DEFAULT_LIST_TIME));
        let e = list_not_found_error();
        assert_eq!(e.message(), "listId: 清单不存在");
    }

    /// 会让 PC 整条反序列化失败的 `listId` 在存量归一化时修好：读得出整数的改成整数，读不出的
    /// 变成未知（去掉），绝不猜成默认清单；整数与缺失不动；null 统一成缺失（契约 §12）。
    #[test]
    fn list_id_types_are_repaired() {
        for (raw, fixed) in [
            (json!("1731000000000123"), Some(json!(1731000000000123_i64))),
            (json!(5.0), Some(json!(5))),
            (json!("abc"), None),
            (json!(true), None),
            (json!([5]), None),
        ] {
            let (o, out) = norm_todo(json!({"id": 1, "title": "t", "listId": raw.clone()}));
            assert!(out.semantic, "{}", raw);
            assert_eq!(o.get("listId").cloned(), fixed, "{}", raw);
        }
        let (o, out) = norm_todo(json!({"id": 1, "title": "t", "listId": 999}));
        assert_eq!(
            out,
            NormalizeOutcome::default(),
            "指向已删除清单的整数也不改写（读侧兜底）"
        );
        assert_eq!(o["listId"], 999);
        let (o, out) = norm_todo(json!({"id": 1, "title": "t", "listId": null}));
        assert_eq!(
            out,
            NormalizeOutcome {
                semantic: false,
                format: true
            },
            "null 与缺失都是未知：只是表示形式"
        );
        assert!(o.get("listId").is_none());
        let (o, out) = norm_todo(json!({"id": 1, "title": "t"}));
        assert_eq!(out, NormalizeOutcome::default());
        assert!(o.get("listId").is_none(), "缺失（未知）不替它补值");
    }

    #[test]
    fn list_id_state_and_view() {
        assert_eq!(
            list_id_state(&obj(json!({"listId": 5}))),
            ListIdState::Known(5)
        );
        assert_eq!(
            list_id_state(&obj(json!({"listId": 1}))),
            ListIdState::Known(1)
        );
        assert_eq!(list_id_state(&obj(json!({}))), ListIdState::Unknown);
        assert_eq!(
            list_id_state(&obj(json!({"listId": null}))),
            ListIdState::Unknown
        );
        assert_eq!(
            list_id_state(&obj(json!({"listId": "5"}))),
            ListIdState::Invalid
        );
        assert_eq!(
            list_id_state(&obj(json!({"listId": 1.5}))),
            ListIdState::Invalid
        );
        let v = todo_view(
            json!({"id": 1, "listId": null, "listUpdatedAt": "2026-11-01 10:00:00"}),
            None,
        );
        assert!(
            v.get("listId").is_none() && v.get("listUpdatedAt").is_none(),
            "未知：两个键都不带出"
        );
        let v = todo_view(
            json!({"id": 1, "listId": 7, "listUpdatedAt": "2026-11-01 10:00:00"}),
            None,
        );
        assert_eq!(v["listId"], 7);
        assert_eq!(v["listUpdatedAt"], "2026-11-01 10:00:00", "已知：照常返回");
    }

    /// 契约 §13-3 / §13-11：归属的读取与新旧顺序。
    #[test]
    fn ownership_order_and_malformed_records() {
        let t = "2026-11-01 10:00:00";
        let own = |v: Value| ownership_of(&obj(v), tz());
        let known = |list_id: i64, at: Option<&str>| Ownership::Known {
            list_id,
            at: at.map(str::to_string),
        };
        assert_eq!(own(json!({"updatedAt": t})), Some(Ownership::Unknown));
        assert_eq!(
            own(json!({"updatedAt": t, "listId": null, "listUpdatedAt": t})),
            Some(Ownership::Unknown)
        );
        assert_eq!(
            own(json!({"updatedAt": t, "listId": 5})),
            Some(known(5, None))
        );
        assert_eq!(
            own(json!({"updatedAt": t, "listId": 5, "listUpdatedAt": "2026-11-01T10:00"})),
            Some(known(5, Some(t))),
            "非规范时间按规范形态比较"
        );
        assert_eq!(
            own(json!({"updatedAt": t, "listId": 5, "listUpdatedAt": "garbage"})),
            Some(known(5, None)),
            "时间无法解析：已知但没有时间"
        );
        for bad in [
            json!({"updatedAt": t, "listId": "5"}),
            json!({"updatedAt": t, "listId": 1.5}),
            json!({"updatedAt": "garbage", "listId": 5, "listUpdatedAt": t}),
            json!({"listId": 5, "listUpdatedAt": t}),
        ] {
            assert_eq!(own(bad.clone()), None, "畸形记录不参与归属合并: {}", bad);
        }

        // 未知 < 已知没有时间 < 已知有时间（按时间）；一样新时 listId 大的算新
        let later = "2026-11-01 10:00:01";
        let ordered = [
            Ownership::Unknown,
            known(1, None),
            known(9, None),
            known(1, Some(t)),
            known(5, Some(t)),
            known(6, Some(t)),
            known(1, Some(later)),
        ];
        for (i, a) in ordered.iter().enumerate() {
            for (j, b) in ordered.iter().enumerate() {
                assert_eq!(a.newer_than(b), i > j, "{:?} vs {:?}", a, b);
            }
        }
        assert_eq!(
            newest_ownership(Some(&known(5, Some(t))), Some(&known(6, Some(t)))),
            Some(known(6, Some(t)))
        );
        assert_eq!(
            newest_ownership(Some(&known(6, Some(t))), Some(&known(5, Some(t)))),
            Some(known(6, Some(t))),
            "与参数顺序无关"
        );
        assert_eq!(
            newest_ownership(None, Some(&Ownership::Unknown)),
            Some(Ownership::Unknown)
        );
        assert_eq!(newest_ownership(None, None), None);

        let mut o = obj(json!({"listId": 5, "listUpdatedAt": t, "title": "x"}));
        apply_ownership(&mut o, &known(7, None));
        assert_eq!(Value::Object(o.clone()), json!({"listId": 7, "title": "x"}));
        apply_ownership(&mut o, &known(8, Some(later)));
        assert_eq!(
            Value::Object(o.clone()),
            json!({"listId": 8, "listUpdatedAt": later, "title": "x"})
        );
        apply_ownership(&mut o, &Ownership::Unknown);
        assert_eq!(Value::Object(o), json!({"title": "x"}));
    }

    /// `listUpdatedAt` 的存量归一化：只修表示形式，不补时间（§13-7）；只有会让 PC 整条反序列化失败的
    /// 类型（数字等）才算语义修复。未知归属上残留的 `listUpdatedAt` 去掉。
    #[test]
    fn list_updated_at_is_repaired_without_adding_times() {
        let t = "2026-11-01 10:00:00";
        let format_only = NormalizeOutcome {
            semantic: false,
            format: true,
        };
        for (raw, fixed, outcome) in [
            (json!(t), Some(json!(t)), NormalizeOutcome::default()),
            (json!("2026-11-01T10:00"), Some(json!(t)), format_only),
            (
                json!("garbage"),
                Some(json!("garbage")),
                NormalizeOutcome::default(),
            ),
            (Value::Null, None, format_only),
            (
                json!(20261101),
                None,
                NormalizeOutcome {
                    semantic: true,
                    format: false,
                },
            ),
        ] {
            let (o, out) = norm_todo(json!({"id": 1, "title": "t", "listId": 5,
                                            "listUpdatedAt": raw.clone()}));
            assert_eq!(o.get("listUpdatedAt").cloned(), fixed, "{}", raw);
            assert_eq!(out, outcome, "{}", raw);
        }
        let (o, out) = norm_todo(json!({"id": 1, "title": "t", "listId": 5}));
        assert_eq!(out, NormalizeOutcome::default());
        assert!(o.get("listUpdatedAt").is_none(), "已知没有时间：不补时间");
        let (o, out) = norm_todo(json!({"id": 1, "title": "t", "listUpdatedAt": t}));
        assert_eq!(out, format_only, "未知归属上残留的版本：去掉（仅格式）");
        assert!(o.get("listUpdatedAt").is_none());
    }
}
