//! 待办、子任务、图片。

use mini_todo_core::db::{CreateSubTaskRequest, UpdateSubTaskRequest, UpdateTodoRequest};
use mini_todo_core::todo_form::{self, empty_update};
use mini_todo_core::{lists, todo};

use super::models::{SubTask, Todo, TodoForm, TodoList};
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

pub struct CreatedTodo {
    pub todo: Todo,
    /// 已经写进库的表单值：后续步骤（重复提醒、子任务）没做完、原地转成编辑时，它就是「加载时的值」
    pub saved: TodoForm,
    /// 待办已建好、但重复提醒没保存上时的错误（界面提示后按"编辑已有待办"重试，不要再新建一条）
    pub repeat_error: Option<String>,
}

/// 新建待办（`create` 不接受重复字段，开了重复提醒时再补一次 `update`，同 PC）
pub fn create_todo(form: TodoForm) -> Result<CreatedTodo, String> {
    let db = db()?;
    let created = todo::create(db, &todo_form::create_request(&form)?)?;
    let saved = todo_form::as_created(&form);
    let Some(repeat) = todo_form::changes(&saved, &form) else {
        return Ok(CreatedTodo {
            todo: created,
            saved,
            repeat_error: None,
        });
    };
    match todo::update(db, created.id, &repeat) {
        Ok(updated) => Ok(CreatedTodo {
            todo: updated,
            saved: form,
            repeat_error: None,
        }),
        Err(e) => Ok(CreatedTodo {
            todo: created,
            saved,
            repeat_error: Some(e),
        }),
    }
}

/// 保存对已有待办的编辑：`loaded` 是加载完那一刻的整张表单，只写与它不同的字段（core `todo_form::changes`）。
/// `None` = 什么都没改、没有写库
pub fn save_todo(id: i64, form: TodoForm, loaded: TodoForm) -> Result<Option<Todo>, String> {
    todo_form::changes(&loaded, &form)
        .map(|request| todo::update(db()?, id, &request))
        .transpose()
}

/// 完成 / 重新打开
pub fn set_todo_completed(id: i64, completed: bool) -> Result<Todo, String> {
    let request = UpdateTodoRequest {
        completed: Some(completed),
        ..empty_update()
    };
    todo::update(db()?, id, &request)
}

/// 改象限（四象限里拖到别的象限）；`color` 给出时同时改颜色
pub fn set_todo_quadrant(id: i64, quadrant: i32, color: Option<String>) -> Result<Todo, String> {
    let request = UpdateTodoRequest {
        quadrant: Some(quadrant),
        color,
        ..empty_update()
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
