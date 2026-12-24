//! `/subtasks` CRUD（独立 PATCH/DELETE）+ 嵌于 `/todos/:id/subtasks` 的 POST。
//!
//! 写入（K6）：只接受 `title` / `content` / `completed` / `sortOrder`；`parentId` 只能等于
//! 当前父待办（改归属 → 400：PC 合并时以外层 todo 为准，改了也没用，旧版还会让 PC 的外键
//! 失败、整个合并回滚）；未知字段 / 类型错误 → 400。每个写操作一个事务。
//!
//! 排序有自己的版本（同步契约 §3.3.1）：实际只变了 `sortOrder` 时不刷新 `updatedAt`。

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use chrono_tz::Tz;
use rusqlite::Connection;
use serde_json::{json, Map, Value};

use super::error::{ApiError, ApiJson};
use super::ids::{insert_with_fresh_id, new_id};
use super::todos::ensure_todo_exists;
use super::AppState;
use crate::db::repo;
use crate::field_groups::FieldGroups;
use crate::model::{self, WriteMode};
use crate::time::{bump_updated_at, deletion_time, now_local_string};

const TOMBSTONE_SUBTASK: &str = "subtask";

/// todo 主键（i64 字符串）→ 数值。缓存里的主键都来自 i64 id，解析失败只可能是坏数据。
fn todo_id_num(id: &str) -> Result<i64, ApiError> {
    id.parse::<i64>()
        .map_err(|_| ApiError::internal("non-numeric todo id in cache", id))
}

// =============================================================================
// POST /todos/:id/subtasks
// =============================================================================

pub async fn create_subtask(
    State(state): State<AppState>,
    Path(raw_todo_ref): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let now = now_local_string(state.config.timezone);

    // 同一事务内解析父 todo ref（支持 C 短码）+ 校验 + 写 subtask + 标脏。
    let record = state
        .db
        .run_write(move |conn| -> Result<Map<String, Value>, ApiError> {
            let tx = conn.transaction()?;
            let parent_id = ensure_todo_exists(&tx, &raw_todo_ref)?;
            let parent_num = todo_id_num(&parent_id)?;
            let patch = model::validate_subtask_input(&body, WriteMode::Create, parent_num)
                .map_err(ApiError::validation)?;

            let mut record = Map::new();
            insert_with_fresh_id(new_id, |id| {
                record = model::new_subtask_record(id, parent_num, &patch, &now);
                repo::insert_subtask(
                    &tx,
                    &id.to_string(),
                    &parent_id,
                    &Value::Object(record.clone()).to_string(),
                    &now,
                )
            })?;
            repo::mark_dirty(&tx)?;
            tx.commit()?;
            Ok(record)
        })
        .await
        .map_err(|e| ApiError::internal("create_subtask task failed", e))??;
    state.sync.request_push();

    Ok((
        StatusCode::CREATED,
        Json(model::subtask_view(Value::Object(record))),
    ))
}

// =============================================================================
// PATCH /subtasks/:id
// =============================================================================

/// `PATCH /subtasks/:id` 的落库动作（调用方负责事务）：校验、应用补丁、刷新各版本、标脏，返回响应用的
/// 记录；没有这条子任务时 `None`。
pub(crate) fn patch_subtask_tx(
    conn: &Connection,
    id: &str,
    body: &Value,
    now: &str,
    tz: Tz,
) -> Result<Option<Value>, ApiError> {
    let Some(row) = repo::get_subtask(conn, id)? else {
        return Ok(None);
    };
    let parent_num = todo_id_num(&row.todo_id)?;
    let patch = model::validate_subtask_input(body, WriteMode::Update, parent_num)
        .map_err(ApiError::validation)?;

    let mut base = match serde_json::from_str::<Value>(&row.data_json) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let groups = FieldGroups::of(&base, false, &row.updated_at, tz);
    let normalized =
        model::normalize_stored_subtask(&mut base, tz, &row.id, &row.todo_id, &row.updated_at);
    let mut next = base.clone();
    crate::util::merge_json_shallow(&mut next, &patch);

    if normalized.semantic || next != base {
        let mut updated_at = row.updated_at;
        if normalized.semantic || model::changed_beyond_order_and_list(&base, &next) {
            // 新版本严格晚于旧版本（见 time::bump_updated_at）
            let previous = model::json_updated_at(&base).unwrap_or("");
            updated_at = bump_updated_at(now, &[&updated_at, previous], tz);
            next.insert("updatedAt".into(), json!(updated_at));
        }
        groups.restamp(&mut next, false, &updated_at, now, tz);
        repo::upsert_subtask(
            conn,
            &row.id,
            &row.todo_id,
            &Value::Object(next.clone()).to_string(),
            &updated_at,
        )?;
        repo::mark_dirty(conn)?;
    } else if normalized.format {
        repo::upsert_subtask(
            conn,
            &row.id,
            &row.todo_id,
            &Value::Object(next.clone()).to_string(),
            &row.updated_at,
        )?;
    }
    Ok(Some(model::subtask_view(Value::Object(next))))
}

pub async fn patch_subtask(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> Result<Json<Value>, ApiError> {
    let tz = state.config.timezone;
    let now = now_local_string(tz);
    let target_id = id.clone();

    let updated = state
        .db
        .run_write(move |conn| -> Result<Option<Value>, ApiError> {
            let tx = conn.transaction()?;
            let updated = patch_subtask_tx(&tx, &target_id, &body, &now, tz)?;
            tx.commit()?;
            Ok(updated)
        })
        .await
        .map_err(|e| ApiError::internal("patch_subtask task failed", e))??;

    match updated {
        Some(v) => {
            state.sync.request_push();
            Ok(Json(v))
        }
        None => Err(ApiError::not_found(format!("subtask {} not found", id))),
    }
}

// =============================================================================
// DELETE /subtasks/:id
// =============================================================================

pub async fn delete_subtask(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let tz = state.config.timezone;
    let now = now_local_string(tz);
    let target_id = id.clone();
    let removed = state
        .db
        .run_write(move |conn| -> rusqlite::Result<bool> {
            let tx = conn.transaction()?;
            let Some(row) = repo::get_subtask(&tx, &target_id)? else {
                return Ok(false);
            };
            let existed = repo::delete_subtask(&tx, &row.id)?;
            if existed {
                // 墓碑时间 = max(now, 记录的 updatedAt)（与 PC 一致，见 time::deletion_time）
                let json_ts = model::data_json_updated_at(&row.data_json);
                let deleted_at = deletion_time(
                    &now,
                    &[&row.updated_at, json_ts.as_deref().unwrap_or("")],
                    tz,
                );
                repo::add_tombstone(&tx, TOMBSTONE_SUBTASK, &row.id, &deleted_at)?;
                repo::mark_dirty(&tx)?;
            }
            tx.commit()?;
            Ok(existed)
        })
        .await
        .map_err(|e| ApiError::internal("delete_subtask task failed", e))??;
    if removed {
        state.sync.request_push();
    }
    if removed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!("subtask {} not found", id)))
    }
}
