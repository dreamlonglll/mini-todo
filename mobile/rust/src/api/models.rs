//! core 模型在 Dart 侧的镜像（flutter_rust_bridge `mirror`）：字段与 core 逐一对应，core 改了字段这里编译不过，
//! 不会悄悄不一致。只声明，不实现任何逻辑。

use flutter_rust_bridge::frb;

pub use mini_todo_core::db::{SubTask, Todo, TodoList};
pub use mini_todo_core::holiday::HolidayInfo;
pub use mini_todo_core::lunar::{LunarInfo, LunarTextKind};
pub use mini_todo_core::sync::{SyncReport, SyncSettings, SyncStatus};

#[frb(mirror(TodoList))]
pub struct _TodoList {
    pub id: i64,
    pub name: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[frb(mirror(SubTask))]
pub struct _SubTask {
    pub id: i64,
    pub parent_id: i64,
    pub title: String,
    pub content: Option<String>,
    pub completed: bool,
    pub sort_order: i32,
    pub created_at: String,
    pub updated_at: String,
}

#[frb(mirror(Todo))]
pub struct _Todo {
    pub id: i64,
    pub title: String,
    pub description: Option<String>,
    pub color: String,
    pub quadrant: i32,
    pub notify_at: Option<String>,
    pub notify_before: i32,
    pub notified: bool,
    pub completed: bool,
    pub sort_order: i32,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub repeat_enabled: bool,
    pub repeat_type: Option<String>,
    pub repeat_interval: i32,
    pub repeat_weekdays: Option<String>,
    pub repeat_month_day: Option<i32>,
    pub list_id: Option<i64>,
    pub list_updated_at: Option<String>,
    pub subtasks: Vec<SubTask>,
}

#[frb(mirror(SyncSettings))]
pub struct _SyncSettings {
    pub webdav_url: String,
    pub webdav_username: String,
    pub webdav_password: String,
    pub has_password: bool,
    pub auto_sync: bool,
    pub sync_interval: i32,
    pub last_sync_at: Option<String>,
    pub device_id: String,
    pub clear_password: bool,
    pub sync_passphrase: String,
    pub has_sync_passphrase: bool,
    pub clear_sync_passphrase: bool,
}

#[frb(mirror(SyncStatus))]
pub enum _SyncStatus {
    NoChanges,
    Pulled,
    Pushed,
    Merged,
}

#[frb(mirror(SyncReport))]
pub struct _SyncReport {
    pub status: SyncStatus,
    pub last_sync_at: String,
    pub todos_inserted: u32,
    pub todos_updated: u32,
    pub todos_deleted: u32,
    pub subtasks_inserted: u32,
    pub subtasks_updated: u32,
    pub subtasks_deleted: u32,
    pub lists_inserted: u32,
    pub lists_updated: u32,
    pub lists_deleted: u32,
    pub records_skipped: u32,
    pub images_uploaded: u32,
    pub images_downloaded: u32,
    pub settings_applied: bool,
}

#[frb(mirror(LunarInfo))]
pub struct _LunarInfo {
    pub day_text: String,
    pub month_text: String,
    pub year_text: String,
    pub solar_term: String,
    pub festival: String,
    pub is_first_day: bool,
    pub full_text: String,
}

#[frb(mirror(LunarTextKind))]
pub enum _LunarTextKind {
    Festival,
    SolarTerm,
    Lunar,
}

#[frb(mirror(HolidayInfo))]
pub struct _HolidayInfo {
    pub date: String,
    pub name: String,
    pub is_off_day: bool,
}
