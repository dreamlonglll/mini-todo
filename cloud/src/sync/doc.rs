//! `sync-data.json.gz` 文档模型（跨端契约 K2）。
//!
//! ```jsonc
//! {
//!   "version": "4.0", "deviceId": "…", "updatedAt": "…",   // 元信息
//!   "todos": [ /* Todo（嵌套 subtasks） */ ],
//!   "settings": { /* PC AppSettings，cloud 原样透传 */ },
//!   "settingsUpdatedAt": "YYYY-MM-DD HH:MM:SS",               // 可缺省，cloud 原样透传
//!   "images": ["name.png"],
//!   "tombstones": [ { "entityType": "todo" | "subtask", "entityId": 123, "deletedAt": "…" } ],
//!   "todoLists": [ { "id": 1, "name": "待办清单", "sortOrder": 0, "createdAt": "…", "updatedAt": "…" } ],
//!   "listTombstones": [ { "entityId": 1731000000000123, "deletedAt": "…" } ]
//!   // 其它任何顶层键：原样保留（前向兼容）
//! }
//! ```
//!
//! `todoLists` / `listTombstones`（多清单，契约 `.trellis/tasks/11-09-multi-list-windows/contract.md`）
//! 是独立的顶层键：清单墓碑不进共用的 `tombstones`（旧版本丢弃未知 entityType 的墓碑、上传时
//! 又按本地表重建它），旧版本经 `#[serde(flatten)] extra` 把这两个键原样带回。远端没有
//! `todoLists` 键 = 远端没有清单信息，本地清单一条都不删。
//!
//! 待办的 `sortStamp` / `remindStamp`、子任务的 `sortStamp`（同步契约 §3.3.1）原样存在 `data_json` 里，写出时不用另算：
//! 改了那组字段的写入点与合并都已经重新盖过章（`crate::field_groups`）。
//!
//! 云端上传时**以远端文档为底**：除 `todos / tombstones / todoLists / listTombstones / images /
//! updatedAt / version / deviceId` 外的顶层键（含 `settings`、`settingsUpdatedAt` 与未知键）
//! 一律原样保留。远端 304 时拿不到正文，所以把基准版本的这部分（"信封"）存在
//! `meta.remote_envelope`，见 `sync::pull`。记录与墓碑（含清单与清单墓碑）每次都从本地表
//! 重建：本地表已经合并过基准版本，写出的就是"远端 ∪ 本地"按规则合并后的结果。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::NaiveTime;
use chrono_tz::Tz;
use rusqlite::Connection;
use serde_json::{json, Map, Value};
use tracing::{debug, warn};

use crate::db::repo;
use crate::model::{list_id_state, ListIdState};
use crate::sync::images::is_safe_image_name;
use crate::time::{normalize_datetime, now_iso_string};

/// 云端写出的 sync-data 格式版本（远端文档带了更高版本号时保留远端的）。
pub const SYNC_FORMAT_VERSION: &str = "4.0";
/// 云端写出文档时的 `deviceId`。
pub const CLOUD_DEVICE_ID: &str = "minitodo-cloud";
/// todo / subtask 墓碑的保留期（天）。写出时丢弃更早的墓碑，本地墓碑表同样按此清理。
/// 清单墓碑**永不过期**（契约 §13-10），不受它约束。
pub const TOMBSTONE_RETENTION_DAYS: i64 = 30;
/// 顶层键：全部未删除的清单（含默认清单 id 1）。
pub const KEY_TODO_LISTS: &str = "todoLists";
/// 顶层键：清单删除墓碑。
pub const KEY_LIST_TOMBSTONES: &str = "listTombstones";
/// 由本地表重建、不进信封的顶层键（记录与墓碑）。
const RECORD_KEYS: [&str; 4] = ["todos", "tombstones", KEY_TODO_LISTS, KEY_LIST_TOMBSTONES];

/// 去掉记录与墓碑键，剩下的就是信封（远端 304 时重建上传文档用）。
pub fn strip_record_keys(doc: &mut Map<String, Value>) {
    for key in RECORD_KEYS {
        doc.remove(key);
    }
}

/// 墓碑的实体类型。todo 与 subtask 的 id 是两个独立命名空间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntityType {
    Todo,
    Subtask,
}

impl EntityType {
    pub fn as_str(self) -> &'static str {
        match self {
            EntityType::Todo => "todo",
            EntityType::Subtask => "subtask",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "todo" => Some(EntityType::Todo),
            "subtask" => Some(EntityType::Subtask),
            _ => None,
        }
    }
}

/// 一条（已校验、时间已规范化的）墓碑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    pub entity_type: EntityType,
    /// 十进制 i64 字符串（与本地 `tombstones.entity_id` / 记录主键一致）。
    pub entity_id: String,
    /// 规范格式 `YYYY-MM-DD HH:MM:SS`。
    pub deleted_at: String,
}

impl Tombstone {
    /// 从远端 JSON 解析。不合法（类型未知 / id 不是整数 / 时间无法解析）→ `None`。
    pub fn from_value(v: &Value, tz: Tz) -> Option<Self> {
        let entity_type = EntityType::parse(v.get("entityType")?.as_str()?)?;
        let entity_id = entity_id_of(v)?;
        let deleted_at = normalize_datetime(v.get("deletedAt")?.as_str()?, tz, NaiveTime::MIN)?;
        Some(Tombstone {
            entity_type,
            entity_id: entity_id.to_string(),
            deleted_at,
        })
    }

    /// 写出到 sync-data 的形态。`entityId` 必须是整数（PC 端是 i64），否则不写出。
    pub fn to_value(&self) -> Option<Value> {
        let id = self.entity_id.parse::<i64>().ok()?;
        Some(json!({
            "entityType": self.entity_type.as_str(),
            "entityId": id,
            "deletedAt": self.deleted_at,
        }))
    }
}

/// 墓碑 / 清单墓碑的 `entityId`：整数，或可解析为整数的字符串（与 todo 墓碑同样宽松）。
fn entity_id_of(v: &Value) -> Option<i64> {
    match v.get("entityId")? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// 一条（已校验、时间已规范化的）清单墓碑（顶层 `listTombstones` 的元素）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListTombstone {
    /// 十进制 i64 字符串（与本地 `list_tombstones.entity_id` / 清单主键一致）。
    pub entity_id: String,
    /// 规范格式 `YYYY-MM-DD HH:MM:SS`。
    pub deleted_at: String,
}

impl ListTombstone {
    /// 从远端 JSON 解析。不合法（id 不是整数 / 时间无法解析）→ `None`。
    pub fn from_value(v: &Value, tz: Tz) -> Option<Self> {
        let entity_id = entity_id_of(v)?;
        let deleted_at = normalize_datetime(v.get("deletedAt")?.as_str()?, tz, NaiveTime::MIN)?;
        Some(ListTombstone {
            entity_id: entity_id.to_string(),
            deleted_at,
        })
    }

    /// 写出到 sync-data 的形态。`entityId` 必须是整数（PC 端是 i64），否则不写出；默认清单的
    /// 墓碑永不写出（契约 §2）。
    pub fn to_value(&self) -> Option<Value> {
        let id = self
            .entity_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id != crate::model::DEFAULT_LIST_ID)?;
        Some(json!({
            "entityId": id,
            "deletedAt": self.deleted_at,
        }))
    }
}

/// 远端清单记录的 id：必须是 JSON 整数（PC 是 i64）。缺 id / 不是对象 / id 不是整数的记录
/// 跳过并计数（契约 §4-5），绝不当作删除。
pub fn list_record_id(v: &Value) -> Option<String> {
    if !v.is_object() {
        return None;
    }
    v.get("id").and_then(Value::as_i64).map(|id| id.to_string())
}

/// 解析后的远端文档。
#[derive(Debug, Clone)]
pub struct RemoteDoc {
    map: Map<String, Value>,
}

impl RemoteDoc {
    /// 解析远端 JSON。读不懂的文档一律报错——调用方绝不能拿自己的数据覆盖它。
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        let v: Value = serde_json::from_str(json)
            .map_err(|e| anyhow::anyhow!("解析 sync-data 失败: {}", e))?;
        Self::from_value(v)
    }

    pub fn from_value(v: Value) -> anyhow::Result<Self> {
        let Value::Object(map) = v else {
            anyhow::bail!("sync-data 顶层不是 JSON 对象");
        };
        for key in [
            "todos",
            "tombstones",
            "images",
            KEY_TODO_LISTS,
            KEY_LIST_TOMBSTONES,
        ] {
            if let Some(val) = map.get(key) {
                if !val.is_array() && !val.is_null() {
                    anyhow::bail!("sync-data 的 `{}` 不是数组", key);
                }
            }
        }
        Ok(RemoteDoc { map })
    }

    pub fn todos(&self) -> &[Value] {
        self.map
            .get("todos")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// 是否带 `tombstones` 键（新协议写入方一定会写，哪怕是空数组）。
    /// 没有这个键 = 旧版 PC 写的文档，pull 才允许走"缺席即删除"的兼容路径。
    pub fn has_tombstones_key(&self) -> bool {
        self.map.contains_key("tombstones")
    }

    /// 合法的远端墓碑 + 被跳过的非法条目数。
    pub fn tombstones(&self, tz: Tz) -> (Vec<Tombstone>, usize) {
        let mut out = Vec::new();
        let mut invalid = 0;
        if let Some(arr) = self.map.get("tombstones").and_then(Value::as_array) {
            for v in arr {
                match Tombstone::from_value(v, tz) {
                    Some(t) => out.push(t),
                    None => invalid += 1,
                }
            }
        }
        (out, invalid)
    }

    /// 远端清单记录（`todoLists`）。没有这个键（旧格式 / 还没有新版本写过）或为 null 时为空：
    /// 远端没有清单信息，合并时本地清单一条都不动。
    pub fn lists(&self) -> &[Value] {
        self.map
            .get(KEY_TODO_LISTS)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// 合法的远端清单墓碑 + 被跳过的非法条目数。默认清单（`entityId = 1`）的墓碑直接忽略
    /// （不存、不传播，也不算非法条目）。
    pub fn list_tombstones(&self, tz: Tz) -> (Vec<ListTombstone>, usize) {
        let mut out = Vec::new();
        let mut invalid = 0;
        let default_id = crate::model::DEFAULT_LIST_ID.to_string();
        if let Some(arr) = self.map.get(KEY_LIST_TOMBSTONES).and_then(Value::as_array) {
            for v in arr {
                match ListTombstone::from_value(v, tz) {
                    Some(t) if t.entity_id == default_id => {
                        debug!(
                            target: "minitodo_cloud::sync",
                            "ignore remote list tombstone for the default list"
                        );
                    }
                    Some(t) => out.push(t),
                    None => invalid += 1,
                }
            }
        }
        (out, invalid)
    }

    pub fn settings(&self) -> Option<&Value> {
        self.map.get("settings")
    }

    /// 信封：除记录与墓碑（`todos` / `tombstones` / `todoLists` / `listTombstones`）外的全部顶层键。
    pub fn envelope(&self) -> Map<String, Value> {
        let mut env = self.map.clone();
        strip_record_keys(&mut env);
        env
    }
}

/// 信封里 `images` 清单中合法（K5）的文件名。
pub fn envelope_images(envelope: &Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = envelope.get("images").and_then(Value::as_array) {
        for v in arr {
            match v.as_str() {
                Some(name) if is_safe_image_name(name) => out.push(name.to_string()),
                other => debug!(
                    target: "minitodo_cloud::sync",
                    "skip unsafe image name in remote list: {:?}", other
                ),
            }
        }
    }
    out
}

/// 远端缺 `settings` 时写的最小合法 PC `AppSettings`：`isFixed` / `windowPosition` /
/// `windowSize` 在 PC 端没有 `serde(default)`，缺失会导致 PC 反序列化失败。
/// 写占位时**绝不**同时写 `settingsUpdatedAt`（K3-5：PC 因而不会应用占位）。
pub fn placeholder_settings() -> Value {
    json!({
        "isFixed": false,
        "windowPosition": null,
        "windowSize": null,
    })
}

/// 按 `sortOrder` 升序、再按 id 升序（数字 id 按数值）排序，保证输出稳定。
fn cmp_records(a: &Value, b: &Value) -> Ordering {
    let order = |v: &Value| v.get("sortOrder").and_then(Value::as_i64).unwrap_or(0);
    order(a).cmp(&order(b)).then_with(|| {
        match (
            a.get("id").and_then(Value::as_i64),
            b.get("id").and_then(Value::as_i64),
        ) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => crate::util::id_string(a).cmp(&crate::util::id_string(b)),
        }
    })
}

/// 用本地 SQLite 当前状态 + 基准信封构造要上传的文档（K2）。
///
/// - `todos`：本地全部 todo（嵌套各自的 subtasks）。本地状态已经合并过基准版本，
///   所以它就是"远端 ∪ 本地"按 K3 合并后的结果。清单归属（契约 §13-7）：未知（`listId` 缺失 /
///   null）时 `listId` 与 `listUpdatedAt` 都不写；已知时写 `listId`，有 `listUpdatedAt` 就一并写。
/// - `tombstones`：本地墓碑表（已包含合并进来的远端墓碑），按保留期过滤。
/// - `todoLists` / `listTombstones`：本地全部清单（总是含默认清单 id 1，本地缺它时按初始值补上）
///   与全部清单墓碑（永不过期，契约 §1 / §13-10），同样是合并后的结果。
/// - `images`：调用方算好的清单。
/// - 其它顶层键来自 `envelope`，原样保留；`settings` 缺失时写占位并去掉
///   `settingsUpdatedAt`。
pub fn build_outgoing_doc(
    conn: &Connection,
    envelope: &Map<String, Value>,
    images: Vec<String>,
    tz: Tz,
    retention_cutoff: &str,
) -> rusqlite::Result<Map<String, Value>> {
    let mut subs_by_todo: HashMap<String, Vec<Value>> = HashMap::new();
    for row in repo::all_subtasks(conn)? {
        match serde_json::from_str::<Value>(&row.data_json) {
            Ok(v) if v.is_object() => subs_by_todo.entry(row.todo_id).or_default().push(v),
            _ => warn!(target: "minitodo_cloud::push", "skip corrupt subtask row {}", row.id),
        }
    }

    let mut todos = Vec::new();
    for row in repo::all_todos(conn)? {
        let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&row.data_json) else {
            warn!(target: "minitodo_cloud::push", "skip corrupt todo row {}", row.id);
            continue;
        };
        // 未知的归属两个键都不写（契约 §12-5 / §13-7：与旧写入方一样，未知永远不会覆盖别人的已知值）；
        // 已知时 listUpdatedAt 为 null 就当没有
        match list_id_state(&obj) {
            ListIdState::Unknown => {
                obj.remove("listId");
                obj.remove("listUpdatedAt");
            }
            ListIdState::Known(_) if obj.get("listUpdatedAt").is_some_and(Value::is_null) => {
                obj.remove("listUpdatedAt");
            }
            _ => {}
        }
        let mut subs = subs_by_todo.remove(&row.id).unwrap_or_default();
        subs.sort_by(cmp_records);
        obj.insert("subtasks".into(), Value::Array(subs));
        todos.push(Value::Object(obj));
    }
    todos.sort_by(cmp_records);
    if !subs_by_todo.is_empty() {
        debug!(
            target: "minitodo_cloud::push",
            "{} subtask group(s) without parent todo were not exported",
            subs_by_todo.len()
        );
    }

    let mut tombs: Vec<Tombstone> = Vec::new();
    for (typ, id, deleted_at) in repo::list_tombstones(conn)? {
        let Some(entity_type) = EntityType::parse(&typ) else {
            continue;
        };
        let Some(deleted_at) = normalize_datetime(&deleted_at, tz, NaiveTime::MIN) else {
            continue;
        };
        if deleted_at.as_str() < retention_cutoff {
            continue;
        }
        tombs.push(Tombstone {
            entity_type,
            entity_id: id,
            deleted_at,
        });
    }
    tombs.sort_by(|a, b| {
        a.entity_type.cmp(&b.entity_type).then_with(|| {
            let ai = a.entity_id.parse::<i64>().unwrap_or(i64::MAX);
            let bi = b.entity_id.parse::<i64>().unwrap_or(i64::MAX);
            ai.cmp(&bi)
        })
    });
    let tombstones: Vec<Value> = tombs.iter().filter_map(Tombstone::to_value).collect();
    let (lists, list_tombstones) = outgoing_lists(conn, tz)?;

    let mut doc = envelope.clone();
    let version = doc
        .get("version")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(SYNC_FORMAT_VERSION)
        .to_string();
    doc.insert("version".into(), json!(version));
    doc.insert("deviceId".into(), json!(CLOUD_DEVICE_ID));
    doc.insert("updatedAt".into(), json!(now_iso_string(tz)));
    if !doc.get("settings").is_some_and(Value::is_object) {
        doc.insert("settings".into(), placeholder_settings());
        doc.remove("settingsUpdatedAt");
    }
    doc.insert("todos".into(), Value::Array(todos));
    doc.insert(
        "images".into(),
        Value::Array(images.into_iter().map(Value::String).collect()),
    );
    doc.insert("tombstones".into(), Value::Array(tombstones));
    doc.insert(KEY_TODO_LISTS.into(), Value::Array(lists));
    doc.insert(KEY_LIST_TOMBSTONES.into(), Value::Array(list_tombstones));
    Ok(doc)
}

/// 要写出的 `todoLists`（按 `(sortOrder, id)` 排序，总是含默认清单）与 `listTombstones`
/// （全部、按 id 排序，永不过期；默认清单的墓碑不写）。
fn outgoing_lists(conn: &Connection, tz: Tz) -> rusqlite::Result<(Vec<Value>, Vec<Value>)> {
    let default_id = crate::model::DEFAULT_LIST_ID.to_string();
    let mut has_default = false;
    let mut lists = Vec::new();
    for row in repo::all_list_rows(conn)? {
        match serde_json::from_str::<Value>(&row.data_json) {
            Ok(v) if v.is_object() => {
                has_default |= row.id == default_id;
                lists.push(v);
            }
            _ => warn!(target: "minitodo_cloud::push", "skip corrupt list row {}", row.id),
        }
    }
    if !has_default {
        // 本地缺默认清单（不该发生：建库与每次合并都会补建）：照样写出它的初始记录
        lists.push(Value::Object(crate::model::default_list_record()));
    }
    lists.sort_by(cmp_records);

    let mut tombs: Vec<ListTombstone> = Vec::new();
    for (id, deleted_at) in repo::all_list_tombstones(conn)? {
        let Some(deleted_at) = normalize_datetime(&deleted_at, tz, NaiveTime::MIN) else {
            continue;
        };
        tombs.push(ListTombstone {
            entity_id: id,
            deleted_at,
        });
    }
    tombs.sort_by_key(|t| t.entity_id.parse::<i64>().unwrap_or(i64::MAX));
    let list_tombstones = tombs.iter().filter_map(ListTombstone::to_value).collect();
    Ok((lists, list_tombstones))
}

/// 去重、过滤 K5 非法名、排序。
pub fn normalize_image_list(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let set: HashSet<String> = names
        .into_iter()
        .filter(|n| is_safe_image_name(n))
        .collect();
    let mut out: Vec<String> = set.into_iter().collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz() -> Tz {
        "Asia/Shanghai".parse().unwrap()
    }

    #[test]
    fn tombstone_parse_accepts_numeric_and_string_ids() {
        let t = Tombstone::from_value(
            &json!({"entityType": "todo", "entityId": 12, "deletedAt": "2026-05-13T10:00:00"}),
            tz(),
        )
        .unwrap();
        assert_eq!(t.entity_type, EntityType::Todo);
        assert_eq!(t.entity_id, "12");
        assert_eq!(t.deleted_at, "2026-05-13 10:00:00");
        let t2 = Tombstone::from_value(
            &json!({"entityType": "subtask", "entityId": "7", "deletedAt": "2026-05-13 10:00:00"}),
            tz(),
        )
        .unwrap();
        assert_eq!(t2.entity_id, "7");
        assert_eq!(
            t2.to_value().unwrap(),
            json!({"entityType": "subtask", "entityId": 7, "deletedAt": "2026-05-13 10:00:00"})
        );
    }

    #[test]
    fn tombstone_parse_rejects_invalid() {
        for bad in [
            json!({"entityType": "note", "entityId": 1, "deletedAt": "2026-05-13 10:00:00"}),
            json!({"entityType": "todo", "entityId": "abc", "deletedAt": "2026-05-13 10:00:00"}),
            json!({"entityType": "todo", "entityId": 1.5, "deletedAt": "2026-05-13 10:00:00"}),
            json!({"entityType": "todo", "entityId": 1, "deletedAt": "yesterday"}),
            json!({"entityType": "todo", "entityId": 1}),
            json!("todo:1"),
        ] {
            assert!(Tombstone::from_value(&bad, tz()).is_none(), "{}", bad);
        }
    }

    #[test]
    fn remote_doc_rejects_unreadable_shapes() {
        assert!(RemoteDoc::parse("not json").is_err());
        assert!(RemoteDoc::parse("[1,2]").is_err());
        assert!(RemoteDoc::parse(r#"{"todos": {"a": 1}}"#).is_err());
        assert!(RemoteDoc::parse(r#"{"tombstones": "x"}"#).is_err());
        assert!(RemoteDoc::parse(r#"{"todoLists": {"id": 1}}"#).is_err());
        assert!(RemoteDoc::parse(r#"{"listTombstones": 5}"#).is_err());
        let ok = RemoteDoc::parse(r#"{"todos": null, "todoLists": null}"#).unwrap();
        assert!(ok.todos().is_empty());
        assert!(ok.lists().is_empty(), "null 与缺键一样：远端没有清单信息");
        assert!(!ok.has_tombstones_key());
    }

    #[test]
    fn list_tombstones_parse_skip_invalid_and_ignore_default_list() {
        let doc = RemoteDoc::from_value(json!({
            "todoLists": [{"id": 1, "name": "待办清单"}],
            "listTombstones": [
                {"entityId": 1731000000000123_i64, "deletedAt": "2026-11-01T10:00:00"},
                {"entityId": "42", "deletedAt": "2026-11-01 10:00:00"},
                {"entityId": 1, "deletedAt": "2026-11-01 10:00:00"},
                {"entityId": "abc", "deletedAt": "2026-11-01 10:00:00"},
                {"entityId": 7, "deletedAt": "yesterday"},
                {"entityId": 1.5, "deletedAt": "2026-11-01 10:00:00"},
                "list:9"
            ]
        }))
        .unwrap();
        assert_eq!(doc.lists().len(), 1);
        let (stones, invalid) = doc.list_tombstones(tz());
        assert_eq!(
            stones,
            vec![
                ListTombstone {
                    entity_id: "1731000000000123".into(),
                    deleted_at: "2026-11-01 10:00:00".into()
                },
                ListTombstone {
                    entity_id: "42".into(),
                    deleted_at: "2026-11-01 10:00:00".into()
                },
            ]
        );
        assert_eq!(invalid, 4, "默认清单的墓碑被忽略，不算非法条目");
    }

    #[test]
    fn list_record_id_requires_an_integer_id_on_an_object() {
        assert_eq!(
            list_record_id(&json!({"id": 1731000000000123_i64})).as_deref(),
            Some("1731000000000123")
        );
        for bad in [
            json!({"id": "5"}),
            json!({"id": 1.5}),
            json!({"name": "x"}),
            json!(5),
        ] {
            assert_eq!(list_record_id(&bad), None, "{}", bad);
        }
    }

    #[test]
    fn envelope_keeps_everything_but_records() {
        let doc = RemoteDoc::from_value(json!({
            "version": "4.0",
            "todos": [],
            "tombstones": [],
            "settings": {"isFixed": true},
            "settingsUpdatedAt": "2026-05-13 10:00:00",
            "futureKey": {"nested": [1, 2]},
            "images": ["a.png"],
            "todoLists": [{"id": 1, "name": "待办清单"}],
            "listTombstones": []
        }))
        .unwrap();
        let env = doc.envelope();
        for owned in ["todos", "tombstones", "todoLists", "listTombstones"] {
            assert!(!env.contains_key(owned), "{} 由本地表重建，不进信封", owned);
        }
        assert_eq!(env["futureKey"], json!({"nested": [1, 2]}));
        assert_eq!(env["settingsUpdatedAt"], json!("2026-05-13 10:00:00"));
        assert_eq!(env["settings"], json!({"isFixed": true}));
    }

    #[test]
    fn envelope_images_filters_unsafe_names() {
        let env = json!({"images": ["ok.png", "../etc/passwd", "a b.png", 3, ".hidden.png"]});
        assert_eq!(envelope_images(env.as_object().unwrap()), vec!["ok.png"]);
    }

    #[test]
    fn placeholder_settings_has_pc_required_fields() {
        // PC 端 AppSettings 必填字段：isFixed / windowPosition / windowSize
        let v = placeholder_settings();
        assert!(v.get("isFixed").is_some());
        assert!(v.get("windowPosition").is_some());
        assert!(v.get("windowSize").is_some());
    }

    fn mem_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        crate::db::schema::init(&c).unwrap();
        c
    }

    #[test]
    fn outgoing_doc_preserves_envelope_and_replaces_owned_keys() {
        let c = mem_db();
        repo::upsert_todo(
            &c,
            "1",
            r#"{"id":1,"title":"a","sortOrder":2,"updatedAt":"2026-05-13 10:00:00"}"#,
            "2026-05-13 10:00:00",
        )
        .unwrap();
        repo::upsert_todo(
            &c,
            "2",
            r#"{"id":2,"title":"b","sortOrder":1,"updatedAt":"2026-05-13 10:00:00"}"#,
            "2026-05-13 10:00:00",
        )
        .unwrap();
        repo::upsert_subtask(
            &c,
            "9",
            "1",
            r#"{"id":9,"parentId":1,"title":"s","updatedAt":"2026-05-13 10:00:00"}"#,
            "2026-05-13 10:00:00",
        )
        .unwrap();
        let env = json!({
            "version": "4.1",
            "deviceId": "dev_pc",
            "updatedAt": "old",
            "settings": {"isFixed": true, "theme": "x"},
            "settingsUpdatedAt": "2026-05-01 00:00:00",
            "futureKey": [1, 2, 3],
            // 旧版 cloud 存下的信封里可能还带着它们：一律被本地表的内容取代
            "todoLists": [{"id": 99, "name": "stale"}],
            "listTombstones": [{"entityId": 98, "deletedAt": "2026-05-01 00:00:00"}]
        });
        let doc = build_outgoing_doc(
            &c,
            env.as_object().unwrap(),
            vec!["a.png".into()],
            tz(),
            "2000-01-01 00:00:00",
        )
        .unwrap();
        assert_eq!(doc["version"], json!("4.1"));
        assert_eq!(doc["deviceId"], json!(CLOUD_DEVICE_ID));
        assert_ne!(doc["updatedAt"], json!("old"));
        assert_eq!(doc["settings"], json!({"isFixed": true, "theme": "x"}));
        assert_eq!(doc["settingsUpdatedAt"], json!("2026-05-01 00:00:00"));
        assert_eq!(doc["futureKey"], json!([1, 2, 3]));
        assert_eq!(doc["images"], json!(["a.png"]));
        assert_eq!(doc["tombstones"], json!([]));
        let todos = doc["todos"].as_array().unwrap();
        // sortOrder 升序
        assert_eq!(todos[0]["id"], json!(2));
        assert_eq!(todos[1]["id"], json!(1));
        assert_eq!(todos[1]["subtasks"][0]["id"], json!(9));
        assert_eq!(todos[0]["subtasks"], json!([]));
        assert_eq!(
            doc["todoLists"],
            json!([crate::model::default_list_record()]),
            "只有默认清单"
        );
        assert_eq!(doc["listTombstones"], json!([]));
    }

    #[test]
    fn outgoing_doc_writes_all_lists_and_list_tombstones() {
        let c = mem_db();
        repo::upsert_list(
            &c,
            "1731000000000123",
            r#"{"id":1731000000000123,"name":"工作","sortOrder":1,"futureField":true}"#,
            "2026-11-01 10:00:00",
        )
        .unwrap();
        repo::upsert_list(
            &c,
            "1731000000000999",
            r#"{"id":1731000000000999,"name":"生活","sortOrder":1}"#,
            "2026-11-01 10:00:00",
        )
        .unwrap();
        repo::upsert_list(&c, "7", "corrupt", "2026-11-01 10:00:00").unwrap();
        repo::add_list_tombstone(&c, "50", "2026-10-30T11:00:00").unwrap();
        repo::add_list_tombstone(&c, "40", "2026-10-30 10:00:00").unwrap();
        // 早于 todo 墓碑保留期：清单墓碑永不过期，照样写出（契约 §13-10）
        repo::add_list_tombstone(&c, "30", "2026-01-01 10:00:00").unwrap();
        repo::add_list_tombstone(&c, "not-a-number", "2026-10-30 10:00:00").unwrap();
        let doc = build_outgoing_doc(&c, &Map::new(), vec![], tz(), "2026-10-01 00:00:00").unwrap();
        let ids: Vec<i64> = doc["todoLists"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["id"].as_i64().unwrap())
            .collect();
        assert_eq!(
            ids,
            vec![1, 1731000000000123, 1731000000000999],
            "按 (sortOrder, id) 排序；坏行不写出"
        );
        assert_eq!(
            doc["todoLists"][1]["futureField"],
            json!(true),
            "未知字段原样保留"
        );
        assert_eq!(
            doc["listTombstones"],
            json!([
                {"entityId": 30, "deletedAt": "2026-01-01 10:00:00"},
                {"entityId": 40, "deletedAt": "2026-10-30 10:00:00"},
                {"entityId": 50, "deletedAt": "2026-10-30 11:00:00"}
            ])
        );

        // 本地缺默认清单（不该发生）：照样写出它的初始记录
        c.execute("DELETE FROM todo_lists WHERE id = '1'", [])
            .unwrap();
        let doc = build_outgoing_doc(&c, &Map::new(), vec![], tz(), "2026-10-01 00:00:00").unwrap();
        assert_eq!(doc["todoLists"][0]["id"], json!(1));
        assert_eq!(doc["todoLists"][0]["name"], json!("待办清单"));
    }

    /// 契约 §12-5 / §13-7：清单未知（缺失 / null）的待办上传时 `listId` / `listUpdatedAt` 都不写；
    /// 已知（含 1）照常写 `listId`，有 `listUpdatedAt` 就一并写（null 当没有）。
    #[test]
    fn outgoing_doc_omits_unknown_list_ids() {
        let c = mem_db();
        for (id, data) in [
            ("1", r#"{"id":1,"title":"missing"}"#),
            ("2", r#"{"id":2,"title":"null","listId":null}"#),
            ("3", r#"{"id":3,"title":"default","listId":1}"#),
            ("4", r#"{"id":4,"title":"work","listId":1731000000000123}"#),
            (
                "5",
                r#"{"id":5,"title":"stray","listUpdatedAt":"2026-11-01 09:00:00"}"#,
            ),
            (
                "6",
                r#"{"id":6,"title":"moved","listId":5,"listUpdatedAt":"2026-11-01 09:00:00"}"#,
            ),
            (
                "7",
                r#"{"id":7,"title":"null-at","listId":5,"listUpdatedAt":null}"#,
            ),
        ] {
            repo::upsert_todo(&c, id, data, "2026-11-01 10:00:00").unwrap();
        }
        let doc = build_outgoing_doc(&c, &Map::new(), vec![], tz(), "2000-01-01 00:00:00").unwrap();
        let owners: Vec<(Option<Value>, Option<Value>)> = doc["todos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t.get("listId").cloned(), t.get("listUpdatedAt").cloned()))
            .collect();
        assert_eq!(
            owners,
            vec![
                (None, None),
                (None, None),
                (Some(json!(1)), None),
                (Some(json!(1731000000000123_i64)), None),
                (None, None),
                (Some(json!(5)), Some(json!("2026-11-01 09:00:00"))),
                (Some(json!(5)), None),
            ]
        );
    }

    #[test]
    fn list_tombstone_for_default_list_is_never_written() {
        let t = ListTombstone {
            entity_id: "1".into(),
            deleted_at: "2026-11-01 10:00:00".into(),
        };
        assert_eq!(t.to_value(), None);
        let t = ListTombstone {
            entity_id: "x".into(),
            deleted_at: "2026-11-01 10:00:00".into(),
        };
        assert_eq!(t.to_value(), None);
    }

    #[test]
    fn outgoing_doc_writes_placeholder_without_settings_updated_at() {
        let c = mem_db();
        let env = json!({"settingsUpdatedAt": "2026-05-01 00:00:00"});
        let doc = build_outgoing_doc(
            &c,
            env.as_object().unwrap(),
            vec![],
            tz(),
            "2000-01-01 00:00:00",
        )
        .unwrap();
        assert_eq!(doc["settings"], placeholder_settings());
        assert!(
            !doc.contains_key("settingsUpdatedAt"),
            "占位 settings 绝不能带 settingsUpdatedAt，否则 PC 会应用占位"
        );
        assert_eq!(doc["version"], json!(SYNC_FORMAT_VERSION));
        // PC 旧版 SyncData 的必填键全部存在
        for key in [
            "version",
            "deviceId",
            "updatedAt",
            "todos",
            "settings",
            "images",
        ] {
            assert!(doc.contains_key(key), "missing {}", key);
        }
    }

    #[test]
    fn outgoing_doc_tombstones_respect_retention_and_shape() {
        let c = mem_db();
        repo::add_tombstone(&c, "todo", "5", "2026-09-30 10:00:00").unwrap();
        repo::add_tombstone(&c, "subtask", "6", "2026-09-30T11:00:00").unwrap();
        repo::add_tombstone(&c, "todo", "7", "2026-01-01 10:00:00").unwrap(); // 过期
        repo::add_tombstone(&c, "todo", "not-a-number", "2026-09-30 10:00:00").unwrap();
        let doc = build_outgoing_doc(&c, &Map::new(), vec![], tz(), "2026-09-01 00:00:00").unwrap();
        assert_eq!(
            doc["tombstones"],
            json!([
                {"entityType": "todo", "entityId": 5, "deletedAt": "2026-09-30 10:00:00"},
                {"entityType": "subtask", "entityId": 6, "deletedAt": "2026-09-30 11:00:00"}
            ])
        );
    }

    #[test]
    fn normalize_image_list_dedups_filters_and_sorts() {
        assert_eq!(
            normalize_image_list(vec![
                "b.png".to_string(),
                "a.png".to_string(),
                "b.png".to_string(),
                "../x.png".to_string()
            ]),
            vec!["a.png", "b.png"]
        );
    }
}
