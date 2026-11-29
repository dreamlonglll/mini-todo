//! 启动：日志、打开数据库。

use crate::state;

/// flutter_rust_bridge 初始化时自动调用（`RustLib.init()`）
#[flutter_rust_bridge::frb(init)]
pub fn init_app() {
    // Android：自己先装 logger（tag mini-todo、Info 级）。不能先调 `setup_default_user_utils`——它会抢先装一个
    // 没有 tag（按模块路径当 tag）、Trace 级的 android_logger，之后这里的 `init_once` 成了空操作，
    // reqwest / rustls 的 trace 日志还会刷满 logcat
    #[cfg(target_os = "android")]
    {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("mini-todo"),
        );
        flutter_rust_bridge::setup_backtrace();
    }
    #[cfg(not(target_os = "android"))]
    flutter_rust_bridge::setup_default_user_utils();
}

pub struct OpenedDatabase {
    /// 本次打开、迁移之前的库结构版本：0 = 全新的库
    pub schema_version_at_open: i32,
}

/// 指定数据目录（Dart 传 `getApplicationSupportDirectory()`）并打开数据库；重复调用复用已打开的库
pub fn open_database(data_dir: String) -> Result<OpenedDatabase, String> {
    let db = state::open(&data_dir)?;
    Ok(OpenedDatabase {
        schema_version_at_open: db.schema_version_at_open(),
    })
}
