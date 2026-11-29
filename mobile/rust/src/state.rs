//! 进程级数据库单例。App 启动时 Dart 调 `open_database(数据目录)` 打开一次；Flutter 热重启会再调一次，直接复用。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use mini_todo_core::Database;

static DB: OnceLock<Arc<Database>> = OnceLock::new();
/// 串行化打开过程（两个并发的 `open_database` 不会各开一个库）
static OPEN_LOCK: Mutex<()> = Mutex::new(());

/// 指定数据目录并打开数据库（有待执行的迁移时 core 会先备份）。已打开时直接返回同一个库；
/// 数据目录一经指定不能再换（core `set_app_data_dir`）。
pub(crate) fn open(data_dir: &str) -> Result<&'static Database, String> {
    let _guard = OPEN_LOCK
        .lock()
        .map_err(|_| "打开数据库失败：初始化锁已损坏".to_string())?;
    let dir = PathBuf::from(data_dir);
    mini_todo_core::db::paths::set_app_data_dir(dir.clone())?;
    if DB.get().is_none() {
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
        let db = Database::new()?;
        log::info!(
            "数据库已打开：{}（打开前的结构版本 {}）",
            dir.display(),
            db.schema_version_at_open()
        );
        let _ = DB.set(Arc::new(db));
    }
    db()
}

/// 已打开的数据库；还没打开时报错（Dart 侧必须先 `open_database`）
pub(crate) fn db() -> Result<&'static Database, String> {
    DB.get()
        .map(Arc::as_ref)
        .ok_or_else(|| "数据库尚未打开".to_string())
}
