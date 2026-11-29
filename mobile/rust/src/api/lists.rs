//! 待办清单，以及每个清单在本机记住的视图（列表 / 四象限）。

use flutter_rust_bridge::frb;
use mini_todo_core::lists;
use mini_todo_core::window_prefs::{self, UpdateWindowPrefs, ViewMode, WindowKey};

use super::models::TodoList;
use crate::state::db;

/// 默认清单 id（不可删除；归属未知 / 清单不存在的待办都显示在这里）
#[frb(sync)]
pub fn default_list_id() -> i64 {
    mini_todo_core::db::DEFAULT_LIST_ID
}

/// 新建清单：去首尾空白、1~50 字、不区分大小写不重名；排最后
pub fn create_list(name: String) -> Result<TodoList, String> {
    lists::create(db()?, &name)
}

/// 改名（默认清单也可以）
pub fn rename_list(id: i64, name: String) -> Result<TodoList, String> {
    lists::rename(db()?, id, &name)
}

/// 删除清单：其下待办移到默认清单，返回移动的待办数；默认清单不能删
pub fn delete_list(id: i64) -> Result<u32, String> {
    lists::delete(db()?, id).map(|moved| moved as u32)
}

/// 存储归属是这个清单的待办数（删除确认框"N 项待办将移到「待办清单」"用）
pub fn list_todo_count(id: i64) -> Result<u32, String> {
    lists::todo_count(db()?, id).map(|count| count as u32)
}

/// 输入框预校验：返回规范化后的名称，不合法时报错（不查重名）
#[frb(sync)]
pub fn normalize_list_name(name: String) -> Result<String, String> {
    lists::normalize_name(&name)
}

/// 清单的视图：`list` / `quadrant`。设备本地（复用 PC 清单窗口的 `window_prefs`，key `list:<id>`），不同步
pub fn list_view_mode(list_id: i64) -> Result<String, String> {
    let prefs = window_prefs::get_prefs(db()?, WindowKey::List(list_id))?;
    Ok(prefs
        .map(|p| p.view_mode)
        .unwrap_or_default()
        .as_str()
        .to_string())
}

pub fn set_list_view_mode(list_id: i64, mode: String) -> Result<(), String> {
    window_prefs::update_prefs(
        db()?,
        WindowKey::List(list_id),
        &UpdateWindowPrefs {
            view_mode: Some(ViewMode::parse(&mode)),
            ..UpdateWindowPrefs::default()
        },
    )?;
    Ok(())
}
