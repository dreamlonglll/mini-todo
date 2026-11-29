//! WebDAV 同步（与 PC、cloud 同一个 `sync-data.json.gz`，合并规则全在 core）。

use mini_todo_core::sync::{self as core_sync, SyncMode};

use super::models::{SyncReport, SyncSettings};
use crate::state::db;

/// 读取同步设置：`webdav_password` / `sync_passphrase` 恒为空串，只给 `has_password` / `has_sync_passphrase`
pub fn get_sync_settings() -> Result<SyncSettings, String> {
    core_sync::get_settings(db()?)
}

/// 保存同步设置：密码 / 口令为空 = 保留原值，`clear_*` = 清空；换服务器或账号时 core 清掉同步基准
pub fn save_sync_settings(settings: SyncSettings) -> Result<(), String> {
    core_sync::save_settings(db()?, &settings)
}

/// 测试连接；`password` 为空时用已保存的密码
pub fn test_webdav_connection(
    url: String,
    username: String,
    password: Option<String>,
) -> Result<bool, String> {
    core_sync::test_connection(
        db()?,
        &url,
        &username,
        password.as_deref().filter(|p| !p.is_empty()),
    )
}

pub enum SyncKind {
    /// 自动同步（每第 10 轮无条件 GET 一次）
    Auto,
    /// 手动同步（无条件 GET）
    Manual,
    /// 用云端覆盖本地
    ForcePull,
    /// 用本地覆盖云端
    ForcePush,
}

pub struct SyncOutcome {
    pub report: SyncReport,
    /// 本地数据或设置被改动：界面要重新读数据
    pub local_changed: bool,
    /// 清单被改动（新增 / 改名 / 删除）
    pub lists_changed: bool,
}

/// 执行一次同步（网络 + 数据库，阻塞）。同一时刻只允许一个：重入报 `同步正在进行中`
pub fn run_sync(kind: SyncKind) -> Result<SyncOutcome, String> {
    let mode = match kind {
        SyncKind::Auto => SyncMode::Smart { full: false },
        SyncKind::Manual => SyncMode::Smart { full: true },
        SyncKind::ForcePull => SyncMode::ForcePull,
        SyncKind::ForcePush => SyncMode::ForcePush,
    };
    let report = core_sync::run(db()?, mode)?;
    Ok(SyncOutcome {
        local_changed: report.local_changed(),
        lists_changed: report.lists_changed(),
        report,
    })
}
