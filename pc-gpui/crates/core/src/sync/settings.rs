//! WebDAV 同步设置读写与连接测试（`get_sync_settings` / `save_sync_settings` / `webdav_test_connection`）。

use crate::db::settings_kv::{
    get_bool_setting, get_setting, get_setting_or, set_bool_setting, set_setting,
};
use crate::db::sync_store;
use crate::db::Database;
use crate::services::secret;
use crate::services::webdav::WebDavClient;
use serde::{Deserialize, Serialize};

pub(super) const KEY_URL: &str = "webdav_url";
pub(super) const KEY_USERNAME: &str = "webdav_username";
pub(super) const KEY_PASSWORD: &str = "webdav_password";
pub(super) const KEY_SYNC_PASSPHRASE: &str = "webdav_sync_passphrase";
pub(super) const KEY_AUTO_SYNC: &str = "webdav_auto_sync";
pub(super) const KEY_SYNC_INTERVAL: &str = "webdav_sync_interval";
pub(super) const KEY_LAST_SYNC_AT: &str = "webdav_last_sync_at";
pub(super) const KEY_DEVICE_ID: &str = "webdav_device_id";
pub(super) const KEY_REMOTE_ETAG: &str = "webdav_remote_etag";
pub(super) const KEY_LAST_MODIFIED: &str = "webdav_last_modified";
pub(super) const KEY_SYNCED_SETTINGS_AT: &str = "webdav_synced_settings_at";
/// 有图片没能确认已经在远端（上传失败、中途被杀、检查失败、换了服务器）：之后每次智能同步都再核对、补传一次，
/// 直到全部传完，写成 false。设备本地状态，不同步、不导出。
///
/// 没有迁移：键不存在 = 还没核对过，按有遗留处理——没有这个标记的旧版本可能已经漏传过图片，升级后第一次智能同步补上
pub(super) const KEY_IMAGES_PENDING: &str = "webdav_images_pending";

fn default_sync_interval() -> i32 {
    15
}

/// 同步设置。
///
/// - 读取（[`get_settings`]）：`webdav_password` 恒为空串，明文密码不离开 core；`has_password` 表示已保存过密码
/// - 保存（[`save_settings`]）：`webdav_password` 为空表示保留已保存的密码；`clear_password: true` 显式清空。
///   `has_password` / `last_sync_at` / `device_id` 由 core 维护，保存时忽略
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSettings {
    #[serde(default)]
    pub webdav_url: String,
    #[serde(default)]
    pub webdav_username: String,
    #[serde(default)]
    pub webdav_password: String,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub auto_sync: bool,
    #[serde(default = "default_sync_interval")]
    pub sync_interval: i32,
    #[serde(default)]
    pub last_sync_at: Option<String>,
    #[serde(default)]
    pub device_id: String,
    #[serde(default, skip_serializing)]
    pub clear_password: bool,
    /// 可选：端到端加密口令（读取时恒为空串；保存时非空则更新，空则保留原口令）
    #[serde(default)]
    pub sync_passphrase: String,
    #[serde(default)]
    pub has_sync_passphrase: bool,
    #[serde(default, skip_serializing)]
    pub clear_sync_passphrase: bool,
}

fn generate_device_id() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    format!("dev_{}", millis)
}

/// 读取设备 id，没有就生成并保存
pub(super) fn ensure_device_id(conn: &rusqlite::Connection) -> rusqlite::Result<String> {
    if let Some(id) = get_setting(conn, KEY_DEVICE_ID)?.filter(|s| !s.is_empty()) {
        return Ok(id);
    }
    let id = generate_device_id();
    set_setting(conn, KEY_DEVICE_ID, &id)?;
    Ok(id)
}

/// 读取同步设置（`get_sync_settings`）；设备 id 不存在时生成并保存
pub fn get_settings(db: &Database) -> Result<SyncSettings, String> {
    read_sync_settings(db)
}

pub(super) fn read_sync_settings(db: &Database) -> Result<SyncSettings, String> {
    db.with_connection(|conn| {
        Ok(SyncSettings {
            webdav_url: get_setting_or(conn, KEY_URL, ""),
            webdav_username: get_setting_or(conn, KEY_USERNAME, ""),
            webdav_password: String::new(),
            has_password: !get_setting_or(conn, KEY_PASSWORD, "").is_empty(),
            auto_sync: get_bool_setting(conn, KEY_AUTO_SYNC, false),
            sync_interval: get_setting(conn, KEY_SYNC_INTERVAL)?
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(default_sync_interval),
            last_sync_at: get_setting(conn, KEY_LAST_SYNC_AT)?.filter(|s| !s.is_empty()),
            device_id: ensure_device_id(conn)?,
            clear_password: false,
            sync_passphrase: String::new(),
            has_sync_passphrase: !get_setting_or(conn, KEY_SYNC_PASSPHRASE, "").is_empty(),
            clear_sync_passphrase: false,
        })
    })
    .map_err(|e| e.to_string())
}

/// 保存同步设置（`save_sync_settings`）。密码与加密口令：`clear_*` > 新值（Windows 上 DPAPI 加密）> 保留
/// （旧版明文顺手加密）；换了服务器 / 账号 / 加密口令时清掉同步基准，下次同步完整合并一次
pub fn save_settings(db: &Database, settings: &SyncSettings) -> Result<(), String> {
    save_sync_settings_inner(db, settings)
}

fn resolve_secret_update(
    stored: &str,
    incoming: &str,
    clear: bool,
) -> Result<Option<String>, String> {
    if clear {
        Ok(Some(String::new()))
    } else if !incoming.is_empty() {
        Ok(Some(secret::protect(incoming)?))
    } else if !stored.is_empty() && !secret::is_protected(stored) {
        match secret::protect(stored) {
            Ok(p) if p != stored => Ok(Some(p)),
            _ => Ok(None),
        }
    } else {
        Ok(None)
    }
}

pub(super) fn save_sync_settings_inner(
    db: &Database,
    settings: &SyncSettings,
) -> Result<(), String> {
    let url = settings.webdav_url.trim().to_string();
    let username = settings.webdav_username.clone();

    let (stored_password, stored_passphrase) = db
        .with_connection(|conn| {
            Ok((
                get_setting_or(conn, KEY_PASSWORD, ""),
                get_setting_or(conn, KEY_SYNC_PASSPHRASE, ""),
            ))
        })
        .map_err(|e: rusqlite::Error| e.to_string())?;
    let new_password = resolve_secret_update(
        &stored_password,
        &settings.webdav_password,
        settings.clear_password,
    )?;
    let new_passphrase = resolve_secret_update(
        &stored_passphrase,
        &settings.sync_passphrase,
        settings.clear_sync_passphrase,
    )?;
    let passphrase_changed = settings.clear_sync_passphrase || !settings.sync_passphrase.is_empty();
    let interval = settings.sync_interval.max(1);

    db.with_transaction(|tx| -> rusqlite::Result<()> {
        let old_url = get_setting_or(tx, KEY_URL, "");
        let old_username = get_setting_or(tx, KEY_USERNAME, "");

        set_setting(tx, KEY_URL, &url)?;
        set_setting(tx, KEY_USERNAME, &username)?;
        if let Some(password) = &new_password {
            set_setting(tx, KEY_PASSWORD, password)?;
        }
        if let Some(passphrase) = &new_passphrase {
            set_setting(tx, KEY_SYNC_PASSPHRASE, passphrase)?;
        }
        set_bool_setting(tx, KEY_AUTO_SYNC, settings.auto_sync)?;
        set_setting(tx, KEY_SYNC_INTERVAL, &interval.to_string())?;
        ensure_device_id(tx)?;

        // 换了服务器 / 账号：旧基准属于另一个远端，清掉，下次同步完整合并一次
        if old_url != url || old_username != username {
            for key in [
                KEY_REMOTE_ETAG,
                KEY_LAST_MODIFIED,
                KEY_SYNCED_SETTINGS_AT,
                KEY_LAST_SYNC_AT,
            ] {
                set_setting(tx, key, "")?;
            }
            sync_store::set_synced_seq(tx, 0)?;
            // 新的远端上有没有这些图片还不知道。只靠 synced_seq 归零不够：先做强制拉取会把它追平，而强制拉取不传图片
            set_bool_setting(tx, KEY_IMAGES_PENDING, true)?;
        } else if passphrase_changed {
            // 改了加密口令：清除 ETag 让下一次同步做无条件 GET，及时按新口令重写远端格式
            set_setting(tx, KEY_REMOTE_ETAG, "")?;
        }
        Ok(())
    })
    .map_err(|e| e.to_string())
}

pub(super) fn stored_password(db: &Database) -> Result<String, String> {
    let stored = db
        .with_connection(|conn| Ok(get_setting_or(conn, KEY_PASSWORD, "")))
        .map_err(|e: rusqlite::Error| e.to_string())?;
    secret::reveal(&stored)
}

/// 测试连接（`webdav_test_connection`）。`password` 为空 / 缺省时使用已保存的密码（界面拿不到明文密码）。
/// 阻塞（网络），放后台线程执行。
pub fn test_connection(
    db: &Database,
    url: &str,
    username: &str,
    password: Option<&str>,
) -> Result<bool, String> {
    let password = match password.filter(|p| !p.is_empty()) {
        Some(p) => p.to_string(),
        None => stored_password(db)?,
    };
    WebDavClient::new(url, username, &password)?.test_connection()
}

pub(super) struct ConnectionConfig {
    pub url: String,
    pub username: String,
    pub password: String,
    pub sync_passphrase: Option<String>,
    pub device_id: String,
}

pub(super) fn load_connection(db: &Database) -> Result<ConnectionConfig, String> {
    let (url, username, stored_password, stored_passphrase, device_id) = db
        .with_connection(|conn| {
            Ok((
                get_setting_or(conn, KEY_URL, ""),
                get_setting_or(conn, KEY_USERNAME, ""),
                get_setting_or(conn, KEY_PASSWORD, ""),
                get_setting_or(conn, KEY_SYNC_PASSPHRASE, ""),
                ensure_device_id(conn)?,
            ))
        })
        .map_err(|e: rusqlite::Error| e.to_string())?;
    if url.trim().is_empty() {
        return Err("未配置 WebDAV 服务器".to_string());
    }
    let sync_passphrase = secret::reveal(&stored_passphrase)?;
    Ok(ConnectionConfig {
        url,
        username,
        password: secret::reveal(&stored_password)?,
        sync_passphrase: (!sync_passphrase.is_empty()).then_some(sync_passphrase),
        device_id,
    })
}
