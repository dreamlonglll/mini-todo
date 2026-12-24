//! 待办与子任务：CRUD、排序、图片保存、从文件导入子任务（原 `commands/todo.rs` 去掉 Tauri 外壳）。
//!
//! 所有函数都是阻塞的（数据库 / 文件），调用方放到后台线程执行。

use crate::db::paths::{self, is_safe_image_name};
use crate::db::sync_store;
use crate::db::time::{
    normalize_datetime, now_local, parse_local_datetime_with, DefaultTime, SQL_SET_LIST_UPDATED_AT,
    SQL_SET_SORT_UPDATED_AT,
};
use crate::db::{
    subtask_from_row, todo_from_row, CreateSubTaskRequest, CreateTodoRequest, Database, SubTask,
    Todo, UpdateSubTaskRequest, UpdateTodoRequest, DEFAULT_LIST_ID, SUBTASK_COLUMNS, TODO_COLUMNS,
};
use crate::ids;
use crate::lists::{self, LIST_NOT_FOUND};
use crate::reminder;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

/// 待办列表顺序：未完成在前，其次手动排序，最后新建的在前
const TODO_LIST_ORDER: &str = "completed ASC, sort_order ASC, created_at DESC";

/// 全部待办（含子任务），顺序：未完成在前，其次手动排序，最后新建的在前（`get_todos`）
pub fn list(db: &Database) -> Result<Vec<Todo>, String> {
    // 一次查待办、一次查子任务按 parent 分组（以前每条待办单独查一次子任务，N+1）
    db.with_connection(|conn| sync_store::load_todos_with_subtasks(conn, TODO_LIST_ORDER))
        .map_err(|e| e.to_string())
}

/// 仅查询已完成待办（不加载未完成待办与子任务正文），供「已完成」窗口按需拉取
pub fn list_completed(db: &Database) -> Result<Vec<Todo>, String> {
    db.with_connection(|conn| {
        let sql = format!(
            "SELECT {} FROM todos WHERE completed = 1 ORDER BY updated_at DESC, id DESC",
            TODO_COLUMNS
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([], todo_from_row)?;
        rows.collect::<rusqlite::Result<Vec<Todo>>>()
    })
    .map_err(|e| e.to_string())
}

/// 读取单条待办（含子任务）。编辑窗口只需要这一条，不必每次子任务操作后拉全库（`get_todo`）。
pub fn get(db: &Database, id: i64) -> Result<Todo, String> {
    db.with_connection(|conn| load_todo(conn, id))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "待办不存在".to_string())
}

/// 本地数据变更计数：todos / subtasks 任意增删改都会增大（v28 触发器维护）。
/// 主窗口轮询它，数值变了才全量刷新列表（`get_change_seq`）。
pub fn change_seq(db: &Database) -> Result<i64, String> {
    db.with_connection(sync_store::local_seq)
        .map_err(|e| e.to_string())
}

fn load_todo(conn: &Connection, id: i64) -> rusqlite::Result<Option<Todo>> {
    let Some(mut todo) = sync_store::load_todo_row(conn, id)? else {
        return Ok(None);
    };
    let subtask_sql = format!(
        "SELECT {} FROM subtasks WHERE parent_id = ?1 ORDER BY sort_order ASC, id ASC",
        SUBTASK_COLUMNS
    );
    let mut stmt = conn.prepare_cached(&subtask_sql)?;
    let rows = stmt.query_map([id], subtask_from_row)?;
    todo.subtasks = rows.collect::<rusqlite::Result<_>>()?;
    Ok(Some(todo))
}

fn load_subtask(conn: &Connection, id: i64) -> rusqlite::Result<SubTask> {
    sync_store::load_subtask_row(conn, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

/// K1：把界面 / 外部传来的时间统一成 `YYYY-MM-DD HH:MM:SS`。
/// 空串视为未填写；仅日期按字段补默认时刻；无法识别时报错而不是原样落库。
fn normalize_time_field(
    value: Option<&str>,
    default: DefaultTime,
    label: &str,
) -> Result<Option<String>, String> {
    match value.map(str::trim) {
        None | Some("") => Ok(None),
        Some(v) => normalize_datetime(v, default)
            .map(Some)
            .ok_or_else(|| format!("{}格式无法识别：{}", label, v)),
    }
}

/// 待办的三个时间字段（提醒 09:00、开始 00:00、截止 23:59 为仅日期时的默认时刻）
struct TodoTimes {
    notify_at: Option<String>,
    start_time: Option<String>,
    end_time: Option<String>,
}

impl TodoTimes {
    fn normalize(
        notify_at: Option<&str>,
        start_time: Option<&str>,
        end_time: Option<&str>,
    ) -> Result<Self, String> {
        Ok(Self {
            notify_at: normalize_time_field(notify_at, DefaultTime::Notify, "提醒时间")?,
            start_time: normalize_time_field(start_time, DefaultTime::StartOfDay, "开始时间")?,
            end_time: normalize_time_field(end_time, DefaultTime::EndOfDay, "截止时间")?,
        })
    }
}

/// 新建待办：三个时间字段规范化（仅日期时提醒 09:00 / 开始 00:00 / 截止 23:59），
/// 排在未完成待办的最后；`list_id` 缺省进默认清单，指定的清单不存在报"清单不存在"（`create_todo`）。
///
/// id 由 [`ids::new_id`] 生成（毫秒 × 1000 + 随机，与 cloud 同一算法），不用 SQLite 自增：两台设备在两次同步之间
/// 各建一条时自增 id 必然相同，同步按 id 做记录级 LWW，较旧的一条会被静默覆盖。撞上本机已有 id 时换一个重试
/// （[`ids::insert_with_fresh_id`]），绝不覆盖已有记录
pub fn create(db: &Database, data: &CreateTodoRequest) -> Result<Todo, String> {
    create_with_ids(db, data, ids::new_id)
}

/// [`create`] 本体；`next_id` 可替换，测试用来制造撞号
fn create_with_ids(
    db: &Database,
    data: &CreateTodoRequest,
    next_id: impl FnMut() -> i64,
) -> Result<Todo, String> {
    let times = TodoTimes::normalize(
        data.notify_at.as_deref(),
        data.start_time.as_deref(),
        data.end_time.as_deref(),
    )?;
    let list_id = data.list_id.unwrap_or(DEFAULT_LIST_ID);
    db.with_transaction(|tx| -> rusqlite::Result<Result<Todo, String>> {
        if !lists::is_valid_target(tx, list_id)? {
            return Ok(Err(LIST_NOT_FOUND.to_string()));
        }
        let max_order: i32 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) FROM todos WHERE completed = 0",
            [],
            |row| row.get(0),
        )?;
        // 新建总是显式设置清单：归属已知，版本取现在（契约 §13-2）；排序、提醒的版本 = created_at（契约 §3.3.1，
        // 同一条语句里的 'now' 是同一个值）
        let id = ids::insert_with_fresh_id(next_id, |id| {
            tx.execute(
                "INSERT INTO todos (id, title, description, color, quadrant, notify_at, notify_before, start_time, end_time, sort_order, list_id, list_updated_at, sort_updated_at, remind_updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, datetime('now', 'localtime'), datetime('now', 'localtime'), datetime('now', 'localtime'))",
                rusqlite::params![
                    id,
                    data.title,
                    data.description,
                    data.color,
                    data.quadrant,
                    times.notify_at,
                    data.notify_before.unwrap_or(0),
                    times.start_time,
                    times.end_time,
                    max_order + 1,
                    list_id,
                ],
            )
            .map(|_| ())
        })?;
        Ok(load_todo(tx, id)?.ok_or_else(|| "新建待办后读取失败".to_string()))
    })
    .map_err(|e| e.to_string())?
}

/// 只更新给出的字段（`clear_*` 标志清空；改提醒时间重置已通知，只改提前量时见 [`notify_before_rearms`]；
/// 开启重复提醒时提前量归零，关掉重复提醒时没给提前量也归零）（`update_todo`）。
///
/// 版本按**实际变化**刷新（[`sync_store::settle_todo_versions`]，契约 `sync-protocol.md` §3.3.1）：排序、提醒、清单归属
/// 各自真的变了才刷新各自的版本，除了排序与归属之外还有变化时 `updated_at` 严格递增；给出的值都与库里相同时什么都不写。
/// `list_id: None` 时归属与它的版本都不动（契约 §13-2）
pub fn update(db: &Database, id: i64, data: &UpdateTodoRequest) -> Result<Todo, String> {
    let times = TodoTimes::normalize(
        data.notify_at.as_deref(),
        data.start_time.as_deref(),
        data.end_time.as_deref(),
    )?;
    if is_empty_update(data, &times) {
        return Err("No fields to update".to_string());
    }
    db.with_transaction(|tx| -> rusqlite::Result<Result<Todo, String>> {
        if let Some(list_id) = data.list_id {
            if !lists::is_valid_target(tx, list_id)? {
                return Ok(Err(LIST_NOT_FOUND.to_string()));
            }
        }
        let Some(old) = sync_store::load_todo_row(tx, id)? else {
            return Ok(Err("待办不存在".to_string()));
        };
        let mut new = old.clone();
        apply_update(&mut new, data, times);
        sync_store::settle_todo_versions(&old, &mut new, &now_local());
        if new != old {
            sync_store::update_todo_row(tx, &new)?;
        }
        Ok(load_todo(tx, id)?.ok_or_else(|| "待办不存在".to_string()))
    })
    .map_err(|e| e.to_string())?
}

/// 请求里什么都没给（空的时间字符串视为没给）
fn is_empty_update(data: &UpdateTodoRequest, times: &TodoTimes) -> bool {
    let touches_times = data.clear_notify_at
        || data.clear_start_time
        || data.clear_end_time
        || times.notify_at.is_some()
        || times.start_time.is_some()
        || times.end_time.is_some();
    let touches_repeat = data.clear_repeat
        || data.repeat_enabled.is_some()
        || data.repeat_type.is_some()
        || data.repeat_interval.is_some()
        || data.repeat_weekdays.is_some()
        || data.repeat_month_day.is_some();
    !(touches_times
        || touches_repeat
        || data.title.is_some()
        || data.description.is_some()
        || data.color.is_some()
        || data.quadrant.is_some()
        || data.notify_before.is_some()
        || data.completed.is_some()
        || data.sort_order.is_some()
        || data.list_id.is_some())
}

/// 把请求给出的字段套到 `todo`（库里的旧值）上；版本由调用方定
fn apply_update(todo: &mut Todo, data: &UpdateTodoRequest, times: TodoTimes) {
    // 比的是改之前的提醒，要在下面改掉它们之前判断
    let rearms = notify_before_rearms(todo, data);

    if let Some(title) = &data.title {
        todo.title = title.clone();
    }
    if let Some(description) = &data.description {
        todo.description = Some(description.clone());
    }
    if let Some(color) = &data.color {
        todo.color = color.clone();
    }
    if let Some(quadrant) = data.quadrant {
        todo.quadrant = quadrant;
    }
    if data.clear_notify_at {
        // 明确清除通知时间
        todo.notify_at = None;
        todo.notified = false;
    } else if times.notify_at.is_some() {
        // 设置新通知时间时，重置已通知状态
        todo.notify_at = times.notify_at;
        todo.notified = false;
    } else if rearms {
        todo.notified = false;
    }
    if let Some(notify_before) = data.notify_before {
        todo.notify_before = notify_before;
    }
    if let Some(completed) = data.completed {
        todo.completed = completed;
    }
    if let Some(sort_order) = data.sort_order {
        todo.sort_order = sort_order;
    }
    if data.clear_start_time {
        todo.start_time = None;
    } else if times.start_time.is_some() {
        todo.start_time = times.start_time;
    }
    if data.clear_end_time {
        todo.end_time = None;
    } else if times.end_time.is_some() {
        todo.end_time = times.end_time;
    }
    // 重复提醒
    if data.clear_repeat {
        todo.repeat_enabled = false;
        todo.repeat_type = None;
        todo.repeat_interval = 1;
        todo.repeat_weekdays = None;
        todo.repeat_month_day = None;
        // 同时选了提前量时以请求为准（上面已写）
        if data.notify_before.is_none() {
            todo.notify_before = 0;
        }
    } else {
        if let Some(enabled) = data.repeat_enabled {
            todo.repeat_enabled = enabled;
            if enabled {
                todo.notify_before = 0;
            }
        }
        if let Some(repeat_type) = &data.repeat_type {
            todo.repeat_type = Some(repeat_type.clone());
        }
        if let Some(interval) = data.repeat_interval {
            todo.repeat_interval = interval;
        }
        if let Some(weekdays) = &data.repeat_weekdays {
            todo.repeat_weekdays = Some(weekdays.clone());
        }
        if let Some(month_day) = data.repeat_month_day {
            todo.repeat_month_day = Some(month_day);
        }
    }
    if let Some(list_id) = data.list_id {
        todo.list_id = Some(list_id);
    }
}

/// 没动提醒时间、只改了提前量时，这次更新是否要把 `notified` 复位（已经提前提醒过的，到新的时刻再提醒一次）：
/// 提前量与库里的（`old`）不同、更新后不是重复提醒、提醒时间合法，且新的触发时刻还没到。
///
/// 必须比较旧值：请求里可能带着没改过的提前量，不比较的话改个标题就会重新提醒。新的触发时刻已经过去时不复位，
/// 否则一保存就立刻弹。cloud 的 `PATCH /todos/:id` 是同一条规则，改这里两边一起改
fn notify_before_rearms(old: &Todo, data: &UpdateTodoRequest) -> bool {
    let Some(notify_before) = data.notify_before else {
        return false;
    };
    let repeating = !data.clear_repeat && data.repeat_enabled.unwrap_or(old.repeat_enabled);
    if repeating || notify_before == old.notify_before {
        return false;
    }
    old.notify_at
        .as_deref()
        .and_then(|at| parse_local_datetime_with(at, DefaultTime::Notify))
        .and_then(|at| reminder::fire_time_of(at, notify_before))
        .is_some_and(|fire_at| fire_at > chrono::Local::now().naive_local())
}

/// 把待办移到另一个清单（右键「移动到」）：只改 `list_id` 与它自己的版本 `list_updated_at`（严格递增，契约 §13-2），
/// 归属随同步按这个版本传播。不刷新 `updated_at`——其它字段没动过，刷新了会拿本机的旧内容盖掉别处刚改好的。
/// 存储的已经是这个清单时什么都不改。归属未知（契约 §12）时显式移动总会写成已知——目标是默认清单也一样。
/// 目标清单不存在报"清单不存在"，待办不存在报"待办不存在"
pub fn move_to_list(db: &Database, id: i64, list_id: i64) -> Result<Todo, String> {
    db.with_connection(|conn| -> rusqlite::Result<Result<Todo, String>> {
        if !lists::is_valid_target(conn, list_id)? {
            return Ok(Err(LIST_NOT_FOUND.to_string()));
        }
        conn.execute(
            &format!(
                "UPDATE todos SET list_id = ?1, {SQL_SET_LIST_UPDATED_AT}
                 WHERE id = ?2 AND list_id IS NOT ?1"
            ),
            rusqlite::params![list_id, id],
        )?;
        Ok(load_todo(conn, id)?.ok_or_else(|| "待办不存在".to_string()))
    })
    .map_err(|e| e.to_string())?
}

/// 删除待办及其全部子任务，并为它们写墓碑（同步时删除才能传播，不会被另一端复活）（`delete_todo`）
pub fn delete(db: &Database, id: i64) -> Result<(), String> {
    let now = now_local();
    db.with_transaction(|tx| sync_store::delete_todo_with_tombstones(tx, id, &now).map(|_| ()))
        .map_err(|e: rusqlite::Error| e.to_string())
}

/// 按传入顺序重排待办：数组下标即 sort_order（`reorder_todos`）
pub fn reorder(db: &Database, ids: &[i64]) -> Result<(), String> {
    db.with_transaction(|tx| apply_order(tx, OrderTable::Todos, ids).map(|_| ()))
        .map_err(|e: rusqlite::Error| e.to_string())
}

/// 按传入顺序重排子任务
///
/// 与 [`reorder`] 同构：数组下标即 sort_order，查询侧统一 `ORDER BY sort_order ASC`（`reorder_subtasks`）。
pub fn reorder_subtasks(db: &Database, ids: &[i64]) -> Result<(), String> {
    db.with_transaction(|tx| apply_order(tx, OrderTable::Subtasks, ids).map(|_| ()))
        .map_err(|e: rusqlite::Error| e.to_string())
}

#[derive(Clone, Copy)]
enum OrderTable {
    Todos,
    Subtasks,
}

/// 把 `ids` 的下标写成 sort_order，只更新 sort_order 真正变化的行，返回更新的行数。
///
/// 只刷新这些行的排序版本 `sort_updated_at`（严格递增，排序按它随同步传播），不刷新 `updated_at`：拖一条会改动一串
/// 待办的位置，都刷成"现在"的话，本机还没同步的旧标题、旧描述会盖掉别的设备 / AI 刚对它们做的修改。
/// 调用方提供事务。
fn apply_order(conn: &Connection, table: OrderTable, ids: &[i64]) -> rusqlite::Result<usize> {
    let table_name = match table {
        OrderTable::Todos => "todos",
        OrderTable::Subtasks => "subtasks",
    };
    let sql = format!(
        "UPDATE {table_name} SET sort_order = ?1, {SQL_SET_SORT_UPDATED_AT}
         WHERE id = ?2 AND sort_order IS NOT ?1"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut changed = 0;
    for (index, id) in ids.iter().enumerate() {
        changed += stmt.execute(rusqlite::params![index as i64, id])?;
    }
    Ok(changed)
}

// 子任务操作

/// 新建子任务，排在该待办子任务的最后（`create_subtask`）。id 规则同 [`create`]（[`ids::new_id`]，撞号换 id 重试）
pub fn create_subtask(db: &Database, data: &CreateSubTaskRequest) -> Result<SubTask, String> {
    create_subtask_with_ids(db, data, ids::new_id)
}

/// [`create_subtask`] 本体；`next_id` 可替换，测试用来制造撞号
fn create_subtask_with_ids(
    db: &Database,
    data: &CreateSubTaskRequest,
    next_id: impl FnMut() -> i64,
) -> Result<SubTask, String> {
    db.with_transaction(|tx| -> rusqlite::Result<SubTask> {
        let max_order: i32 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) FROM subtasks WHERE parent_id = ?1",
            [data.parent_id],
            |row| row.get(0),
        )?;
        let id = insert_subtask_row(
            tx,
            next_id,
            data.parent_id,
            &data.title,
            data.content.as_deref(),
            max_order + 1,
        )?;
        load_subtask(tx, id)
    })
    .map_err(|e| e.to_string())
}

/// 插入一条新子任务：id 由 `next_id` 生成，撞主键换 id 重试（[`ids::insert_with_fresh_id`]），返回最终的 id
fn insert_subtask_row(
    conn: &Connection,
    next_id: impl FnMut() -> i64,
    parent_id: i64,
    title: &str,
    content: Option<&str>,
    sort_order: i32,
) -> rusqlite::Result<i64> {
    ids::insert_with_fresh_id(next_id, |id| {
        conn.execute(
            "INSERT INTO subtasks (id, parent_id, title, content, sort_order, sort_updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, datetime('now', 'localtime'))",
            rusqlite::params![id, parent_id, title, content, sort_order],
        )
        .map(|_| ())
    })
}

/// 只更新给出的字段（`update_subtask`）；版本按实际变化刷新，规则同 [`update`]（只变了排序时不动 `updated_at`）
pub fn update_subtask(
    db: &Database,
    id: i64,
    data: &UpdateSubTaskRequest,
) -> Result<SubTask, String> {
    if data.title.is_none()
        && data.content.is_none()
        && data.completed.is_none()
        && data.sort_order.is_none()
    {
        return Err("No fields to update".to_string());
    }
    db.with_transaction(|tx| -> rusqlite::Result<SubTask> {
        let old = load_subtask(tx, id)?;
        let mut new = old.clone();
        if let Some(title) = &data.title {
            new.title = title.clone();
        }
        if let Some(content) = &data.content {
            new.content = Some(content.clone());
        }
        if let Some(completed) = data.completed {
            new.completed = completed;
        }
        if let Some(sort_order) = data.sort_order {
            new.sort_order = sort_order;
        }
        sync_store::settle_subtask_versions(&old, &mut new, &now_local());
        if new != old {
            sync_store::update_subtask_row(tx, &new)?;
        }
        Ok(new)
    })
    .map_err(subtask_error)
}

/// 读取单个子任务（`get_subtask`）
pub fn get_subtask(db: &Database, id: i64) -> Result<SubTask, String> {
    db.with_connection(|conn| load_subtask(conn, id))
        .map_err(subtask_error)
}

/// 窗口开着时子任务可能被同步或别的窗口删掉：这时的提示要让用户看得懂
fn subtask_error(e: rusqlite::Error) -> String {
    match e {
        rusqlite::Error::QueryReturnedNoRows => "子任务不存在".to_string(),
        other => other.to_string(),
    }
}

/// 删除子任务并写墓碑（`delete_subtask`）
pub fn delete_subtask(db: &Database, id: i64) -> Result<(), String> {
    let now = now_local();
    db.with_transaction(|tx| sync_store::delete_subtask_with_tombstone(tx, id, &now).map(|_| ()))
        .map_err(|e: rusqlite::Error| e.to_string())
}

// ============================================================================
// 图片
// ============================================================================

/// 单张图片上限（K5）
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// 图片目录（不存在则创建）的绝对路径（`get_images_dir`）
pub fn images_dir() -> Result<PathBuf, String> {
    let dir = paths::images_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// 保存编辑器里粘贴 / 拖入的图片（K7，原 `save_subtask_image`）。
///
/// `ext` 必须在白名单内（png / jpg / jpeg / webp / gif / bmp，大小写不敏感、可带前导点），
/// 单张不超过 20MB、不能为空。文件名由这里生成 `<毫秒>_<6 位随机>.<ext>` 并经 K5 安全文件名校验
/// （调用方给不了文件名，不会写到图片目录之外）；先写临时文件再改名。返回图片的绝对路径。
pub fn save_image(bytes: &[u8], ext: &str) -> Result<PathBuf, String> {
    save_image_in(&paths::images_dir(), bytes, ext, MAX_IMAGE_BYTES)
}

fn save_image_in(dir: &Path, bytes: &[u8], ext: &str, max_bytes: usize) -> Result<PathBuf, String> {
    let ext = image_extension(Some(ext))?;
    check_image_size(bytes.len(), max_bytes)?;
    store_image(dir, ext, bytes)
}

/// 校验并规范化 `x-image-ext`：大小写不敏感、允许带前导点，返回小写扩展名
fn image_extension(header: Option<&str>) -> Result<&'static str, String> {
    let raw = header.map(str::trim).unwrap_or("");
    mini_todo_protocol::image_name::normalize_image_ext(raw).ok_or_else(|| {
        format!(
            "不支持的图片格式：{:?}（支持 png / jpg / jpeg / webp / gif / bmp）",
            raw
        )
    })
}

fn check_image_size(len: usize, max_bytes: usize) -> Result<(), String> {
    if len == 0 {
        Err("图片内容为空".to_string())
    } else if len > max_bytes {
        Err(format!("图片超过 {}MB，未保存", max_bytes / 1024 / 1024))
    } else {
        Ok(())
    }
}

/// 6 位小写字母 / 数字的随机串（只求不撞名，不用于安全场景）
fn random_suffix() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

    let mut n = crate::ids::random_u64();
    (0..6)
        .map(|_| {
            let c = ALPHABET[(n % ALPHABET.len() as u64) as usize] as char;
            n /= ALPHABET.len() as u64;
            c
        })
        .collect()
}

fn generate_image_name(ext: &str) -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    format!("{}_{}.{}", millis, random_suffix(), ext)
}

/// 把图片写进 `dir`：先写同目录下以 `.` 开头的临时文件（不满足安全图片名，同步不会把半截文件
/// 当成图片上传），再改名为生成的文件名；撞名时换一个随机名重试。
fn store_image(dir: &Path, ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建图片目录失败: {}", e))?;
    for _ in 0..8 {
        let name = generate_image_name(ext);
        if !is_safe_image_name(&name) {
            return Err(format!("生成的图片文件名不合法: {}", name));
        }
        let target = dir.join(&name);
        if target.exists() {
            continue;
        }
        let temp = dir.join(format!(".{}.part", name));
        std::fs::write(&temp, bytes).map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            format!("写入图片失败: {}", e)
        })?;
        std::fs::rename(&temp, &target).map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            format!("写入图片失败: {}", e)
        })?;
        return Ok(target);
    }
    Err("生成图片文件名失败，请重试".to_string())
}

/// 清理未引用本地图片的结果统计
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageCleanupReport {
    /// 删除的孤儿图片数量
    pub removed_count: usize,
    /// 释放的磁盘字节数
    pub freed_bytes: u64,
    /// 扫描的合法图片总数
    pub scanned_count: usize,
    /// 未被引用但因在安全宽限期内而跳过的文件数
    pub skipped_recent: usize,
}

/// 从 Markdown 文本中抽取所有本地图片引用文件名（兼容 `minitodo-image://<name>` 与旧版
/// `http(s)://asset.localhost/.../images/<name>` / `asset://localhost/.../images/<name>`）
pub fn collect_referenced_image_names(markdown: &str, out: &mut std::collections::HashSet<String>) {
    let bytes = markdown.as_bytes();
    let is_name_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"minitodo-image://") {
            let start = i + "minitodo-image://".len();
            let mut end = start;
            while end < bytes.len() && end - start < 128 && is_name_char(bytes[end]) {
                end += 1;
            }
            if end > start {
                let name = &markdown[start..end];
                if is_safe_image_name(name) {
                    out.insert(name.to_string());
                }
            }
            i = end.max(start);
            continue;
        }
        // 兼容旧版 asset URL（.../images/<name> 或 ...%5Cimages%5C<name> / ...%2Fimages%2F<name>）
        let asset_len = if rest.starts_with(b"http://asset.localhost/") {
            Some("http://asset.localhost/".len())
        } else if rest.starts_with(b"https://asset.localhost/") {
            Some("https://asset.localhost/".len())
        } else if rest.starts_with(b"asset://localhost/") {
            Some("asset://localhost/".len())
        } else {
            None
        };
        if let Some(prefix_len) = asset_len {
            let url_start = i + prefix_len;
            let mut url_end = url_start;
            while url_end < bytes.len()
                && !bytes[url_end].is_ascii_whitespace()
                && !matches!(bytes[url_end], b')' | b'"' | b'\'' | b'>' | b'<')
            {
                url_end += 1;
            }
            let raw = &markdown[url_start..url_end];
            let decoded = urlencoding::decode(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
            let normalized = decoded.replace('\\', "/");
            if let Some((_, tail)) = normalized.rsplit_once("/images/") {
                let name = tail.split(['?', '#']).next().unwrap_or("");
                if is_safe_image_name(name) {
                    out.insert(name.to_string());
                }
            }
            i = url_end.max(i + 1);
            continue;
        }
        i += 1;
    }
}

/// 清理本地 `images/` 目录中不再被任何待办或子任务引用的孤儿图片。
///
/// `min_age_secs` 为安全宽限期（例如 3600 秒 = 1 小时；传 0 表示立即清理）：刚粘贴尚未保存草稿
/// 的图片会被跳过，避免误删正在编辑中的图片。
pub fn cleanup_unused_images(
    db: &Database,
    min_age_secs: u64,
) -> Result<ImageCleanupReport, String> {
    cleanup_unused_images_in(db, &paths::images_dir(), min_age_secs)
}

/// 所有待办描述与子任务内容里引用的本机图片文件名（[`collect_referenced_image_names`] 的口径）。
///
/// 「清理未引用图片」与 WebDAV 同步下载图片共用这一个判断：清理删掉的，同步不会再下载回来；
/// 同步不下载的，清理本来也会删掉。两边口径必须一致，改这里两边一起生效。
pub fn referenced_image_names(db: &Database) -> Result<std::collections::HashSet<String>, String> {
    db.with_connection(
        |conn| -> rusqlite::Result<std::collections::HashSet<String>> {
            let mut set = std::collections::HashSet::new();
            let mut t_stmt =
                conn.prepare("SELECT description FROM todos WHERE description IS NOT NULL")?;
            let t_rows = t_stmt.query_map([], |r| r.get::<_, String>(0))?;
            for text in t_rows.flatten() {
                collect_referenced_image_names(&text, &mut set);
            }
            let mut s_stmt =
                conn.prepare("SELECT content FROM subtasks WHERE content IS NOT NULL")?;
            let s_rows = s_stmt.query_map([], |r| r.get::<_, String>(0))?;
            for text in s_rows.flatten() {
                collect_referenced_image_names(&text, &mut set);
            }
            Ok(set)
        },
    )
    .map_err(|e| format!("扫描图片引用失败: {}", e))
}

pub fn cleanup_unused_images_in(
    db: &Database,
    dir: &Path,
    min_age_secs: u64,
) -> Result<ImageCleanupReport, String> {
    let referenced = referenced_image_names(db)?;

    let mut report = ImageCleanupReport::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(e) => return Err(format!("读取图片目录失败: {}", e)),
    };
    let now = std::time::SystemTime::now();
    let min_age = std::time::Duration::from_secs(min_age_secs);

    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_safe_image_name(&name) {
            continue;
        }
        let ext = Path::new(&name).extension().and_then(|e| e.to_str());
        if image_extension(ext).is_err() {
            continue;
        }
        report.scanned_count += 1;
        if referenced.contains(&name) {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if min_age_secs > 0 {
            let age = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .unwrap_or_default();
            if age < min_age {
                report.skipped_recent += 1;
                continue;
            }
        }
        let len = meta.len();
        if std::fs::remove_file(entry.path()).is_ok() {
            report.removed_count += 1;
            report.freed_bytes += len;
        }
    }
    Ok(report)
}

// ============================================================================
// 从文件导入子任务
// ============================================================================

/// 可导入的文本扩展名
#[cfg(feature = "export")]
const IMPORT_EXTENSIONS: [&str; 2] = ["md", "txt"];
/// 文件夹递归深度上限（所选文件夹本身为第 0 层）
#[cfg(feature = "export")]
const MAX_IMPORT_DEPTH: usize = 5;
/// 一次最多导入的文件数：误选了用户主目录这类大目录时及早报错，而不是建出成千上万条子任务
#[cfg(feature = "export")]
const MAX_IMPORT_FILES: usize = 1000;
/// 单个文件上限：子任务内容要进编辑器渲染，超大文本会卡死界面
#[cfg(feature = "export")]
const MAX_IMPORT_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// 从 .md / .txt 文件（或文件夹，递归）导入子任务。
///
/// 读文件在数据库锁之外进行；任一文件读不出来（权限、编码不是 UTF-8 / 带 BOM 的 UTF-16 / GBK、
/// 过大）就整体报错并列出文件名，一条都不导入——以前会静默建出内容为空的子任务。
/// 全部读取成功后在一个事务里插入（`import_subtasks_from_paths`）。父待办不存在时报"待办不存在"。
#[cfg(feature = "export")]
pub fn import_subtasks_from_paths(
    db: &Database,
    parent_id: i64,
    paths: &[String],
) -> Result<Vec<SubTask>, String> {
    let files = collect_import_files(paths)?;
    let items = read_import_files(&files)?;
    // 同一个事务里连续插入：这一批的 id 严格递增、互不相同（同一毫秒里随机后缀会重复）
    db.with_transaction(|tx| {
        insert_imported_subtasks(tx, parent_id, &items, ids::batch_id_generator())
    })
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => "待办不存在".to_string(),
        e => e.to_string(),
    })
}

#[cfg(feature = "export")]
fn has_import_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| IMPORT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// 展开用户选择的路径：文件直接收（符号链接跟随——是用户亲手选的），
/// 文件夹递归收集，递归时跳过符号链接（防环）且不超过 [`MAX_IMPORT_DEPTH`] 层。
#[cfg(feature = "export")]
fn collect_import_files(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for p in paths {
        let path = Path::new(p);
        if path.is_dir() {
            collect_dir(path, 0, &mut files)?;
        } else if path.is_file() && has_import_extension(path) {
            files.push(path.to_path_buf());
        }
        if files.len() > MAX_IMPORT_FILES {
            return Err(too_many_files());
        }
    }
    if files.is_empty() {
        return Err("未找到 .md 或 .txt 文件".to_string());
    }
    files.sort();
    files.dedup();
    Ok(files)
}

#[cfg(feature = "export")]
fn too_many_files() -> String {
    format!(
        "文件过多（超过 {} 个），请选择更小的文件夹",
        MAX_IMPORT_FILES
    )
}

#[cfg(feature = "export")]
fn collect_dir(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            log::warn!("[import] 无法读取文件夹 {}: {}", dir.display(), e);
            return Ok(());
        }
    };
    for entry in entries.flatten() {
        // DirEntry::file_type 不跟随符号链接
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if depth < MAX_IMPORT_DEPTH {
                collect_dir(&path, depth + 1, out)?;
            }
        } else if file_type.is_file() && has_import_extension(&path) {
            out.push(path);
            if out.len() > MAX_IMPORT_FILES {
                return Err(too_many_files());
            }
        }
    }
    Ok(())
}

/// 按 UTF-8 → 带 BOM 的 UTF-8 / UTF-16LE / UTF-16BE → GBK 的顺序解码，都不合法返回 `None`
#[cfg(feature = "export")]
fn decode_text(bytes: &[u8]) -> Option<String> {
    if let Some((encoding, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding
            .decode_without_bom_handling_and_without_replacement(&bytes[bom_len..])
            .map(|text| text.into_owned());
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_string());
    }
    encoding_rs::GBK
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|text| text.into_owned())
}

/// 读取全部文件为 (标题, 内容)；有读不出来的文件时返回列出文件名的错误
#[cfg(feature = "export")]
fn read_import_files(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut items = Vec::with_capacity(files.len());
    let mut failures: Vec<String> = Vec::new();
    for file in files {
        let display_name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| file.display().to_string());
        let title = file
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let content = match std::fs::metadata(file) {
            Ok(meta) if meta.len() > MAX_IMPORT_FILE_BYTES => {
                Err(format!("超过 {}MB", MAX_IMPORT_FILE_BYTES / 1024 / 1024))
            }
            Ok(_) => std::fs::read(file)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    decode_text(&bytes).ok_or_else(|| "不是 UTF-8 / UTF-16 / GBK 文本".to_string())
                }),
            Err(e) => Err(e.to_string()),
        };
        match content {
            Ok(content) => items.push((title, content)),
            Err(reason) => failures.push(format!("{}（{}）", display_name, reason)),
        }
    }
    if failures.is_empty() {
        return Ok(items);
    }
    const SHOWN: usize = 10;
    let mut message = format!(
        "以下 {} 个文件无法读取，已取消导入：{}",
        failures.len(),
        failures
            .iter()
            .take(SHOWN)
            .cloned()
            .collect::<Vec<_>>()
            .join("、")
    );
    if failures.len() > SHOWN {
        message.push_str(" 等");
    }
    Err(message)
}

/// 在调用方的事务里把 `items` 依次插到 `parent_id` 的子任务最后；id 取自 `next_id`（正式路径是
/// [`ids::batch_id_generator`]），撞上已有记录换 id 重试
#[cfg(feature = "export")]
fn insert_imported_subtasks(
    conn: &Connection,
    parent_id: i64,
    items: &[(String, String)],
    mut next_id: impl FnMut() -> i64,
) -> rusqlite::Result<Vec<SubTask>> {
    let mut max_order: i32 = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM todos WHERE id = ?1),
                (SELECT COALESCE(MAX(sort_order), -1) FROM subtasks WHERE parent_id = ?1)",
        [parent_id],
        |row| {
            if row.get::<_, i64>(0)? == 0 {
                Err(rusqlite::Error::QueryReturnedNoRows)
            } else {
                row.get(1)
            }
        },
    )?;
    let mut created = Vec::with_capacity(items.len());
    for (title, content) in items {
        max_order += 1;
        let id = insert_subtask_row(
            conn,
            &mut next_id,
            parent_id,
            title,
            Some(content),
            max_order,
        )?;
        created.push(load_subtask(conn, id)?);
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::time::format_canonical;

    fn db() -> Database {
        Database::new_in_memory().expect("内存库")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "mini-todo-todo-test-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn create_request(title: &str) -> CreateTodoRequest {
        CreateTodoRequest {
            title: title.to_string(),
            description: None,
            color: "#EF4444".to_string(),
            quadrant: 1,
            notify_at: None,
            notify_before: None,
            start_time: None,
            end_time: None,
            list_id: None,
        }
    }

    fn update_request() -> UpdateTodoRequest {
        serde_json::from_value(serde_json::json!({})).unwrap()
    }

    // ---- id（ids::new_id：毫秒 × 1000 + 随机，与 cloud 同一算法）----

    fn millis_now() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    fn row_count(db: &Database, table: &str) -> i64 {
        db.with_connection(|c| {
            c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        })
        .unwrap()
    }

    fn subtask_request(parent_id: i64, title: &str) -> CreateSubTaskRequest {
        CreateSubTaskRequest {
            parent_id,
            title: title.to_string(),
            content: None,
        }
    }

    /// 新建待办 / 子任务的 id 来自 `ids::new_id`：落在新建那一刻的号段里、不超过 JS 安全整数，
    /// 不再是 SQLite 自增的 1、2、3（两台设备离线各建一条会撞号，同步时较旧的一条被覆盖）
    #[test]
    fn new_todos_and_subtasks_get_time_based_ids() {
        let db = db();
        let before = millis_now();
        let todo = create(&db, &create_request("a")).unwrap();
        let sub = create_subtask(&db, &subtask_request(todo.id, "s")).unwrap();
        let after = millis_now();
        for id in [todo.id, sub.id] {
            assert!((before * 1000..=after * 1000 + 999).contains(&id), "{id}");
            assert!(id <= ids::MAX_SAFE_ID, "{id}");
        }
        assert_eq!(sub.parent_id, todo.id);
        assert_eq!(get(&db, todo.id).unwrap().subtasks, vec![sub]);
    }

    /// 生成的 id 撞上本机已有记录（例如同步来的）：换一个 id 重试，已有记录原样保留；
    /// 换号失败的那几次插入不留痕（不多建、不多算本地变更）。一直撞号就报错、什么都不建
    #[test]
    fn conflicting_ids_are_regenerated_without_overwriting_existing_records() {
        let db = db();
        db.with_connection(|c| {
            c.execute_batch(
                "INSERT INTO todos (id, title, sort_order, updated_at) VALUES
                 (100, '同步来的', 0, '2026-01-01 00:00:00');
                 INSERT INTO subtasks (id, parent_id, title, sort_order, updated_at) VALUES
                 (200, 100, '同步来的子任务', 0, '2026-01-01 00:00:00');",
            )
        })
        .unwrap();
        let base = seq(&db);

        let mut candidates = [100, 100, 101].into_iter();
        let todo = create_with_ids(&db, &create_request("新建"), || {
            candidates.next().unwrap()
        })
        .unwrap();
        assert_eq!((todo.id, todo.title.as_str()), (101, "新建"));
        assert_eq!(seq(&db), base + 1, "失败的插入连同触发器一起回滚");

        let mut candidates = [200, 201].into_iter();
        let sub = create_subtask_with_ids(&db, &subtask_request(101, "新子任务"), || {
            candidates.next().unwrap()
        })
        .unwrap();
        assert_eq!((sub.id, sub.parent_id), (201, 101));

        let existing = get(&db, 100).unwrap();
        assert_eq!(existing.title, "同步来的");
        assert_eq!(existing.updated_at, "2026-01-01 00:00:00");
        let subs: Vec<(i64, &str)> = existing
            .subtasks
            .iter()
            .map(|s| (s.id, s.title.as_str()))
            .collect();
        assert_eq!(subs, vec![(200, "同步来的子任务")]);

        // 次次撞号：报错，不建、不覆盖
        assert!(create_with_ids(&db, &create_request("x"), || 100).is_err());
        assert!(create_subtask_with_ids(&db, &subtask_request(100, "x"), || 200).is_err());
        assert_eq!(
            (row_count(&db, "todos"), row_count(&db, "subtasks")),
            (2, 2)
        );
        assert_eq!(get(&db, 100).unwrap().title, "同步来的");
    }

    /// 批量导入在一个事务里连续建很多条：id 互不相同、严格递增、都在时间型号段里；
    /// 时钟停住、后缀总是相同（最坏的同一毫秒）时这一批也不互撞，撞上的已有子任务原样保留
    #[cfg(feature = "export")]
    #[test]
    fn imported_subtasks_get_distinct_ids_within_one_transaction() {
        let db = db();
        let parent = create(&db, &create_request("p")).unwrap();
        let dir = temp_dir("import-ids");
        for i in 0..300 {
            std::fs::write(dir.join(format!("{i:03}.md")), "x").unwrap();
        }
        let before = millis_now();
        let created =
            import_subtasks_from_paths(&db, parent.id, &[dir.to_string_lossy().into_owned()])
                .unwrap();
        let got: Vec<i64> = created.iter().map(|s| s.id).collect();
        assert_eq!(got.len(), 300);
        assert!(got.windows(2).all(|w| w[1] > w[0]), "{got:?}");
        assert!(got[0] >= before * 1000, "{}", got[0]);
        assert!(*got.last().unwrap() <= ids::MAX_SAFE_ID);
        let _ = std::fs::remove_dir_all(&dir);

        db.with_connection(|c| {
            c.execute(
                "INSERT INTO subtasks (id, parent_id, title, sort_order) VALUES (500, ?1, '已有', 999)",
                [parent.id],
            )
        })
        .unwrap();
        let items: Vec<(String, String)> =
            (0..50).map(|i| (format!("f{i}"), String::new())).collect();
        let more = db
            .with_transaction(|tx| {
                insert_imported_subtasks(tx, parent.id, &items, ids::batch_ids_from(|| 500))
            })
            .unwrap();
        let got: Vec<i64> = more.iter().map(|s| s.id).collect();
        assert_eq!(got, (501..=550).collect::<Vec<_>>());
        assert_eq!(get_subtask(&db, 500).unwrap().title, "已有");
        assert_eq!(row_count(&db, "subtasks"), 300 + 1 + 50);
    }

    // ---- 清单（v31）----

    /// 新建总是写具体的清单（契约 §12-6 / 7）：不指定时是默认清单 1，不是"未知"
    #[test]
    fn new_todos_go_to_the_default_list_unless_another_list_is_given() {
        let db = db();
        assert_eq!(
            create(&db, &create_request("a")).unwrap().list_id,
            Some(DEFAULT_LIST_ID)
        );
        let work = lists::create(&db, "工作").unwrap();
        let mut req = create_request("b");
        req.list_id = Some(work.id);
        let todo = create(&db, &req).unwrap();
        assert_eq!(todo.list_id, Some(work.id));
        assert_eq!(get(&db, todo.id).unwrap().list_id, Some(work.id));

        req.list_id = Some(12345);
        assert_eq!(create(&db, &req).unwrap_err(), "清单不存在");
        let count: i64 = db
            .with_connection(|c| c.query_row("SELECT COUNT(*) FROM todos", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(count, 2, "目标清单不存在时不建待办");
    }

    #[test]
    fn moving_a_todo_between_lists_only_changes_its_assignment() {
        let db = db();
        let work = lists::create(&db, "工作").unwrap();
        let todo = create(&db, &create_request("a")).unwrap();
        db.with_connection(|c| {
            c.execute(
                "UPDATE todos SET updated_at = '2026-01-01 00:00:00' WHERE id = ?1",
                [todo.id],
            )
        })
        .unwrap();

        let moved = move_to_list(&db, todo.id, work.id).unwrap();
        assert_eq!(moved.list_id, Some(work.id));
        assert!(moved.list_updated_at > todo.list_updated_at);
        assert_eq!(
            moved,
            Todo {
                list_id: moved.list_id,
                list_updated_at: moved.list_updated_at.clone(),
                updated_at: "2026-01-01 00:00:00".to_string(),
                ..todo.clone()
            },
            "记录版本、排序与提醒的版本都不动"
        );

        // 已在目标清单：什么都不改
        let base = seq(&db);
        assert_eq!(move_to_list(&db, todo.id, work.id).unwrap(), moved);
        assert_eq!(seq(&db), base);

        assert_eq!(move_to_list(&db, todo.id, 999).unwrap_err(), "清单不存在");
        assert_eq!(move_to_list(&db, 999, work.id).unwrap_err(), "待办不存在");

        // 编辑表单的「清单」下拉走 update
        let mut upd = update_request();
        upd.list_id = Some(DEFAULT_LIST_ID);
        assert_eq!(
            update(&db, todo.id, &upd).unwrap().list_id,
            Some(DEFAULT_LIST_ID)
        );
        upd.list_id = Some(999);
        upd.title = Some("不该写进去".to_string());
        assert_eq!(update(&db, todo.id, &upd).unwrap_err(), "清单不存在");
        let current = get(&db, todo.id).unwrap();
        assert_eq!(
            (current.list_id, current.title.as_str()),
            (Some(DEFAULT_LIST_ID), "a"),
            "目标清单不存在时整条更新都不生效"
        );

        // 指向已删除清单的待办（读侧按默认清单显示）移到默认清单：落成真正的 1
        db.with_connection(|c| {
            c.execute("UPDATE todos SET list_id = 777 WHERE id = ?1", [todo.id])
        })
        .unwrap();
        assert_eq!(
            move_to_list(&db, todo.id, DEFAULT_LIST_ID).unwrap().list_id,
            Some(DEFAULT_LIST_ID)
        );
    }

    /// 契约 §12-6：只改其它字段时归属保持未知；只有显式设置清单（移动 / 编辑时改了清单）才让它变成已知
    #[test]
    fn unknown_list_stays_unknown_until_a_list_is_set_explicitly() {
        let db = db();
        let work = lists::create(&db, "工作").unwrap();
        let todo = create(&db, &create_request("a")).unwrap();
        // 迁移前的存量待办 / 旧版本写的：归属未知
        db.with_connection(|c| {
            c.execute("UPDATE todos SET list_id = NULL WHERE id = ?1", [todo.id])
        })
        .unwrap();
        assert_eq!(get(&db, todo.id).unwrap().list_id, None);

        let mut upd = update_request();
        upd.title = Some("只改标题".to_string());
        upd.completed = Some(true);
        let edited = update(&db, todo.id, &upd).unwrap();
        assert_eq!(
            (edited.title.as_str(), edited.list_id),
            ("只改标题", None),
            "list_id = None 的更新不动归属"
        );
        db.with_transaction(|tx| apply_order(tx, OrderTable::Todos, &[todo.id]))
            .unwrap();
        assert_eq!(get(&db, todo.id).unwrap().list_id, None, "排序也不动归属");

        // 显式移到默认清单：未知变成已知的 1，有了自己的版本（随同步传播）
        let moved = move_to_list(&db, todo.id, DEFAULT_LIST_ID).unwrap();
        assert_eq!(moved.list_id, Some(DEFAULT_LIST_ID));
        assert!(moved.list_updated_at.is_some());

        // 编辑时改了清单：同样变成已知
        db.with_connection(|c| {
            c.execute("UPDATE todos SET list_id = NULL WHERE id = ?1", [todo.id])
        })
        .unwrap();
        let mut upd = update_request();
        upd.list_id = Some(work.id);
        assert_eq!(update(&db, todo.id, &upd).unwrap().list_id, Some(work.id));
    }

    /// 契约 §13-2：归属的版本 `list_updated_at` 只在显式设置清单时刷新——新建、移到清单、编辑时改了清单——
    /// 取 `max(now, 旧值 + 1 秒)`；只改其它字段、编辑时带着没变的清单、排序都不动它
    #[test]
    fn list_version_only_moves_when_the_list_is_set_explicitly() {
        let db = db();
        let work = lists::create(&db, "工作").unwrap();
        let todo = create(&db, &create_request("a")).unwrap();
        let created = todo.list_updated_at.clone().expect("新建总有归属的版本");
        assert_eq!(
            normalize_datetime(&created, DefaultTime::StartOfDay).as_deref(),
            Some(created.as_str()),
            "规范格式"
        );
        assert_eq!(get(&db, todo.id).unwrap().list_updated_at, Some(created));

        // 旧版本放到未来：刷新后必须严格晚于它
        db.with_connection(|c| {
            c.execute(
                "UPDATE todos SET list_updated_at = '2099-01-01 00:00:00' WHERE id = ?1",
                [todo.id],
            )
        })
        .unwrap();
        let version = || get(&db, todo.id).unwrap().list_updated_at;

        let mut upd = update_request();
        upd.title = Some("只改标题".to_string());
        update(&db, todo.id, &upd).unwrap();
        upd.list_id = Some(DEFAULT_LIST_ID);
        update(&db, todo.id, &upd).unwrap();
        db.with_transaction(|tx| apply_order(tx, OrderTable::Todos, &[todo.id]))
            .unwrap();
        move_to_list(&db, todo.id, DEFAULT_LIST_ID).unwrap();
        assert_eq!(
            version().as_deref(),
            Some("2099-01-01 00:00:00"),
            "清单没变：版本不动"
        );

        upd.list_id = Some(work.id);
        let edited = update(&db, todo.id, &upd).unwrap();
        assert_eq!(edited.list_id, Some(work.id));
        assert_eq!(
            edited.list_updated_at.as_deref(),
            Some("2099-01-01 00:00:01")
        );
        let moved = move_to_list(&db, todo.id, DEFAULT_LIST_ID).unwrap();
        assert_eq!(
            moved.list_updated_at.as_deref(),
            Some("2099-01-01 00:00:02")
        );
    }

    fn seq(db: &Database) -> i64 {
        db.with_connection(sync_store::local_seq).unwrap()
    }

    // ---- 时间字段规范化 ----

    #[test]
    fn create_and_update_store_canonical_times() {
        let db = db();
        let mut req = create_request("a");
        req.notify_at = Some("2026-05-01T09:30".to_string());
        req.start_time = Some("2026-05-01".to_string());
        req.end_time = Some("2026-05-02".to_string());
        let todo = create(&db, &req).unwrap();
        assert_eq!(todo.notify_at.as_deref(), Some("2026-05-01 09:30:00"));
        assert_eq!(todo.start_time.as_deref(), Some("2026-05-01 00:00:00"));
        assert_eq!(todo.end_time.as_deref(), Some("2026-05-02 23:59:00"));

        let mut upd = update_request();
        upd.notify_at = Some("2026-06-01".to_string());
        upd.end_time = Some("2026-06-03T18:00:00".to_string());
        let todo = update(&db, todo.id, &upd).unwrap();
        assert_eq!(todo.notify_at.as_deref(), Some("2026-06-01 09:00:00"));
        assert_eq!(todo.end_time.as_deref(), Some("2026-06-03 18:00:00"));
        assert_eq!(todo.start_time.as_deref(), Some("2026-05-01 00:00:00"));
    }

    #[test]
    fn unparsable_times_are_rejected_and_empty_means_unset() {
        let db = db();
        let mut req = create_request("a");
        req.notify_at = Some("下周二".to_string());
        let err = create(&db, &req).unwrap_err();
        assert!(err.contains("提醒时间"), "{err}");
        assert!(db
            .with_connection(
                |c| c.query_row("SELECT COUNT(*) FROM todos", [], |r| r.get::<_, i64>(0))
            )
            .map(|n| n == 0)
            .unwrap());

        req.notify_at = Some("  ".to_string());
        let todo = create(&db, &req).unwrap();
        assert_eq!(todo.notify_at, None);

        let mut upd = update_request();
        upd.start_time = Some("2026-13-01".to_string());
        assert!(update(&db, todo.id, &upd).unwrap_err().contains("开始时间"));
        assert_eq!(
            update(&db, 999, &{
                let mut u = update_request();
                u.title = Some("x".to_string());
                u
            })
            .unwrap_err(),
            "待办不存在"
        );
    }

    // ---- 提前量 ----

    /// 建一条已经提醒过的待办（`notified = 1`）：提醒时间在 `minutes` 分钟之后，提前量 `before`（`None` = 库里是 NULL）
    fn reminded_todo(db: &Database, minutes: i64, before: Option<i32>) -> i64 {
        let mut req = create_request("a");
        req.notify_at = Some(minutes_from_now(minutes));
        let id = create(db, &req).unwrap().id;
        db.with_connection(|c| {
            c.execute(
                "UPDATE todos SET notified = 1, notify_before = ?1 WHERE id = ?2",
                rusqlite::params![before, id],
            )
        })
        .unwrap();
        id
    }

    fn minutes_from_now(minutes: i64) -> String {
        format_canonical(&(chrono::Local::now().naive_local() + chrono::Duration::minutes(minutes)))
    }

    /// 关掉重复的同时选了提前量：以请求为准；没给时归零（重复提醒本来就没有提前量）
    #[test]
    fn clearing_repeat_keeps_the_requested_notify_before() {
        let db = db();
        for (requested, expected) in [(Some(15), 15), (Some(0), 0), (None, 0)] {
            let id = reminded_todo(&db, 60, Some(5));
            db.with_connection(|c| {
                c.execute(
                    "UPDATE todos SET repeat_enabled = 1, repeat_type = 'daily' WHERE id = ?1",
                    [id],
                )
            })
            .unwrap();
            let mut upd = update_request();
            upd.clear_repeat = true;
            upd.notify_before = requested;
            let todo = update(&db, id, &upd).unwrap();
            assert_eq!(todo.notify_before, expected, "{requested:?}");
            assert!(!todo.repeat_enabled);
            assert_eq!(todo.repeat_type, None);
        }

        // 开启重复时提前量照旧归零
        let id = reminded_todo(&db, 60, Some(5));
        let mut upd = update_request();
        upd.repeat_enabled = Some(true);
        upd.notify_before = Some(15);
        assert_eq!(update(&db, id, &upd).unwrap().notify_before, 0);
    }

    /// 已经提前提醒过，再把提前量改到还没到点的时刻：到点要再提醒一次。
    /// 提前量没变（请求里带着原值）、新的触发时刻已经过去时都不复位，否则改个标题就会再弹
    #[test]
    fn changing_notify_before_rearms_only_when_the_new_time_is_ahead() {
        let db = db();
        let set_before = |id: i64, before: i32| {
            let mut upd = update_request();
            upd.title = Some("b".to_string());
            upd.notify_before = Some(before);
            update(&db, id, &upd).unwrap()
        };

        let todo = set_before(reminded_todo(&db, 30, Some(60)), 15);
        assert_eq!((todo.notified, todo.notify_before), (false, 15));

        let todo = set_before(reminded_todo(&db, 30, Some(15)), 15);
        assert!(todo.notified, "提前量没变");
        let todo = set_before(reminded_todo(&db, 30, None), 0);
        assert!(todo.notified, "库里的 NULL 就是 0");
        let todo = set_before(reminded_todo(&db, 30, None), 5);
        assert!(!todo.notified);

        let todo = set_before(reminded_todo(&db, 30, Some(60)), 45);
        assert_eq!((todo.notified, todo.notify_before), (true, 45));
        let todo = set_before(reminded_todo(&db, -1, Some(60)), 0);
        assert!(todo.notified, "提醒时间本身已经过了");
        let todo = set_before(reminded_todo(&db, 30, Some(60)), -5);
        assert!(todo.notified, "提前量为负时永远不会到点");

        // 没有合法的提醒时间
        for bad in [None, Some("看不懂")] {
            let id = reminded_todo(&db, 30, Some(60));
            db.with_connection(|c| {
                c.execute(
                    "UPDATE todos SET notify_at = ?1 WHERE id = ?2",
                    rusqlite::params![bad, id],
                )
            })
            .unwrap();
            assert!(set_before(id, 15).notified, "{bad:?}");
        }

        let mut upd = update_request();
        upd.notify_before = Some(15);
        assert_eq!(update(&db, 999, &upd).unwrap_err(), "待办不存在");
    }

    /// 同时改 / 清除了提醒时间时照旧总是复位；重复提醒由调度器推进，不受提前量影响；
    /// 关掉重复之后就是普通提醒，按上面的规则
    #[test]
    fn rearming_leaves_notify_at_changes_and_repeats_alone() {
        let db = db();
        let mut upd = update_request();
        upd.notify_before = Some(45);
        upd.notify_at = Some(minutes_from_now(30));
        let todo = update(&db, reminded_todo(&db, 90, Some(60)), &upd).unwrap();
        assert!(!todo.notified, "改了提醒时间：总是复位");

        let mut upd = update_request();
        upd.notify_before = Some(45);
        upd.clear_notify_at = true;
        let todo = update(&db, reminded_todo(&db, 90, Some(60)), &upd).unwrap();
        assert_eq!((todo.notified, todo.notify_at), (false, None));

        let repeating = || {
            let id = reminded_todo(&db, 30, Some(60));
            db.with_connection(|c| {
                c.execute(
                    "UPDATE todos SET repeat_enabled = 1, repeat_type = 'daily' WHERE id = ?1",
                    [id],
                )
            })
            .unwrap();
            id
        };
        let mut upd = update_request();
        upd.notify_before = Some(15);
        assert!(update(&db, repeating(), &upd).unwrap().notified);
        upd.clear_repeat = true;
        assert!(!update(&db, repeating(), &upd).unwrap().notified);
        let mut upd = update_request();
        upd.notify_before = Some(15);
        upd.repeat_enabled = Some(true);
        let todo = update(&db, reminded_todo(&db, 30, Some(60)), &upd).unwrap();
        assert!(todo.notified);
    }

    // ---- 单条读取 / 变更计数 ----

    #[test]
    fn load_todo_includes_ordered_subtasks_and_missing_is_none() {
        let db = db();
        let todo = create(&db, &create_request("a")).unwrap();
        db.with_connection(|c| {
            c.execute_batch(&format!(
                "INSERT INTO subtasks (id, parent_id, title, sort_order) VALUES
                 (11, {id}, 's1', 1), (12, {id}, 's0', 0);",
                id = todo.id
            ))
        })
        .unwrap();
        let loaded = db
            .with_connection(|c| load_todo(c, todo.id))
            .unwrap()
            .unwrap();
        let ids: Vec<i64> = loaded.subtasks.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![12, 11]);
        assert!(db.with_connection(|c| load_todo(c, 999)).unwrap().is_none());

        let all = db
            .with_connection(|c| sync_store::load_todos_with_subtasks(c, TODO_LIST_ORDER))
            .unwrap();
        assert_eq!(all[0].subtasks, loaded.subtasks);
    }

    #[test]
    fn change_seq_moves_on_every_write() {
        let db = db();
        let s0 = seq(&db);
        let todo = create(&db, &create_request("a")).unwrap();
        let s1 = seq(&db);
        assert!(s1 > s0);
        let mut upd = update_request();
        upd.completed = Some(true);
        update(&db, todo.id, &upd).unwrap();
        assert!(seq(&db) > s1);
    }

    // ---- updated_at 严格递增（记录级 LWW 的前提）----

    fn updated_at_of(db: &Database, table: &str, id: i64) -> String {
        db.with_connection(|c| {
            c.query_row(
                &format!("SELECT updated_at FROM {table} WHERE id = ?1"),
                [id],
                |r| r.get(0),
            )
        })
        .unwrap()
    }

    /// 回归（e2e 实测丢更新）：同一条记录在同一秒内改两次，以前两次的 updated_at 相同；
    /// 另一端在两次之间同步过第一版的话，平局保留本地，第二版永远传不过去。
    #[test]
    fn two_updates_in_the_same_second_get_strictly_increasing_updated_at() {
        let db = db();
        let todo = create(&db, &create_request("a")).unwrap();
        let mut stamps = vec![updated_at_of(&db, "todos", todo.id)];
        for title in ["b", "c", "d"] {
            let mut upd = update_request();
            upd.title = Some(title.to_string());
            update(&db, todo.id, &upd).unwrap();
            stamps.push(updated_at_of(&db, "todos", todo.id));
        }
        for pair in stamps.windows(2) {
            assert!(pair[1] > pair[0], "{stamps:?}");
        }
    }

    /// 记录、排序、提醒、归属四个版本。取未来的时刻：改过的恰好 + 1 秒，不用和"现在"比
    type Versions = (String, Option<String>, Option<String>, Option<String>);

    const EDITED: &str = "2099-01-01 08:00:00";
    const SORTED: &str = "2099-02-01 08:00:00";
    const REMINDED: &str = "2099-03-01 08:00:00";
    const MOVED: &str = "2099-04-01 08:00:00";

    fn after(version: &str) -> String {
        crate::db::time::superseding("", version)
    }

    fn versions(t: &Todo) -> Versions {
        (
            t.updated_at.clone(),
            t.sort_updated_at.clone(),
            t.remind_updated_at.clone(),
            t.list_updated_at.clone(),
        )
    }

    /// `update` 刷新哪几个版本（同步契约 §3.3.1「谁刷新什么」）：只看库里的值是不是真的变了，请求里带没带不算——
    /// 编辑表单会把没改的字段一起提交
    #[test]
    fn update_refreshes_only_the_versions_of_what_really_changed() {
        let db = db();
        let work = lists::create(&db, "工作").unwrap();
        // 库里这条：已提醒过、不重复、在默认清单、排第 3
        let reset = |versions: [Option<&str>; 2]| {
            db.with_connection(|c| {
                c.execute("DELETE FROM todos", [])?;
                c.execute(
                    "INSERT INTO todos (id, title, sort_order, notify_at, notified, list_id,
                                        updated_at, sort_updated_at, remind_updated_at, list_updated_at)
                     VALUES (1, '标题', 3, '2026-05-01 09:00:00', 1, 1, ?1, ?2, ?3, ?4)",
                    rusqlite::params![EDITED, versions[0], versions[1], MOVED],
                )
            })
            .unwrap();
        };
        // (请求, 记录 / 排序 / 提醒 / 归属里哪几个该刷新)
        let cases = [
            (serde_json::json!({"title": "新标题"}), "记录"),
            (serde_json::json!({"completed": true}), "记录"),
            (serde_json::json!({"startTime": "2026-05-02"}), "记录"),
            (serde_json::json!({"sortOrder": 5}), "排序"),
            (serde_json::json!({"listId": work.id}), "归属"),
            (
                serde_json::json!({"sortOrder": 5, "listId": work.id}),
                "排序 归属",
            ),
            (
                serde_json::json!({"sortOrder": 5, "title": "新标题"}),
                "记录 排序",
            ),
            (
                serde_json::json!({"listId": work.id, "title": "新标题"}),
                "记录 归属",
            ),
            (
                serde_json::json!({"notifyAt": "2099-05-01 09:00:00"}),
                "记录 提醒",
            ),
            // 时间没变，但重新设置会复位"已提醒"
            (
                serde_json::json!({"notifyAt": "2026-05-01T09:00"}),
                "记录 提醒",
            ),
            (serde_json::json!({"clearNotifyAt": true}), "记录 提醒"),
            (serde_json::json!({"notifyBefore": 15}), "记录 提醒"),
            (
                serde_json::json!({"repeatEnabled": true, "repeatType": "daily"}),
                "记录 提醒",
            ),
            // 带着和库里一样的值：什么都没变
            (
                serde_json::json!({"title": "标题", "completed": false, "sortOrder": 3, "listId": 1,
                                   "notifyBefore": 0, "repeatInterval": 1, "clearStartTime": true}),
                "",
            ),
            (serde_json::json!({"clearRepeat": true}), ""),
            // 空串与没有值是一回事
            (
                serde_json::json!({"repeatType": "", "repeatWeekdays": ""}),
                "",
            ),
        ];
        for (request, changed) in &cases {
            let request_text = request.to_string();
            let data: UpdateTodoRequest = serde_json::from_value(request.clone()).unwrap();
            let bump = |name: &str, version: &str| {
                if changed.contains(name) {
                    after(version)
                } else {
                    version.to_string()
                }
            };

            reset([Some(SORTED), Some(REMINDED)]);
            let base = seq(&db);
            let updated = update(&db, 1, &data).unwrap();
            assert_eq!(
                versions(&updated),
                (
                    bump("记录", EDITED),
                    Some(bump("排序", SORTED)),
                    Some(bump("提醒", REMINDED)),
                    Some(bump("归属", MOVED)),
                ),
                "{request_text}"
            );
            assert_eq!(
                seq(&db) - base,
                i64::from(!changed.is_empty()),
                "{request_text}：什么都没变时不写库"
            );

            // 还没有版本的（旧版本写的）：改到的晚于改之前的记录版本；没改到的，记录要换新版本时先定为改之前的记录版本，
            // 否则会跟着记录一起"变新"，盖掉别处的修改
            reset([None, None]);
            let updated = update(&db, 1, &data).unwrap();
            let group = |name: &str| match (changed.contains(name), changed.contains("记录")) {
                (true, _) => Some(after(EDITED)),
                (false, true) => Some(EDITED.to_string()),
                (false, false) => None,
            };
            assert_eq!(
                versions(&updated),
                (
                    bump("记录", EDITED),
                    group("排序"),
                    group("提醒"),
                    Some(bump("归属", MOVED)),
                ),
                "没有版本 {request_text}"
            );
        }
    }

    /// 子任务同 [`update_refreshes_only_the_versions_of_what_really_changed`]，只有排序一组
    #[test]
    fn update_subtask_refreshes_only_the_versions_of_what_really_changed() {
        let db = db();
        let todo = create(&db, &create_request("a")).unwrap();
        let cases = [
            (serde_json::json!({"title": "新"}), true, false),
            (
                serde_json::json!({"content": "x", "completed": true}),
                true,
                false,
            ),
            (serde_json::json!({"sortOrder": 7}), false, true),
            (
                serde_json::json!({"sortOrder": 7, "title": "新"}),
                true,
                true,
            ),
            (
                serde_json::json!({"title": "子任务", "completed": false, "sortOrder": 0}),
                false,
                false,
            ),
        ];
        for (request, edited, sorted) in &cases {
            for sort_version in [Some(SORTED), None] {
                db.with_connection(|c| {
                    c.execute("DELETE FROM subtasks", [])?;
                    c.execute(
                        "INSERT INTO subtasks (id, parent_id, title, updated_at, sort_updated_at)
                         VALUES (1, ?1, '子任务', ?2, ?3)",
                        rusqlite::params![todo.id, EDITED, sort_version],
                    )
                })
                .unwrap();
                let data: UpdateSubTaskRequest = serde_json::from_value(request.clone()).unwrap();
                let updated = update_subtask(&db, 1, &data).unwrap();
                assert_eq!(get_subtask(&db, 1).unwrap(), updated, "返回值就是库里的");
                let expected_edit = if *edited {
                    after(EDITED)
                } else {
                    EDITED.into()
                };
                let expected_sort = match (sorted, sort_version) {
                    (true, version) => Some(after(version.unwrap_or(EDITED))),
                    (false, Some(version)) => Some(version.to_string()),
                    (false, None) => edited.then(|| EDITED.to_string()),
                };
                assert_eq!(
                    (updated.updated_at, updated.sort_updated_at),
                    (expected_edit, expected_sort),
                    "{request} {sort_version:?}"
                );
            }
        }
    }

    /// 窗口开着时这条被同步或别处删掉：保存、重读的提示都是中文
    #[test]
    fn a_missing_subtask_is_reported_in_chinese() {
        let db = db();
        let data = serde_json::from_value(serde_json::json!({"title": "x"})).unwrap();
        assert_eq!(update_subtask(&db, 1, &data).unwrap_err(), "子任务不存在");
        assert_eq!(get_subtask(&db, 1).unwrap_err(), "子任务不存在");
    }

    /// 新建的待办、子任务（含从文件导入的）：排序与提醒的版本就是新建那一刻
    #[cfg(feature = "export")]
    #[test]
    fn new_records_carry_versions_equal_to_their_creation_time() {
        let db = db();
        let todo = create(&db, &create_request("a")).unwrap();
        let created_at = Some(todo.created_at.clone());
        assert_eq!(
            (&todo.sort_updated_at, &todo.remind_updated_at),
            (&created_at, &created_at)
        );
        let dir = temp_dir("versions");
        std::fs::write(dir.join("一.md"), "正文").unwrap();
        import_subtasks_from_paths(&db, todo.id, &[dir.to_string_lossy().into_owned()]).unwrap();
        create_subtask(
            &db,
            &CreateSubTaskRequest {
                parent_id: todo.id,
                title: "二".to_string(),
                content: None,
            },
        )
        .unwrap();
        let subtasks = get(&db, todo.id).unwrap().subtasks;
        assert_eq!(subtasks.len(), 2);
        for sub in subtasks {
            assert_eq!(sub.sort_updated_at, Some(sub.created_at));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 同步来的版本带着比本机时钟还新的时间戳（对端时钟偏快 / cloud timezone 配错）时，
    /// 本机的修改仍要晚于它，否则下次同步就被它要取代的旧版本覆盖
    #[test]
    fn edits_on_future_dated_records_still_win() {
        let db = db();
        db.with_connection(|c| {
            c.execute_batch(
                "INSERT INTO todos (id, title, sort_order, updated_at) VALUES
                 (1, 'a', 0, '2099-01-01 08:00:00'), (2, 'b', 1, '2099-01-01 08:00:00');
                 INSERT INTO subtasks (id, parent_id, title, sort_order, updated_at) VALUES
                 (11, 1, 's', 0, '2099-01-01 08:00:00'), (12, 1, 't', 1, 'not a time');",
            )
        })
        .unwrap();

        let mut upd = update_request();
        upd.completed = Some(true);
        update(&db, 1, &upd).unwrap();
        assert_eq!(updated_at_of(&db, "todos", 1), "2099-01-01 08:00:01");

        // 排序只刷新自己的版本；还没有版本的，那时的排序跟着记录走，要晚于（改之前的）记录版本
        db.with_transaction(|tx| apply_order(tx, OrderTable::Todos, &[2, 1]))
            .unwrap();
        for id in [1, 2] {
            assert_eq!(
                get(&db, id).unwrap().sort_updated_at.as_deref(),
                Some("2099-01-01 08:00:01")
            );
        }
        assert_eq!(updated_at_of(&db, "todos", 1), "2099-01-01 08:00:01");
        assert_eq!(updated_at_of(&db, "todos", 2), "2099-01-01 08:00:00");

        let sub = update_subtask(
            &db,
            11,
            &UpdateSubTaskRequest {
                title: None,
                content: Some("x".to_string()),
                completed: None,
                sort_order: None,
            },
        )
        .unwrap();
        assert_eq!(sub.updated_at, "2099-01-01 08:00:01");

        // 原值是乱码：按"现在"写，不是 NULL（MAX 遇 NULL 会撞 NOT NULL）
        let before = now_local();
        let sub = update_subtask(
            &db,
            12,
            &UpdateSubTaskRequest {
                title: None,
                content: None,
                completed: Some(true),
                sort_order: None,
            },
        )
        .unwrap();
        assert!(sub.updated_at >= before && sub.updated_at.len() == 19);
    }

    // ---- 排序 ----

    #[test]
    fn reorder_only_touches_rows_whose_order_changes() {
        let db = db();
        db.with_connection(|c| {
            c.execute_batch(
                "INSERT INTO todos (id, title, sort_order, updated_at) VALUES
                 (10, 'a', 0, '2026-01-01 00:00:00'),
                 (11, 'b', 1, '2026-01-01 00:00:00'),
                 (12, 'c', 2, '2026-01-01 00:00:00');",
            )
        })
        .unwrap();
        let before = seq(&db);

        let changed = db
            .with_transaction(|tx| apply_order(tx, OrderTable::Todos, &[11, 10, 12]))
            .unwrap();
        assert_eq!(changed, 2);
        assert_eq!(seq(&db), before + 2, "只有变化的两行计入本地变更");

        let rows: Vec<Todo> = [10, 11, 12].map(|id| get(&db, id).unwrap()).into();
        assert_eq!((rows[0].sort_order, rows[1].sort_order), (1, 0));
        for moved in &rows[..2] {
            assert!(moved.sort_updated_at.as_deref() > Some("2026-01-01 00:00:00"));
        }
        assert_eq!(rows[2].sort_updated_at, None, "位置没变的行不刷新");
        for row in &rows {
            assert_eq!(row.updated_at, "2026-01-01 00:00:00", "只挪了位置");
        }

        // 再次提交同样的顺序：什么都不改
        let changed = db
            .with_transaction(|tx| apply_order(tx, OrderTable::Todos, &[11, 10, 12]))
            .unwrap();
        assert_eq!(changed, 0);
    }

    #[test]
    fn reorder_subtasks_uses_the_same_rule() {
        let db = db();
        let todo = create(&db, &create_request("a")).unwrap();
        db.with_connection(|c| {
            c.execute_batch(&format!(
                "INSERT INTO subtasks (id, parent_id, title, sort_order) VALUES
                 (21, {id}, 'x', 0), (22, {id}, 'y', 1);",
                id = todo.id
            ))
        })
        .unwrap();
        let changed = db
            .with_transaction(|tx| apply_order(tx, OrderTable::Subtasks, &[22, 21]))
            .unwrap();
        assert_eq!(changed, 2);
        let loaded = db
            .with_connection(|c| load_todo(c, todo.id))
            .unwrap()
            .unwrap();
        let ids: Vec<i64> = loaded.subtasks.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![22, 21]);
    }

    // ---- 图片 ----

    #[test]
    fn image_extension_whitelist_is_case_insensitive() {
        assert_eq!(image_extension(Some("PNG")), Ok("png"));
        assert_eq!(image_extension(Some(".Jpeg")), Ok("jpeg"));
        assert_eq!(image_extension(Some(" webp ")), Ok("webp"));
        for bad in [None, Some(""), Some("svg"), Some("png/../x"), Some("exe")] {
            assert!(image_extension(bad).is_err(), "{bad:?}");
        }
        assert!(check_image_size(0, MAX_IMAGE_BYTES).is_err());
        assert!(check_image_size(MAX_IMAGE_BYTES, MAX_IMAGE_BYTES).is_ok());
        assert!(check_image_size(MAX_IMAGE_BYTES + 1, MAX_IMAGE_BYTES).is_err());
    }

    /// `save_image`：扩展名白名单（大小写不敏感、可带点）、空图片与超限都拒绝且不落盘；
    /// 成功时文件名由后端生成、内容原样写入。
    /// 目录列表忽略 `.tmp` 结尾的文件（`save_image` 自己从不建这种文件）：Windows 上改名 / 删除的瞬间，目录里偶尔会冒出
    /// 别的程序建的临时文件（同机的日志轮转测试实测到大写的 `….LOG.tmp`，很快自己消失），按"目录里只有这些"断言会偶发失败
    #[test]
    fn save_image_validates_extension_and_size_before_writing() {
        let dir = temp_dir("save-image");
        let listing = |dir: &Path| -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .map(|it| {
                    it.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .filter(|n| !n.to_ascii_lowercase().ends_with(".tmp"))
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        };

        for bad in ["", "svg", "png/../x", "exe"] {
            let err = save_image_in(&dir, &[1, 2, 3], bad, 8).unwrap_err();
            assert!(err.contains("不支持的图片格式"), "{bad:?}: {err}");
        }
        assert!(save_image_in(&dir, &[], "png", 8)
            .unwrap_err()
            .contains("为空"));
        assert!(save_image_in(&dir, &[0; 9], "png", 8)
            .unwrap_err()
            .contains("超过"));
        assert!(listing(&dir).is_empty(), "校验失败时什么都不写");

        let path = save_image_in(&dir, &[0; 8], ".PNG", 8).unwrap();
        assert_eq!(path.parent().unwrap(), dir.as_path());
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(is_safe_image_name(name) && name.ends_with(".png"), "{name}");
        assert_eq!(std::fs::read(&path).unwrap(), vec![0; 8]);
        assert_eq!(listing(&dir), vec![name.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stored_images_get_safe_unique_names_without_temp_leftovers() {
        let dir = temp_dir("images");
        let a = store_image(&dir, "png", b"one").unwrap();
        let b = store_image(&dir, "png", b"two").unwrap();
        assert_ne!(a, b);
        for path in [&a, &b] {
            let name = path.file_name().unwrap().to_str().unwrap();
            assert!(is_safe_image_name(name), "{name}");
            assert!(name.ends_with(".png"));
            let (millis, rest) = name.split_once('_').unwrap();
            assert!(millis.bytes().all(|c| c.is_ascii_digit()));
            assert_eq!(rest.len(), "abcdef.png".len());
            assert_eq!(path.parent().unwrap(), dir.as_path());
        }
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 导入子任务 ----

    #[cfg(feature = "export")]
    #[test]
    fn decode_text_falls_back_through_encodings() {
        assert_eq!(
            decode_text("中文 md".as_bytes()).as_deref(),
            Some("中文 md")
        );
        let mut bom8 = vec![0xEF, 0xBB, 0xBF];
        bom8.extend_from_slice("带 BOM".as_bytes());
        assert_eq!(decode_text(&bom8).as_deref(), Some("带 BOM"));

        let mut le = vec![0xFF, 0xFE];
        le.extend("宽字符".encode_utf16().flat_map(|u| u.to_le_bytes()));
        assert_eq!(decode_text(&le).as_deref(), Some("宽字符"));
        let mut be = vec![0xFE, 0xFF];
        be.extend("宽字符".encode_utf16().flat_map(|u| u.to_be_bytes()));
        assert_eq!(decode_text(&be).as_deref(), Some("宽字符"));

        let (gbk, _, _) = encoding_rs::GBK.encode("记事本保存的中文");
        assert!(std::str::from_utf8(&gbk).is_err(), "前提：不是合法 UTF-8");
        assert_eq!(decode_text(&gbk).as_deref(), Some("记事本保存的中文"));

        assert_eq!(decode_text(&[0xFF, 0xFF, 0xFF]), None);
        assert_eq!(decode_text(b"").as_deref(), Some(""));
    }

    #[cfg(feature = "export")]
    #[test]
    fn import_reads_nested_files_in_one_transaction() {
        let db = db();
        let parent = create(&db, &create_request("p")).unwrap();
        let dir = temp_dir("import");
        std::fs::write(dir.join("b.md"), "# B").unwrap();
        std::fs::write(dir.join("a.TXT"), encoding_rs::GBK.encode("甲").0).unwrap();
        std::fs::write(dir.join("skip.pdf"), "x").unwrap();
        let mut deep = dir.clone();
        for level in 1..=7 {
            deep = deep.join(format!("d{level}"));
            std::fs::create_dir_all(&deep).unwrap();
            std::fs::write(deep.join(format!("level{level}.md")), "x").unwrap();
        }

        let created =
            import_subtasks_from_paths(&db, parent.id, &[dir.to_string_lossy().into_owned()])
                .unwrap();
        let titles: Vec<&str> = created.iter().map(|s| s.title.as_str()).collect();
        // 按路径排序（与以前一致）；所选文件夹为第 0 层，最多递归到第 5 层
        assert_eq!(
            titles,
            vec!["a", "b", "level5", "level4", "level3", "level2", "level1"]
        );
        assert_eq!(created[0].content.as_deref(), Some("甲"));
        let orders: Vec<i32> = created.iter().map(|s| s.sort_order).collect();
        assert_eq!(orders, (0..7).collect::<Vec<_>>());

        // 单个文件也行；父待办不存在时报错
        let single = dir.join("b.md").to_string_lossy().into_owned();
        assert_eq!(
            import_subtasks_from_paths(&db, parent.id, std::slice::from_ref(&single)).unwrap()[0]
                .sort_order,
            7
        );
        assert_eq!(
            import_subtasks_from_paths(&db, 999, &[single]).unwrap_err(),
            "待办不存在"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "export")]
    #[test]
    fn unreadable_files_abort_the_whole_import_with_their_names() {
        let db = db();
        let parent = create(&db, &create_request("p")).unwrap();
        let dir = temp_dir("import-bad");
        std::fs::write(dir.join("good.md"), "ok").unwrap();
        std::fs::write(dir.join("binary.txt"), [0xFF, 0xFF, 0xFF, 0xFE]).unwrap();

        let err = import_subtasks_from_paths(&db, parent.id, &[dir.to_string_lossy().into_owned()])
            .unwrap_err();
        assert!(err.contains("binary.txt"), "{err}");
        assert!(!err.contains("good.md"), "{err}");
        let count: i64 = db
            .with_connection(|c| c.query_row("SELECT COUNT(*) FROM subtasks", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(count, 0, "整体取消，不留半截导入");

        let empty = temp_dir("import-empty");
        assert_eq!(
            import_subtasks_from_paths(&db, parent.id, &[empty.to_string_lossy().into_owned()])
                .unwrap_err(),
            "未找到 .md 或 .txt 文件"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[cfg(all(unix, feature = "export"))]
    #[test]
    fn symlinked_folders_are_not_followed_during_recursion() {
        let dir = temp_dir("import-link");
        std::fs::write(dir.join("a.md"), "a").unwrap();
        // 指回自身的符号链接：跟随的话会无限递归
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        std::os::unix::fs::symlink(dir.join("a.md"), dir.join("link.md")).unwrap();

        let files = collect_import_files(&[dir.to_string_lossy().into_owned()]).unwrap();
        assert_eq!(files, vec![dir.join("a.md")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_completed_returns_only_completed_todos() {
        let db = db();
        let pending = create(&db, &create_request("未完成")).unwrap();
        let done = create(&db, &create_request("已完成")).unwrap();
        let mut upd = update_request();
        upd.completed = Some(true);
        update(&db, done.id, &upd).unwrap();

        let completed = list_completed(&db).unwrap();
        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].id, done.id);
        assert_ne!(completed[0].id, pending.id);
        assert!(completed[0].completed);
    }

    #[test]
    fn cleanup_unused_images_removes_only_unreferenced_old_files() {
        let db = db();
        let mut req = create_request("含图待办");
        req.description = Some(
            "![a](minitodo-image://keep_desc.png) ![b](http://asset.localhost/C%3A%2Fdata%2Fimages%2Fkeep_legacy.jpg?v=1)"
                .to_string(),
        );
        let parent = create(&db, &req).unwrap();
        create_subtask(
            &db,
            &CreateSubTaskRequest {
                parent_id: parent.id,
                title: "子任务".to_string(),
                content: Some("![c](asset://localhost/x/images/keep_sub.webp)".to_string()),
            },
        )
        .unwrap();

        let dir = temp_dir("cleanup-images");
        std::fs::write(dir.join("keep_desc.png"), b"1234").unwrap();
        std::fs::write(dir.join("keep_legacy.jpg"), b"12345").unwrap();
        std::fs::write(dir.join("keep_sub.webp"), b"123456").unwrap();
        std::fs::write(dir.join("orphan_pic.png"), b"abcdef").unwrap();
        std::fs::write(dir.join(".tmp.part"), b"tmp").unwrap();
        std::fs::write(dir.join("notes.txt"), b"keep non-image").unwrap();

        // 宽限期内：孤儿图片被跳过，不删除
        let skipped = cleanup_unused_images_in(&db, &dir, 3600).unwrap();
        assert_eq!(skipped.scanned_count, 4);
        assert_eq!(skipped.removed_count, 0);
        assert_eq!(skipped.skipped_recent, 1);
        assert!(dir.join("orphan_pic.png").exists());

        // 立即清理：只删未引用图片，保留被引用图片、临时文件和非图片文件
        let cleaned = cleanup_unused_images_in(&db, &dir, 0).unwrap();
        assert_eq!(cleaned.scanned_count, 4);
        assert_eq!(cleaned.removed_count, 1);
        assert_eq!(cleaned.freed_bytes, 6);
        assert_eq!(cleaned.skipped_recent, 0);
        assert!(dir.join("keep_desc.png").exists());
        assert!(dir.join("keep_legacy.jpg").exists());
        assert!(dir.join("keep_sub.webp").exists());
        assert!(!dir.join("orphan_pic.png").exists());
        assert!(dir.join(".tmp.part").exists());
        assert!(dir.join("notes.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
