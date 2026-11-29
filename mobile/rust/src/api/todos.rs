//! 待办、子任务、图片。

use mini_todo_core::db::{CreateSubTaskRequest, UpdateSubTaskRequest};
use mini_todo_core::{lists, todo};

use super::models::{SubTask, Todo, TodoList};
use crate::form;
use crate::state::db;

/// 一条待办与它的有效清单（core `lists::effective_list_id`：归属未知或清单不存在 → 默认清单 1）
pub struct TodoEntry {
    pub todo: Todo,
    pub effective_list_id: i64,
}

/// 一次读出界面要的全部数据（同 PC 的 `fetch_todos`：待办与清单一起拉）
pub struct Snapshot {
    /// 读取时的本地变更计数（`sync_meta.local_seq`）；之后 [`change_seq`] 变了才需要重新读
    pub change_seq: i64,
    pub lists: Vec<TodoList>,
    /// 未完成在前、手动排序、新建的在前（core `todo::list` 的顺序）
    pub todos: Vec<TodoEntry>,
}

pub fn load_snapshot() -> Result<Snapshot, String> {
    let db = db()?;
    let change_seq = todo::change_seq(db)?;
    let lists = lists::list(db)?;
    let todos = todo::list(db)?
        .into_iter()
        .map(|todo| TodoEntry {
            effective_list_id: lists::effective_list_id(todo.list_id, &lists),
            todo,
        })
        .collect();
    Ok(Snapshot {
        change_seq,
        lists,
        todos,
    })
}

/// 本地变更计数（触发器维护，含清单）；轮询它判断要不要重新 [`load_snapshot`]
pub fn change_seq() -> Result<i64, String> {
    todo::change_seq(db()?)
}

pub fn get_todo(id: i64) -> Result<Todo, String> {
    todo::get(db()?, id)
}

/// 编辑表单的值（新建与编辑共用）
pub struct TodoForm {
    /// 原样提交（不 trim）；空白标题由调用方拦下
    pub title: String,
    /// Markdown 存储形式（图片是 `minitodo-image://<文件名>`）；空串 = 没有描述
    pub description: String,
    /// `#RRGGBB`
    pub color: String,
    /// 1 重要紧急 / 2 重要不紧急 / 3 紧急不重要 / 4 不紧急不重要
    pub quadrant: i32,
    /// 「清单」选择的清单
    pub list_id: i64,
    /// 规范时间 `YYYY-MM-DD HH:MM:SS`
    pub notify_at: Option<String>,
    /// 提前提醒的分钟数（开了重复提醒时按 0 提交）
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

/// 编辑已有待办时加载的原值：判断"清除"、"提醒时间没改"、"清单没改"
pub struct TodoOriginal {
    pub notify_at: Option<String>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub repeat_enabled: bool,
    /// 加载时的有效清单（「清单」的预选值）
    pub list_id: i64,
}

pub struct CreatedTodo {
    pub todo: Todo,
    /// 待办已建好、但重复提醒没保存上时的错误（界面提示后按"编辑已有待办"重试，不要再新建一条）
    pub repeat_error: Option<String>,
}

/// 新建待办（`create` 不接受重复字段，开了重复提醒时再补一次 `update`，同 PC）
pub fn create_todo(form: TodoForm) -> Result<CreatedTodo, String> {
    let db = db()?;
    let created = todo::create(db, &form::create_request(&form)?)?;
    if !form.repeat_enabled {
        return Ok(CreatedTodo {
            todo: created,
            repeat_error: None,
        });
    }
    // 刚建好的待办已经在选中的清单里：这次只补重复设置，不再提交清单
    let original = TodoOriginal {
        notify_at: None,
        start_time: None,
        end_time: None,
        repeat_enabled: false,
        list_id: form.list_id,
    };
    match todo::update(db, created.id, &form::update_request(&form, &original)) {
        Ok(updated) => Ok(CreatedTodo {
            todo: updated,
            repeat_error: None,
        }),
        Err(e) => Ok(CreatedTodo {
            todo: created,
            repeat_error: Some(e),
        }),
    }
}

/// 保存对已有待办的编辑
pub fn save_todo(id: i64, form: TodoForm, original: TodoOriginal) -> Result<Todo, String> {
    todo::update(db()?, id, &form::update_request(&form, &original))
}

/// 完成 / 重新打开
pub fn set_todo_completed(id: i64, completed: bool) -> Result<Todo, String> {
    let request = mini_todo_core::db::UpdateTodoRequest {
        completed: Some(completed),
        ..form::empty_update()
    };
    todo::update(db()?, id, &request)
}

/// 改象限（四象限里拖到别的象限）；`color` 给出时同时改颜色
pub fn set_todo_quadrant(id: i64, quadrant: i32, color: Option<String>) -> Result<Todo, String> {
    let request = mini_todo_core::db::UpdateTodoRequest {
        quadrant: Some(quadrant),
        color,
        ..form::empty_update()
    };
    todo::update(db()?, id, &request)
}

/// 移到别的清单（只改归属，随同步传播）
pub fn move_todo_to_list(id: i64, list_id: i64) -> Result<Todo, String> {
    todo::move_to_list(db()?, id, list_id)
}

/// 删除（连带子任务，写墓碑）
pub fn delete_todo(id: i64) -> Result<(), String> {
    todo::delete(db()?, id)
}

/// 手动排序：下标即 `sort_order`
pub fn reorder_todos(ids: Vec<i64>) -> Result<(), String> {
    todo::reorder(db()?, &ids)
}

pub fn create_subtask(
    parent_id: i64,
    title: String,
    content: Option<String>,
) -> Result<SubTask, String> {
    todo::create_subtask(
        db()?,
        &CreateSubTaskRequest {
            parent_id,
            title,
            content: content.filter(|c| !c.is_empty()),
        },
    )
}

/// 只改给出的字段
pub fn update_subtask(
    id: i64,
    title: Option<String>,
    content: Option<String>,
    completed: Option<bool>,
) -> Result<SubTask, String> {
    todo::update_subtask(
        db()?,
        id,
        &UpdateSubTaskRequest {
            title,
            content,
            completed,
            sort_order: None,
        },
    )
}

pub fn delete_subtask(id: i64) -> Result<(), String> {
    todo::delete_subtask(db()?, id)
}

pub fn reorder_subtasks(ids: Vec<i64>) -> Result<(), String> {
    todo::reorder_subtasks(db()?, &ids)
}

/// 本机图片目录（Markdown 里的 `minitodo-image://<文件名>` 映射到这里）
pub fn images_dir() -> Result<String, String> {
    db()?;
    todo::images_dir().map(|dir| dir.to_string_lossy().into_owned())
}

/// 保存一张图片（扩展名白名单 png/jpg/jpeg/webp/gif/bmp、≤20MB），返回后端生成的文件名
pub fn save_image(bytes: Vec<u8>, ext: String) -> Result<String, String> {
    db()?;
    let path = todo::save_image(&bytes, &ext)?;
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| "保存图片失败：文件名无效".to_string())
}
