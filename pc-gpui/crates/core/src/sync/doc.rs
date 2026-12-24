//! 同步文档编解码（gzip + 可选 E2EE）与 JSON 层面的合并 / 差异判断（K2 / K3）。

use crate::data::EXPORT_VERSION;
use crate::db::models::{
    ListTombstone, SubTask, Todo, Tombstone, DEFAULT_LIST_CREATED_AT, DEFAULT_LIST_ID,
};
use crate::db::sync_store::{
    self, EntityKind, ListAssignment, ListTombstoneIndex, LocalRecords, TombstoneIndex,
};
use crate::db::time::{normalize_datetime, now_local, DefaultTime};
use crate::db::AppSettings;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read as _, Write as _};

/// 远端同步文档解压后的大小上限，防止异常 / 恶意数据把内存撑爆
pub(super) const MAX_SYNC_DOC_BYTES: u64 = 256 * 1024 * 1024;

/// 上传前的本地快照（同一把锁内读取）
pub(super) struct LocalState {
    pub records: LocalRecords,
    pub settings: AppSettings,
    pub settings_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DocMode {
    /// 智能同步：本地 ∪ 远端（LWW + 墓碑）
    Merge,
    /// 强制推送：远端 = 本地
    ForcePush,
}

/// `sync-data.json.gz` 的顶层结构（K2）。
///
/// 反序列化尽量宽容：标量字段类型不对时取默认值；单条墓碑 / 图片名无法识别时跳过；
/// 但 `todos` / `tombstones` / `todoLists` / `listTombstones` 不是数组（结构都看不懂）时报错，同步随之中止。
/// 未声明的顶层键收进 `extra`，下次上传原样写回（前向兼容）。
///
/// 清单（v31，格式 4.1）是两个显式的新顶层键 `todoLists` / `listTombstones`，**不**在 `extra` 里：旧版本
/// （v2.5.0 / 3.0.x）不认识它们，正是经它们自己的 `extra` 原样带回，清单定义与清单墓碑才不会被旧设备抹掉。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncData {
    #[serde(default, deserialize_with = "de_lenient_string")]
    pub version: String,
    #[serde(default, deserialize_with = "de_lenient_string")]
    pub device_id: String,
    /// 元信息：文档生成时间（ISO 8601 带偏移），不参与合并判断
    #[serde(default, deserialize_with = "de_lenient_string")]
    pub updated_at: String,
    /// 待办（嵌套 subtasks），原始 JSON
    #[serde(default, deserialize_with = "de_array")]
    pub todos: Vec<Value>,
    /// PC 的 AppSettings 对象，cloud 原样透传
    #[serde(default)]
    pub settings: Value,
    /// settings 的版本（K1 规范时间）；缺失表示旧版写入方 / cloud 占位，不会被应用
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_settings_updated_at"
    )]
    pub settings_updated_at: Option<String>,
    #[serde(default, deserialize_with = "de_images")]
    pub images: Vec<String>,
    #[serde(default, deserialize_with = "de_tombstones")]
    pub tombstones: Vec<Tombstone>,
    /// 待办清单（v31），原始 JSON（看不懂的记录原样带进上传文档）。`None` = 远端文档没有这个键（旧版本写入方 /
    /// 还没有新版本写过）：视为"远端没有清单信息"，合并与强制拉取都不删本地清单（契约 §1）
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_todo_lists"
    )]
    pub todo_lists: Option<Vec<Value>>,
    /// 清单删除墓碑（v31）。不进共用的 `tombstones`（旧版本丢弃未知 `entityType`）；默认清单的墓碑在解析时丢弃
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_list_tombstones"
    )]
    pub list_tombstones: Option<Vec<ListTombstone>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn de_lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

fn de_array<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Value>, D::Error> {
    match Value::deserialize(d)? {
        Value::Array(items) => Ok(items),
        Value::Null => Ok(Vec::new()),
        _ => Err(serde::de::Error::custom("todos 必须是数组")),
    }
}

fn de_settings_updated_at<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => {
            let normalized = normalize_datetime(&s, DefaultTime::StartOfDay);
            if normalized.is_none() {
                log::warn!("[sync] 忽略无法识别的 settingsUpdatedAt: {:?}", s);
            }
            normalized
        }
        _ => None,
    })
}

fn de_images<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    })
}

fn de_tombstones<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Tombstone>, D::Error> {
    match Value::deserialize(d)? {
        Value::Array(items) => Ok(items
            .iter()
            .filter_map(|v| {
                let parsed = sync_store::parse_tombstone(v);
                if parsed.is_none() {
                    log::warn!("[sync] 忽略无法识别的远端墓碑: {}", v);
                }
                parsed
            })
            .collect()),
        Value::Null => Ok(Vec::new()),
        _ => Err(serde::de::Error::custom("tombstones 必须是数组")),
    }
}

/// `todoLists`：数组原样保留；`null` 同缺失（远端没有清单信息）；其它类型报错
fn de_todo_lists<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<Value>>, D::Error> {
    match Value::deserialize(d)? {
        Value::Array(items) => Ok(Some(items)),
        Value::Null => Ok(None),
        _ => Err(serde::de::Error::custom("todoLists 必须是数组")),
    }
}

/// `listTombstones`：逐条宽容解析，无法识别的与默认清单的墓碑跳过；`null` 同缺失；其它类型报错
fn de_list_tombstones<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ListTombstone>>, D::Error> {
    match Value::deserialize(d)? {
        Value::Array(items) => Ok(Some(
            items
                .iter()
                .filter_map(|v| {
                    let parsed = sync_store::parse_list_tombstone(v);
                    if parsed.is_none() {
                        log::warn!("[sync] 忽略无法识别 / 默认清单的远端清单墓碑: {}", v);
                    }
                    parsed
                })
                .collect(),
        )),
        Value::Null => Ok(None),
        _ => Err(serde::de::Error::custom("listTombstones 必须是数组")),
    }
}

pub(super) fn gzip_compress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .map_err(|e| format!("压缩失败: {}", e))?;
    encoder.finish().map_err(|e| format!("压缩完成失败: {}", e))
}

pub(super) fn gzip_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    GzDecoder::new(data)
        .take(MAX_SYNC_DOC_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("解压失败: {}", e))?;
    if out.len() as u64 > MAX_SYNC_DOC_BYTES {
        return Err("远端同步数据过大".to_string());
    }
    Ok(out)
}

/// 解码远端 `sync-data.json.gz`（支持可选 E2EE 封包、明文 gzip 与未压缩 JSON）。任何结构性问题都返回错误。
pub(crate) fn decode_sync_doc_with_passphrase(
    bytes: &[u8],
    passphrase: Option<&str>,
) -> Result<SyncData, String> {
    let decrypted;
    let payload = if mini_todo_protocol::crypto::is_encrypted(bytes) {
        let pass = passphrase.unwrap_or("");
        decrypted = mini_todo_protocol::crypto::decrypt(bytes, pass)?;
        decrypted.as_slice()
    } else {
        bytes
    };
    let json = if payload.starts_with(&[0x1f, 0x8b]) {
        gzip_decompress(payload)?
    } else {
        payload.to_vec()
    };
    let value: Value =
        serde_json::from_slice(&json).map_err(|e| format!("解析远程数据失败: {}", e))?;
    if !value.is_object() {
        return Err("解析远程数据失败: 顶层不是 JSON 对象".to_string());
    }
    serde_json::from_value(value).map_err(|e| format!("解析远程数据失败: {}", e))
}

#[cfg(test)]
pub(crate) fn decode_sync_doc(bytes: &[u8]) -> Result<SyncData, String> {
    decode_sync_doc_with_passphrase(bytes, None)
}

pub(super) fn iso_now() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

// ============================================================================
// 上传文档拼装（JSON 层面的合并，与 cloud push 同一套规则）
// ============================================================================

fn set_subtasks(v: &mut Value, subtasks: Vec<Value>) {
    if let Some(obj) = v.as_object_mut() {
        obj.insert("subtasks".to_string(), Value::Array(subtasks));
    }
}

/// 子任务列表合并：按 id LWW（平局本地），墓碑压制，没有 id 的远端项原样保留
fn merge_subtask_values(local: Vec<Value>, remote: &[Value], tombs: &TombstoneIndex) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(local.len() + remote.len());
    let mut index: HashMap<i64, usize> = HashMap::new();
    for v in local {
        if let Some(id) = sync_store::value_id(&v) {
            if sync_store::is_suppressed(
                tombs,
                EntityKind::Subtask,
                id,
                &sync_store::value_updated_at(&v),
            ) {
                continue;
            }
            index.insert(id, out.len());
        }
        out.push(v);
    }
    for r in remote {
        let Some(id) = sync_store::value_id(r) else {
            out.push(r.clone());
            continue;
        };
        let remote_at = sync_store::value_updated_at(r);
        match index.get(&id).copied() {
            Some(i) => {
                if remote_at > sync_store::value_updated_at(&out[i]) {
                    out[i] = r.clone();
                }
            }
            None => {
                if sync_store::is_suppressed(tombs, EntityKind::Subtask, id, &remote_at) {
                    continue;
                }
                index.insert(id, out.len());
                out.push(r.clone());
            }
        }
    }
    out
}

/// 待办列表合并（K3）：按 id LWW（平局本地），墓碑压制，并集；子任务逐条合并。
/// 本地已合并过远端，所以远端胜出的只可能是本地无法识别 / 无法落库的记录——
/// 它们被原样带进上传文档，绝不因为"本地没有"而从远端消失。
pub(super) fn merge_todo_values(
    local: Vec<Value>,
    remote: &[Value],
    tombs: &TombstoneIndex,
) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(local.len() + remote.len());
    let mut index: HashMap<i64, usize> = HashMap::new();
    for v in local {
        if let Some(id) = sync_store::value_id(&v) {
            if sync_store::is_suppressed(
                tombs,
                EntityKind::Todo,
                id,
                &sync_store::value_updated_at(&v),
            ) {
                continue;
            }
            index.insert(id, out.len());
        }
        out.push(v);
    }
    for r in remote {
        let Some(id) = sync_store::value_id(r) else {
            out.push(r.clone());
            continue;
        };
        let remote_at = sync_store::value_updated_at(r);
        match index.get(&id).copied() {
            Some(i) => {
                let local_subtasks = sync_store::value_subtasks(&out[i]).to_vec();
                let subtasks =
                    merge_subtask_values(local_subtasks, sync_store::value_subtasks(r), tombs);
                if remote_at > sync_store::value_updated_at(&out[i]) {
                    out[i] = r.clone();
                }
                set_subtasks(&mut out[i], subtasks);
            }
            None => {
                if sync_store::is_suppressed(tombs, EntityKind::Todo, id, &remote_at) {
                    continue;
                }
                let mut v = r.clone();
                let subtasks =
                    merge_subtask_values(Vec::new(), sync_store::value_subtasks(r), tombs);
                set_subtasks(&mut v, subtasks);
                index.insert(id, out.len());
                out.push(v);
            }
        }
    }
    dedupe_subtasks(&mut out);
    out
}

/// 同一个子任务 id 出现在多个待办下（旧版 cloud 允许改 parentId）时只保留 updatedAt
/// 最新的那一份（平局保留先出现的，即本地），避免上传文档里出现重复 id
fn dedupe_subtasks(todos: &mut [Value]) {
    // 子任务 id → (待办下标, 子任务下标, updatedAt)
    let mut winners: HashMap<i64, (usize, usize, String)> = HashMap::new();
    let mut duplicated = false;
    for (ti, todo) in todos.iter().enumerate() {
        for (si, sub) in sync_store::value_subtasks(todo).iter().enumerate() {
            let Some(id) = sync_store::value_id(sub) else {
                continue;
            };
            let at = sync_store::value_updated_at(sub);
            match winners.get(&id) {
                Some((_, _, best)) => {
                    duplicated = true;
                    if at > *best {
                        winners.insert(id, (ti, si, at));
                    }
                }
                None => {
                    winners.insert(id, (ti, si, at));
                }
            }
        }
    }
    if !duplicated {
        return;
    }
    for (ti, todo) in todos.iter_mut().enumerate() {
        let subtasks = sync_store::value_subtasks(todo);
        let kept: Vec<Value> = subtasks
            .iter()
            .enumerate()
            .filter(|(si, sub)| match sync_store::value_id(sub) {
                Some(id) => winners
                    .get(&id)
                    .is_some_and(|(wt, ws, _)| *wt == ti && ws == si),
                None => true,
            })
            .map(|(_, sub)| sub.clone())
            .collect();
        if kept.len() != subtasks.len() {
            set_subtasks(todo, kept);
        }
    }
}

/// 文档里每条记录的 (类型, id) → updatedAt（同键取最大）
fn record_versions(todos: &[Value]) -> BTreeMap<(EntityKind, i64), String> {
    let mut versions = BTreeMap::new();
    let mut put = |key: (EntityKind, i64), at: String| {
        let entry: &mut String = versions.entry(key).or_default();
        if at > *entry {
            *entry = at;
        }
    };
    for todo in todos {
        if let Some(id) = sync_store::value_id(todo) {
            put((EntityKind::Todo, id), sync_store::value_updated_at(todo));
        }
        for sub in sync_store::value_subtasks(todo) {
            if let Some(id) = sync_store::value_id(sub) {
                put((EntityKind::Subtask, id), sync_store::value_updated_at(sub));
            }
        }
    }
    versions
}

fn tombstone_set(tombstones: &[Tombstone], cutoff: &str) -> BTreeSet<(String, i64, String)> {
    tombstones
        .iter()
        .filter(|t| t.deleted_at.as_str() >= cutoff)
        .map(|t| (t.entity_type.clone(), t.entity_id, t.deleted_at.clone()))
        .collect()
}

/// 清单列表合并（契约 §4，JSON 层面，与 [`merge_todo_values`] 同一套规则）：按 id LWW（平局本地），墓碑压制，并集。
/// 本地已合并过远端，远端胜出的只可能是本地无法识别 / 无法落库的清单——原样带进上传文档，不因"本地没有"而从远端消失
pub(super) fn merge_list_values(
    local: Vec<Value>,
    remote: &[Value],
    tombs: &ListTombstoneIndex,
) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(local.len() + remote.len());
    let mut index: HashMap<i64, usize> = HashMap::new();
    for v in local {
        if let Some(id) = sync_store::value_id(&v) {
            if sync_store::is_list_suppressed(tombs, id, &sync_store::value_updated_at(&v)) {
                continue;
            }
            index.insert(id, out.len());
        }
        out.push(v);
    }
    for r in remote {
        let Some(id) = sync_store::value_id(r) else {
            out.push(r.clone());
            continue;
        };
        let remote_at = sync_store::value_updated_at(r);
        match index.get(&id).copied() {
            Some(i) => {
                if remote_at > sync_store::value_updated_at(&out[i]) {
                    out[i] = r.clone();
                }
            }
            None => {
                if sync_store::is_list_suppressed(tombs, id, &remote_at) {
                    continue;
                }
                index.insert(id, out.len());
                out.push(r.clone());
            }
        }
    }
    out
}

/// 文档里每个清单的 id → updatedAt（同键取最大）
fn list_versions(lists: &[Value]) -> BTreeMap<i64, String> {
    let mut versions: BTreeMap<i64, String> = BTreeMap::new();
    for list in lists {
        if let Some(id) = sync_store::value_id(list) {
            let at = sync_store::value_updated_at(list);
            let entry = versions.entry(id).or_default();
            if at > *entry {
                *entry = at;
            }
        }
    }
    versions
}

/// 清单墓碑集合（永不过期，契约 §13-10：不按保留期过滤）
fn list_tombstone_set(tombstones: &[ListTombstone]) -> BTreeSet<(i64, String)> {
    tombstones
        .iter()
        .map(|t| (t.entity_id, t.deleted_at.clone()))
        .collect()
}

/// 文档里每条待办 id → 归属（[`ListAssignment`]；同 id 出现多次取最新的）。畸形记录（`listId` 类型不对、
/// `updatedAt` 无法识别）不参与（契约 §13-11）
fn doc_assignments(todos: &[Value]) -> HashMap<i64, ListAssignment> {
    let mut out: HashMap<i64, ListAssignment> = HashMap::new();
    for todo in todos {
        let (Some(id), Some(assignment)) =
            (sync_store::value_id(todo), ListAssignment::from_value(todo))
        else {
            continue;
        };
        let newest = match out.remove(&id) {
            Some(seen) => seen.newest(assignment),
            None => assignment,
        };
        out.insert(id, newest);
    }
    out
}

/// 远端那一版的归属是否比上传文档里的旧（契约 §13-6：需要补传一次，修复文档）。
///
/// 合并时归属取所有可见版本里最新的那个、且不改记录的 `updatedAt`（§13-5），所以只比记录版本（[`record_versions`]）
/// 发现不了"本机的归属比远端新"：旧版本（≤ 3.0.x，不认识清单）上传的待办全都缺 `listId`；落后的副本带着陈旧的归属
/// 写了更新的记录版本（F1）；降级再升级回来的设备留下的旧归属（F3）。上传文档里的待办（本机合并后的版本，或本机看不懂、
/// 原样带回的远端版本）与远端同 id 的版本逐条比较归属，文档里的严格更新就上传一次。合并之后两端的归属一致，
/// 两台新设备之间不会因此来回上传；旧设备只在自己有变更时才上传，补回之后不会再触发
fn remote_assignments_stale(doc: &SyncData, remote: &SyncData) -> bool {
    let theirs = doc_assignments(&remote.todos);
    if theirs.is_empty() {
        return false;
    }
    doc_assignments(&doc.todos).iter().any(|(id, ours)| {
        theirs
            .get(id)
            .is_some_and(|theirs| ours.is_newer_than(theirs))
    })
}

/// 远端那一版的排序 / 提醒是否落后于上传文档（契约 `sync-protocol.md` §3.3.1「上传判定」）：它们与记录分开合并、不改
/// `updatedAt`，只比记录版本（[`record_versions`]）发现不了。远端同一 id 出现多次时每一份都比。
///
/// 读不出来的记录不比（没有可比的版本）：记录版本也不同时本来就会上传，相同时留给下一次有改动的上传一起换掉
fn remote_groups_stale(doc: &SyncData, remote: &SyncData) -> bool {
    let ours = sync_store::parse_remote_todos(&doc.todos);
    let todos: HashMap<i64, &Todo> = ours
        .iter()
        .filter_map(|rt| rt.todo.as_ref())
        .map(|t| (t.id, t))
        .collect();
    let subtasks: HashMap<i64, &SubTask> = ours
        .iter()
        .flat_map(|rt| &rt.subtasks)
        .filter_map(|rs| rs.subtask.as_ref())
        .map(|s| (s.id, s))
        .collect();
    sync_store::parse_remote_todos(&remote.todos)
        .iter()
        .any(|rt| {
            let todo_stale = rt.todo.as_ref().is_some_and(|theirs| {
                todos
                    .get(&theirs.id)
                    .is_some_and(|ours| sync_store::todo_groups_need_upload(ours, theirs))
            });
            todo_stale
                || rt
                    .subtasks
                    .iter()
                    .filter_map(|rs| rs.subtask.as_ref())
                    .any(|theirs| {
                        subtasks.get(&theirs.id).is_some_and(|ours| {
                            sync_store::subtask_groups_need_upload(ours, theirs)
                        })
                    })
        })
}

/// 文档里清单的版本。没有 `todoLists` 键的文档（还没有新版本写过）等价于"只有迁移种子状态的默认清单"——每个新版本
/// 写入方本来就有它（PC 迁移建、cloud 惰性补建，值相同），不为它多上传一次；本机新建 / 改名过清单时版本不同，照常上传
fn doc_list_versions(doc: &SyncData) -> BTreeMap<i64, String> {
    match doc.todo_lists.as_deref() {
        Some(lists) => list_versions(lists),
        None => BTreeMap::from([(DEFAULT_LIST_ID, DEFAULT_LIST_CREATED_AT.to_string())]),
    }
}

/// 上传文档与远端是否不等价：记录（待办 / 子任务 / 清单）版本、墓碑（保留期内）与清单墓碑（全部）、设置版本任一不同，
/// 或远端那一版待办的归属、排序、提醒比文档里的旧（见 [`remote_assignments_stale`]、[`remote_groups_stale`]），即需上传
pub(super) fn doc_differs(doc: &SyncData, remote: &SyncData, cutoff: &str) -> bool {
    record_versions(&doc.todos) != record_versions(&remote.todos)
        || tombstone_set(&doc.tombstones, cutoff) != tombstone_set(&remote.tombstones, cutoff)
        || doc.settings_updated_at != remote.settings_updated_at
        || doc_list_versions(doc) != doc_list_versions(remote)
        || list_tombstone_set(doc.list_tombstones.as_deref().unwrap_or(&[]))
            != list_tombstone_set(remote.list_tombstones.as_deref().unwrap_or(&[]))
        || remote_assignments_stale(doc, remote)
        || remote_groups_stale(doc, remote)
}

/// 生成上传文档（K2）。`images` 由调用方在上传图片后填写。
pub(super) fn build_sync_doc(
    local: &LocalState,
    remote: Option<&SyncData>,
    mode: DocMode,
    device_id: &str,
    cutoff: &str,
) -> SyncData {
    // 墓碑：本地 ∪ 远端，同键取较大时间，按保留期过滤
    let mut tombs: BTreeMap<(EntityKind, i64), String> = BTreeMap::new();
    let all_tombstones = local
        .records
        .tombstones
        .iter()
        .chain(remote.map(|r| r.tombstones.as_slice()).unwrap_or(&[]));
    for t in all_tombstones {
        let Some(kind) = EntityKind::parse(&t.entity_type) else {
            continue;
        };
        if t.deleted_at.as_str() < cutoff {
            continue;
        }
        let entry = tombs.entry((kind, t.entity_id)).or_default();
        if t.deleted_at > *entry {
            *entry = t.deleted_at.clone();
        }
    }
    let index: TombstoneIndex = tombs.iter().map(|(k, v)| (*k, v.clone())).collect();

    let local_values: Vec<Value> = local
        .records
        .todos
        .iter()
        .filter_map(sync_store::todo_to_value)
        .collect();
    let todos = match (mode, remote) {
        (DocMode::Merge, Some(r)) => merge_todo_values(local_values, &r.todos, &index),
        _ => local_values,
    };

    // 不保留会压制输出记录的墓碑（强制推送时本地版本必须胜出）
    let versions = record_versions(&todos);
    tombs.retain(|key, deleted_at| {
        versions
            .get(key)
            .is_none_or(|updated_at| deleted_at.as_str() < updated_at.as_str())
    });

    // 清单（契约 §1 / §4）：每次都写出全部未删除的清单（含默认清单）与全部清单墓碑（永不过期，契约 §13-10），
    // 其余规则同待办
    let mut list_tombs: BTreeMap<i64, String> = BTreeMap::new();
    let all_list_tombstones = local.records.list_tombstones.iter().chain(
        remote
            .and_then(|r| r.list_tombstones.as_deref())
            .unwrap_or(&[]),
    );
    for t in all_list_tombstones {
        if t.entity_id == DEFAULT_LIST_ID {
            continue;
        }
        let entry = list_tombs.entry(t.entity_id).or_default();
        if t.deleted_at > *entry {
            *entry = t.deleted_at.clone();
        }
    }
    let list_index: ListTombstoneIndex = list_tombs.iter().map(|(k, v)| (*k, v.clone())).collect();
    let local_lists: Vec<Value> = local
        .records
        .lists
        .iter()
        .filter_map(|l| serde_json::to_value(l).ok())
        .collect();
    let todo_lists = match (mode, remote) {
        (DocMode::Merge, Some(r)) => merge_list_values(
            local_lists,
            r.todo_lists.as_deref().unwrap_or(&[]),
            &list_index,
        ),
        _ => local_lists,
    };
    let output_lists = list_versions(&todo_lists);
    list_tombs.retain(|id, deleted_at| {
        output_lists
            .get(id)
            .is_none_or(|updated_at| deleted_at.as_str() < updated_at.as_str())
    });

    let local_settings_at = local.settings_version.clone().unwrap_or_else(now_local);
    let local_settings = serde_json::to_value(&local.settings).unwrap_or(Value::Null);
    let (settings, settings_updated_at) = match (mode, remote) {
        (DocMode::ForcePush, _) => {
            // 强制推送：让其它设备也采用本机设置
            let now = now_local();
            let at = if local_settings_at > now {
                local_settings_at
            } else {
                now
            };
            (local_settings, Some(at))
        }
        (DocMode::Merge, Some(r))
            if r.settings.is_object()
                && r.settings_updated_at
                    .as_deref()
                    .is_some_and(|remote_at| remote_at >= local_settings_at.as_str()) =>
        {
            // 远端设置不旧于本地：原样透传
            (r.settings.clone(), r.settings_updated_at.clone())
        }
        _ => (local_settings, Some(local_settings_at)),
    };

    SyncData {
        version: EXPORT_VERSION.to_string(),
        device_id: device_id.to_string(),
        updated_at: iso_now(),
        todos,
        settings,
        settings_updated_at,
        images: Vec::new(),
        tombstones: tombs
            .into_iter()
            .map(|((kind, id), deleted_at)| Tombstone {
                entity_type: kind.as_str().to_string(),
                entity_id: id,
                deleted_at,
            })
            .collect(),
        todo_lists: Some(todo_lists),
        list_tombstones: Some(
            list_tombs
                .into_iter()
                .map(|(entity_id, deleted_at)| ListTombstone {
                    entity_id,
                    deleted_at,
                })
                .collect(),
        ),
        extra: remote.map(|r| r.extra.clone()).unwrap_or_default(),
    }
}
