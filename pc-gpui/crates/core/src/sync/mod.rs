//! WebDAV 同步（原 `commands/sync_cmd.rs`，10-02 全面优化 R1：契约 K1–K5、K7）。
//!
//! 对外入口：[`run`]（智能同步 / 强制拉取 / 强制推送，阻塞，内含单同步互斥）、[`get_settings`] /
//! [`save_settings`] / [`test_connection`]。原来的 `sync-completed` 事件改为返回值：调用方在
//! [`SyncReport::local_changed`] 时通知各窗口刷新，在 `settings_applied` 时刷新运行时偏好。
//! 契约见 `.trellis/spec/backend/sync-protocol.md`。
//!
//! 子模块拆分：
//! - `settings`：同步设置读写、敏感字段保护与连接测试
//! - `doc`：`SyncData` 编解码（gzip + 可选 E2EE）与 JSON 层面的合并 / 差异判定
//! - `images`：本地 ↔ WebDAV 有限并发图片下载与上传
//!
//! 一次"智能同步"（`run(db, SyncMode::Smart { .. })`，手动按钮 / 设置页"立即同步" / 自动同步定时器共用）：
//!
//! ```text
//! 互斥（同一时刻只允许一个同步，含强制拉取 / 推送）
//! 最多 4 轮：
//!   本地有未同步变更（local_seq ≠ synced_seq，或设置版本 > 基准里的 settingsUpdatedAt）、
//!   有图片没传完（或还没核对过）、手动同步（`full: true`）或每第 FULL_GET_EVERY 轮 → 无条件 GET；
//!   否则基准里有 ETag 时带 If-None-Match 的条件 GET，304 → 无变化，结束
//!     （不用 If-Modified-Since：nginx 按整秒比较，同一秒内的写入会被漏掉；
//!      nginx 的 ETag 也只到秒，同秒等长的改写同样 304，所以要定期无条件 GET 兜底）
//!   404 → 远端为空；200 → 解析（失败直接报错，绝不上传覆盖读不懂的远端）
//!   单事务合并：墓碑并集 → 墓碑应用到本地 → 记录级 LWW（平局保留本地）→ 远端设置（K3-5）；
//!     待办清单（`todoLists` / `listTombstones`，v31）同一套规则，被删清单的窗口记录随之清理
//!   下载远端列出、本地缺失的图片
//!   生成上传文档：本地 ∪ 远端（墓碑压制），保留远端的未知顶层键与本地无法识别的记录
//!   有图片没传完（或还没核对过）→ 先补传；补上的要写进文档的 images 清单，算作需要上传
//!   不需要上传（无本地变更且文档与远端等价）→ 记基准，结束
//!   先传缺失图片，再条件 PUT（知道 ETag → If-Match: "<opaque>"，否则不带条件；
//!   绝不发 If-Unmodified-Since：Apache 拿亚秒 mtime 比较，永远 412）
//!     成功 → 记基准（PUT 响应的 ETag，缺失时依次 HEAD、PROPFIND Depth 0）、synced_seq、
//!            设置基准，结束
//!     412 → 等待 ≥1.1s（Apache 刚写完的一秒内只给弱 ETag，If-Match 必然 412）后
//!           下一轮无条件 GET + 合并；404 / 409 → 建目录后重试
//! 4 轮都冲突 → 报错
//! ```
//!
//! 基准（`webdav_remote_etag` / `webdav_last_modified` / `webdav_synced_settings_at`）只在
//! "远端内容已完整合并且本地没有需要上传的东西"或"上传成功"之后才落库：永远不会把一个
//! 没合并过的 GET 记成基准（A2 / A4）。条件请求只用 ETag；Last-Modified 只作记录。
//!
//! 图片没传上去不影响文档同步，但 `synced_seq` 随之追平，之后没有本地变更就不会再走到上传图片那一步，所以另记一个
//! 设备本地的标记 `webdav_images_pending`：开始传之前先落下（中途被杀也能补上），收尾时与 `synced_seq` 同一事务里
//! 按实际结果改写；没有遗留时每次同步不多发请求、不扫图片目录。键不存在 = 还没核对过（没有这个标记的旧版本可能已经
//! 漏传过图片），同样核对一次，之后就有确定值了。
//!
//! 删除通过墓碑传播；正常同步里没有"缺席即删除"。手动导入走 [`crate::data::import_json`]。

mod doc;
mod images;
mod settings;

#[cfg(test)]
pub(crate) use doc::decode_sync_doc;
pub(crate) use doc::decode_sync_doc_with_passphrase;
pub use doc::SyncData;
use doc::{build_sync_doc, doc_differs, iso_now, DocMode, LocalState};
#[cfg(test)]
use doc::{gzip_compress, gzip_decompress};

use images::ImageTransfer;
#[cfg(test)]
use images::REMOTE_IMAGES_DIR;

pub use settings::{get_settings, save_settings, test_connection, SyncSettings};
use settings::{
    load_connection, KEY_IMAGES_PENDING, KEY_LAST_MODIFIED, KEY_LAST_SYNC_AT, KEY_REMOTE_ETAG,
    KEY_SYNCED_SETTINGS_AT,
};

use crate::data::{adopt_settings_json, read_app_settings, settings_version};
use crate::db::paths;
use crate::db::settings_kv::{
    get_bool_setting, get_setting, get_setting_or, set_bool_setting, set_setting,
};
use crate::db::sync_store::{self, MergeStats};
use crate::db::time::now_local;
use crate::db::Database;
use crate::services::webdav::{
    choose_put_precondition, GetOutcome, Precondition, PropMeta, PutOutcome, RemoteVersion,
    WebDavClient,
};
use crate::window_prefs;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// 一次同步里 GET → 合并 → PUT 的最大轮数（412 重试上限）
const MAX_ATTEMPTS: usize = 4;

/// 每隔这么多轮智能同步做一次无条件 GET（与 cloud 的 `FULL_PULL_EVERY` 同一规则）。
///
/// nginx dav 的 ETag 是 `"<mtime 秒十六进制>-<大小十六进制>"`：另一写入方在本机记下基准的同一秒内
/// 改写了 sync-data、且压缩后大小恰好不变（等长的标题修改、象限 1→2 ……）时 ETag 不变，
/// 带 `If-None-Match` 的条件 GET 得到 304，这次修改要等到下一次有人写入才会被看到。
/// 自动同步每 10 轮无条件 GET 一次兜底（盲区最多延迟 10 个周期）；手动同步（`full: true`）每次都无条件 GET。
pub const FULL_GET_EVERY: u32 = 10;

/// 412 之后、下一轮 GET 之前的等待时间。Apache mod_dav 在文件写入后约 1 秒内只给弱 ETag，
/// 这期间 `If-Match` 一定 412；等过这一秒再取到的就是可以强匹配的 ETag。
const CONFLICT_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(1100);

const REMOTE_DIR: &str = "/mini-todo";
const SYNC_DATA_FILE: &str = "/mini-todo/sync-data.json.gz";

// ============================================================================
// 同步结果（K7）
// ============================================================================

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    /// 两边都没有变化
    #[default]
    NoChanges,
    /// 只有远端变化落到了本地
    Pulled,
    /// 只有本地变化推到了远端
    Pushed,
    /// 双向都有
    Merged,
}

/// 一次同步的结果（原 `sync-completed` 事件的 payload）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub status: SyncStatus,
    /// 本次同步完成时间（ISO 8601 带偏移，元信息）
    pub last_sync_at: String,
    pub todos_inserted: u32,
    pub todos_updated: u32,
    pub todos_deleted: u32,
    pub subtasks_inserted: u32,
    pub subtasks_updated: u32,
    pub subtasks_deleted: u32,
    /// 待办清单（v31）：清单新增 / 删除时 app 开 / 关对应的清单窗口
    pub lists_inserted: u32,
    pub lists_updated: u32,
    pub lists_deleted: u32,
    /// 无法识别 / 无法落库而跳过的远端记录（含清单；不会被当作删除）
    pub records_skipped: u32,
    pub images_uploaded: u32,
    pub images_downloaded: u32,
    pub settings_applied: bool,
}

impl SyncReport {
    fn add_merge(&mut self, stats: &MergeStats, settings_applied: bool) {
        self.todos_inserted += stats.todos_inserted;
        self.todos_updated += stats.todos_updated;
        self.todos_deleted += stats.todos_deleted;
        self.subtasks_inserted += stats.subtasks_inserted;
        self.subtasks_updated += stats.subtasks_updated;
        self.subtasks_deleted += stats.subtasks_deleted;
        self.lists_inserted += stats.lists_inserted;
        self.lists_updated += stats.lists_updated;
        self.lists_deleted += stats.lists_deleted;
        // 412 重试会把同一份远端再合并一遍，跳过数取最后一次
        self.records_skipped = stats.records_skipped;
        self.settings_applied |= settings_applied;
    }

    /// 清单是否被改动（新增 / 改名 / 删除）：app 据此重新读清单、开 / 关清单窗口
    pub fn lists_changed(&self) -> bool {
        self.lists_inserted + self.lists_updated + self.lists_deleted > 0
    }

    /// 本地数据或设置是否被改动（决定是否通知各窗口刷新，原来据此 emit `sync-completed`）
    pub fn local_changed(&self) -> bool {
        self.todos_inserted
            + self.todos_updated
            + self.todos_deleted
            + self.subtasks_inserted
            + self.subtasks_updated
            + self.subtasks_deleted
            > 0
            || self.lists_changed()
            || self.settings_applied
    }

    fn finalize(&mut self, pushed: bool, last_sync_at: String, images: &ImageTransfer<'_>) {
        self.images_uploaded = images.uploaded;
        self.images_downloaded = images.downloaded;
        let pulled = self.local_changed() || self.images_downloaded > 0;
        self.status = match (pulled, pushed) {
            (false, false) => SyncStatus::NoChanges,
            (true, false) => SyncStatus::Pulled,
            (false, true) => SyncStatus::Pushed,
            (true, true) => SyncStatus::Merged,
        };
        self.last_sync_at = last_sync_at;
    }
}

// ============================================================================
// 命令
// ============================================================================

static SYNC_RUNNING: AtomicBool = AtomicBool::new(false);

/// 进程内智能同步的轮次计数（拿到同步互斥后加一，第一轮为 1）
static SMART_SYNC_ROUNDS: AtomicU32 = AtomicU32::new(0);

/// 第 `round` 轮（从 1 起）智能同步是否做无条件 GET（同 cloud `is_full_pull_round`）
fn is_full_get_round(round: u32) -> bool {
    round > 0 && round.is_multiple_of(FULL_GET_EVERY)
}

/// 这一轮是否无条件 GET：调用方明确要求（手动同步传 `full: true`）或轮到兜底轮
fn wants_full_get(requested: Option<bool>, round: u32) -> bool {
    requested == Some(true) || is_full_get_round(round)
}

/// 同步互斥：同一时刻只允许一个同步（含强制拉取 / 推送），重入直接报错
struct SyncGuard;

impl SyncGuard {
    fn acquire() -> Result<Self, String> {
        SYNC_RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| SyncGuard)
            .map_err(|_| "同步正在进行中".to_string())
    }
}

impl Drop for SyncGuard {
    fn drop(&mut self) {
        SYNC_RUNNING.store(false, Ordering::Release);
    }
}

/// 同步方式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    /// 智能同步（K4，原 `webdav_sync`）：手动同步、设置页"立即同步"、自动同步定时器共用。
    ///
    /// `full: true`（标题栏同步按钮、设置页"立即同步"）：本轮第一次 GET 不带 `If-None-Match`，
    /// 绕开 nginx 秒级 ETag 的盲区（见 [`FULL_GET_EVERY`]）；自动同步传 false，每第 10 轮自动无条件一次。
    Smart { full: bool },
    /// 用云端覆盖本地（原 `webdav_force_pull`）：删除本地独有的待办 / 子任务（不生成墓碑），应用远端设置
    /// （设备相关键除外）。远端不存在时报错。
    ForcePull,
    /// 用本地覆盖云端（原 `webdav_force_push`）：为远端独有的待办 / 子任务生成墓碑，条件 PUT 本地数据。
    ForcePush,
}

/// 执行一次同步（阻塞：网络 + 数据库，放后台线程执行；不能在 tokio runtime 上下文里调用）。
///
/// 同一时刻只允许一个同步（含强制拉取 / 推送）：已有同步在跑时立即返回 `Err("同步正在进行中")`。
/// 返回后调用方：[`SyncReport::local_changed`] → 通知各窗口刷新（原 `sync-completed` 事件）；
/// `settings_applied` → 重新读取运行时偏好（原 `reload_runtime_prefs`）。
pub fn run(db: &Database, mode: SyncMode) -> Result<SyncReport, String> {
    let _guard = SyncGuard::acquire()?;
    run_sync_blocking(db, mode)
}

fn run_sync_blocking(db: &Database, mode: SyncMode) -> Result<SyncReport, String> {
    let config = load_connection(db)?;
    let client = WebDavClient::new(&config.url, &config.username, &config.password)?;
    let engine = SyncEngine {
        db,
        client: &client,
        images_dir: paths::images_dir(),
        device_id: config.device_id,
        retry_delay: CONFLICT_RETRY_DELAY,
        sync_passphrase: config.sync_passphrase,
    };
    let report = match mode {
        SyncMode::Smart { full } => {
            let round = SMART_SYNC_ROUNDS
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1);
            engine.sync(wants_full_get(Some(full), round))
        }
        SyncMode::ForcePull => engine.force_pull(),
        SyncMode::ForcePush => engine.force_push(),
    }?;
    // 远端设置改写了 top_on_wake / auto_hide_enabled 等时（report.settings_applied），
    // 由调用方刷新运行时偏好：core 不持有窗口状态
    Ok(report)
}

// ============================================================================
// 同步引擎
// ============================================================================

/// 同步开始前的本地状态
struct PreState {
    local_seq: i64,
    synced_seq: i64,
    /// 本地设置版本（参与同步的设置键的 max(updated_at)）
    settings_version: String,
    /// 基准版本里的 settingsUpdatedAt
    synced_settings_at: String,
    base: RemoteVersion,
    /// 从未与当前远端成功同步过（新设备 / 换了服务器）：远端设置优先
    first_sync: bool,
    /// 之前有图片没传完，或还没核对过（[`KEY_IMAGES_PENDING`]）
    images_pending: bool,
}

impl PreState {
    fn dirty(&self) -> bool {
        self.local_seq != self.synced_seq || self.settings_version > self.synced_settings_at
    }
}

/// 上传后补基准用的远端版本探测（HEAD / PROPFIND Depth 0）
type VersionProbe = fn(&WebDavClient, &str) -> Result<Option<PropMeta>, String>;

enum PushResult {
    Done(RemoteVersion),
    Conflict,
}

struct SyncEngine<'a> {
    db: &'a Database,
    client: &'a WebDavClient,
    images_dir: PathBuf,
    device_id: String,
    /// 412 之后的等待时间（生产环境为 [`CONFLICT_RETRY_DELAY`]）
    retry_delay: std::time::Duration,
    /// 可选：端到端加密口令
    sync_passphrase: Option<String>,
}

impl SyncEngine<'_> {
    fn read_pre_state(&self) -> Result<PreState, String> {
        self.db
            .with_connection(|conn| {
                let non_empty = |key: &str| -> rusqlite::Result<Option<String>> {
                    Ok(get_setting(conn, key)?.filter(|s| !s.trim().is_empty()))
                };
                let synced_settings_at = get_setting_or(conn, KEY_SYNCED_SETTINGS_AT, "");
                let last_sync_at = get_setting_or(conn, KEY_LAST_SYNC_AT, "");
                Ok(PreState {
                    local_seq: sync_store::local_seq(conn)?,
                    synced_seq: sync_store::synced_seq(conn)?,
                    settings_version: settings_version(conn)?.unwrap_or_default(),
                    first_sync: last_sync_at.is_empty() && synced_settings_at.is_empty(),
                    images_pending: get_bool_setting(conn, KEY_IMAGES_PENDING, true),
                    synced_settings_at,
                    base: RemoteVersion {
                        etag: non_empty(KEY_REMOTE_ETAG)?,
                        last_modified: non_empty(KEY_LAST_MODIFIED)?,
                    },
                })
            })
            .map_err(|e| format!("读取同步状态失败: {}", e))
    }

    /// 单事务合并远端记录（待办 / 子任务 / 清单）、墓碑与设置；被删掉的清单的窗口记录随之清理
    fn merge(
        &self,
        remote: &SyncData,
        first_sync: bool,
        cutoff: &str,
    ) -> Result<(MergeStats, bool), String> {
        let parsed = sync_store::parse_remote_todos(&remote.todos);
        let parsed_lists = remote
            .todo_lists
            .as_deref()
            .map(sync_store::parse_remote_lists);
        let list_tombstones = remote.list_tombstones.as_deref().unwrap_or(&[]);
        self.db
            .with_transaction(|tx| -> rusqlite::Result<(MergeStats, bool)> {
                let mut stats = sync_store::merge_remote(tx, &parsed, &remote.tombstones, cutoff)?;
                stats.absorb(sync_store::merge_remote_lists(
                    tx,
                    parsed_lists.as_deref(),
                    list_tombstones,
                )?);
                window_prefs::prune_orphans(tx)?;
                let applied = apply_remote_settings_if_newer(tx, remote, first_sync)?;
                Ok((stats, applied))
            })
            .map_err(|e| format!("合并远端数据失败: {}", e))
    }

    fn snapshot(&self, cutoff: &str) -> Result<LocalState, String> {
        self.db
            .with_connection(|conn| {
                Ok(LocalState {
                    records: sync_store::local_records(conn, cutoff)?,
                    settings: read_app_settings(conn),
                    settings_version: settings_version(conn)?,
                })
            })
            .map_err(|e| format!("读取本地数据失败: {}", e))
    }

    /// 上传远端缺的图片（一次同步只做一次）；真的有要传的就先落下"没传完"标记
    fn upload_images(&self, images: &mut ImageTransfer<'_>) {
        images.upload_missing(
            || crate::todo::referenced_image_names(self.db),
            || {
                let marked = self
                    .db
                    .with_connection(|conn| set_bool_setting(conn, KEY_IMAGES_PENDING, true));
                if let Err(e) = marked {
                    log::warn!("[sync] 记录待上传图片标记失败: {}", e);
                }
            },
        );
    }

    /// 同步成功收尾：记基准、synced_seq、设置基准、同步时间，清理过期的待办 / 子任务墓碑
    /// （清单墓碑永不过期，契约 §13-10）。`images_pending`：图片是否没传完，`None` = 本次没核对过，标记保持原样
    fn finish(
        &self,
        base: &RemoteVersion,
        synced_seq: i64,
        synced_settings_at: &str,
        cutoff: &str,
        images_pending: Option<bool>,
    ) -> Result<String, String> {
        let at = iso_now();
        self.db
            .with_transaction(|tx| -> rusqlite::Result<()> {
                set_setting(tx, KEY_REMOTE_ETAG, base.etag.as_deref().unwrap_or(""))?;
                set_setting(
                    tx,
                    KEY_LAST_MODIFIED,
                    base.last_modified.as_deref().unwrap_or(""),
                )?;
                set_setting(tx, KEY_SYNCED_SETTINGS_AT, synced_settings_at)?;
                set_setting(tx, KEY_LAST_SYNC_AT, &at)?;
                sync_store::set_synced_seq(tx, synced_seq)?;
                if let Some(pending) = images_pending {
                    set_bool_setting(tx, KEY_IMAGES_PENDING, pending)?;
                }
                sync_store::purge_tombstones_before(tx, cutoff)?;
                Ok(())
            })
            .map_err(|e| format!("保存同步状态失败: {}", e))?;
        Ok(at)
    }

    /// gzip（若配置口令则再端到端加密）+ 条件 PUT；父目录不存在时建目录重试一次；响应没带 ETag 时 HEAD / PROPFIND 补齐
    fn put_doc(&self, doc: &SyncData, precondition: &Precondition) -> Result<PushResult, String> {
        let json = serde_json::to_vec(doc).map_err(|e| format!("序列化同步数据失败: {}", e))?;
        let gzipped = doc::gzip_compress(&json)?;
        let (body, content_type) = match self.sync_passphrase.as_deref().filter(|p| !p.is_empty()) {
            Some(pass) => (
                bytes::Bytes::from(mini_todo_protocol::crypto::encrypt(&gzipped, pass)?),
                "application/octet-stream",
            ),
            None => (bytes::Bytes::from(gzipped), "application/gzip"),
        };
        let len = body.len() as u64;

        let mut outcome =
            self.client
                .put(SYNC_DATA_FILE, body.clone(), content_type, precondition)?;
        if outcome == PutOutcome::ParentMissing {
            self.client.ensure_dir(REMOTE_DIR)?;
            outcome = self
                .client
                .put(SYNC_DATA_FILE, body, content_type, precondition)?;
        }
        match outcome {
            PutOutcome::Ok(version) if version.etag.is_some() => Ok(PushResult::Done(version)),
            PutOutcome::Ok(version) => Ok(PushResult::Done(self.version_after_put(len, version))),
            PutOutcome::PreconditionFailed => Ok(PushResult::Conflict),
            PutOutcome::ParentMissing => Err("上传失败：无法创建远端目录 /mini-todo".to_string()),
        }
    }

    /// PUT 响应没带 ETag 时补基准：先 HEAD（nginx dav 只有 HEAD / GET 给 ETag，PROPFIND 没有
    /// getetag），HEAD 也没有 ETag 再 PROPFIND Depth 0（Apache 的 getetag 是强 ETag）。
    /// 大小对不上说明期间被别人写过，宁可不记基准（下次完整 GET 一次）也不记错。
    /// Last-Modified 一并记下，但只作记录，不用于条件请求。
    fn version_after_put(&self, uploaded_len: u64, from_put: RemoteVersion) -> RemoteVersion {
        let mut last_modified = from_put.last_modified;
        let probes: [(&str, VersionProbe); 2] = [
            ("HEAD", WebDavClient::head_meta),
            ("PROPFIND", WebDavClient::propfind_meta),
        ];
        for (name, probe) in probes {
            match probe(self.client, SYNC_DATA_FILE) {
                Ok(Some(meta)) => {
                    if meta.content_length.is_some_and(|len| len != uploaded_len) {
                        log::warn!("[sync] 上传后远端大小不符（期间被其它设备写入），本次不记基准");
                        return RemoteVersion::default();
                    }
                    if meta.version.last_modified.is_some() {
                        last_modified = meta.version.last_modified;
                    }
                    if meta.version.etag.is_some() {
                        return RemoteVersion {
                            etag: meta.version.etag,
                            last_modified,
                        };
                    }
                }
                Ok(None) => {
                    log::warn!("[sync] 上传后 {} 查不到远端文件，本次不记基准", name);
                    return RemoteVersion::default();
                }
                Err(e) => log::warn!("[sync] 上传后 {} 查询远端版本失败: {}", name, e),
            }
        }
        // 拿不到 ETag：下次同步做一次无条件 GET（Last-Modified 不参与条件请求）
        RemoteVersion {
            etag: None,
            last_modified,
        }
    }

    /// 412 之后等一会儿再重新 GET：Apache 刚写完的一秒内只给弱 ETag，立刻重试必然再 412。
    /// 最后一轮之后不等（马上报错）。
    fn wait_before_retry(&self, attempt: usize) {
        if attempt + 1 < MAX_ATTEMPTS {
            std::thread::sleep(self.retry_delay);
        }
    }

    /// 智能同步（K4）。`full`：第一次 GET 也不带条件（手动同步 / 兜底轮）
    fn sync(&self, full: bool) -> Result<SyncReport, String> {
        let mut report = SyncReport::default();
        let mut images = ImageTransfer::new(self.client, &self.images_dir);

        for attempt in 0..MAX_ATTEMPTS {
            let pre = self.read_pre_state()?;
            let dirty = pre.dirty();
            let cutoff = sync_store::retention_cutoff();

            // 本地有变更时反正要拿到远端全文来合并，直接无条件 GET；手动同步 / 兜底轮也无条件。
            // 有图片要补传时同样：补上之后要更新远端文档的 images 清单，得先有全文
            let conditional =
                (!full && !dirty && !pre.images_pending && attempt == 0 && pre.base.etag.is_some())
                    .then_some(&pre.base);
            let (remote, version, remote_encrypted) = match self
                .client
                .get(SYNC_DATA_FILE, conditional)?
            {
                GetOutcome::NotModified => {
                    let at = self.finish(
                        &pre.base,
                        pre.local_seq,
                        &pre.synced_settings_at,
                        &cutoff,
                        images.upload_pending,
                    )?;
                    report.finalize(false, at, &images);
                    return Ok(report);
                }
                GetOutcome::NotFound => (None, RemoteVersion::default(), false),
                GetOutcome::Found { body, version } => {
                    let enc = mini_todo_protocol::crypto::is_encrypted(&body);
                    let doc =
                        decode_sync_doc_with_passphrase(&body, self.sync_passphrase.as_deref())?;
                    (Some(doc), version, enc)
                }
            };

            if let Some(remote) = &remote {
                let (stats, settings_applied) = self.merge(remote, pre.first_sync, &cutoff)?;
                report.add_merge(&stats, settings_applied);
                images.download_missing(&remote.images, || {
                    crate::todo::referenced_image_names(self.db)
                });
            }

            let local = self.snapshot(&cutoff)?;
            let mut doc = build_sync_doc(
                &local,
                remote.as_ref(),
                DocMode::Merge,
                &self.device_id,
                &cutoff,
            );
            let want_encrypted = self
                .sync_passphrase
                .as_deref()
                .is_some_and(|p| !p.is_empty());
            let format_changed = want_encrypted != remote_encrypted;
            if pre.images_pending {
                self.upload_images(&mut images);
            }
            let need_upload = match &remote {
                None => true,
                Some(r) => {
                    dirty
                        || format_changed
                        || images.needs_doc_upload(r)
                        || doc_differs(&doc, r, &cutoff)
                }
            };

            if !need_upload {
                let synced_settings_at = remote
                    .as_ref()
                    .and_then(|r| r.settings_updated_at.clone())
                    .unwrap_or_default();
                let at = self.finish(
                    &version,
                    local.records.seq,
                    &synced_settings_at,
                    &cutoff,
                    images.upload_pending,
                )?;
                report.finalize(false, at, &images);
                return Ok(report);
            }

            // K5：先传缺失且被引用的本地图片，再传 sync-data
            self.upload_images(&mut images);
            doc.images = images.merged_list(remote.as_ref());

            let precondition = if remote.is_some() {
                choose_put_precondition(&version)
            } else {
                Precondition::None
            };
            match self.put_doc(&doc, &precondition)? {
                PushResult::Done(new_version) => {
                    let at = self.finish(
                        &new_version,
                        local.records.seq,
                        doc.settings_updated_at.as_deref().unwrap_or(""),
                        &cutoff,
                        images.upload_pending,
                    )?;
                    report.finalize(true, at, &images);
                    return Ok(report);
                }
                PushResult::Conflict => {
                    log::warn!(
                        "[sync] 远端在合并期间被其它设备修改（412），重新合并（第 {} 次）",
                        attempt + 1
                    );
                    self.wait_before_retry(attempt);
                }
            }
        }
        Err(format!(
            "同步失败：远端在连续 {} 次尝试中都被其它设备同时修改，请稍后重试",
            MAX_ATTEMPTS
        ))
    }

    /// 强制拉取（K7）：本地 = 远端
    fn force_pull(&self) -> Result<SyncReport, String> {
        let mut report = SyncReport::default();
        let cutoff = sync_store::retention_cutoff();
        let (remote, version) = match self.client.get(SYNC_DATA_FILE, None)? {
            GetOutcome::Found { body, version } => (
                decode_sync_doc_with_passphrase(&body, self.sync_passphrase.as_deref())?,
                version,
            ),
            GetOutcome::NotFound => {
                return Err("远端还没有同步数据，无法用云端覆盖本地".to_string())
            }
            GetOutcome::NotModified => return Err("远端返回了意外的 304".to_string()),
        };

        let parsed = sync_store::parse_remote_todos(&remote.todos);
        let parsed_lists = remote
            .todo_lists
            .as_deref()
            .map(sync_store::parse_remote_lists);
        let list_tombstones = remote.list_tombstones.as_deref().unwrap_or(&[]);
        let (stats, settings_applied, seq) = self
            .db
            .with_transaction(|tx| -> rusqlite::Result<(MergeStats, bool, i64)> {
                let mut stats =
                    sync_store::force_pull_replace(tx, &parsed, &remote.tombstones, &cutoff)?;
                stats.absorb(sync_store::force_pull_replace_lists(
                    tx,
                    parsed_lists.as_deref(),
                    list_tombstones,
                )?);
                window_prefs::prune_orphans(tx)?;
                // 没有 settingsUpdatedAt 的 settings（旧版写入方 / cloud 占位）不应用
                let applied = match (
                    remote.settings_updated_at.as_deref(),
                    remote.settings.as_object(),
                ) {
                    (Some(at), Some(obj)) => adopt_settings_json(tx, obj, at)?,
                    _ => false,
                };
                Ok((stats, applied, sync_store::local_seq(tx)?))
            })
            .map_err(|e| format!("用云端覆盖本地失败: {}", e))?;
        report.add_merge(&stats, settings_applied);

        let mut images = ImageTransfer::new(self.client, &self.images_dir);
        images.download_missing(&remote.images, || {
            crate::todo::referenced_image_names(self.db)
        });

        let synced_settings_at = remote.settings_updated_at.clone().unwrap_or_default();
        // 强制拉取不传图片（没核对过，`None`）：之前的遗留留给下一次智能同步
        let at = self.finish(
            &version,
            seq,
            &synced_settings_at,
            &cutoff,
            images.upload_pending,
        )?;
        report.finalize(false, at, &images);
        Ok(report)
    }

    /// 强制推送（K7）：远端 = 本地
    fn force_push(&self) -> Result<SyncReport, String> {
        let mut report = SyncReport::default();
        let mut images = ImageTransfer::new(self.client, &self.images_dir);

        for attempt in 0..MAX_ATTEMPTS {
            let cutoff = sync_store::retention_cutoff();
            let (remote, version) = match self.client.get(SYNC_DATA_FILE, None)? {
                GetOutcome::Found { body, version } => {
                    match decode_sync_doc_with_passphrase(&body, self.sync_passphrase.as_deref()) {
                        Ok(doc) => (Some(doc), version),
                        Err(e) => {
                            // 用户明确要求用本地覆盖：看不懂的远端也直接覆盖
                            log::warn!(
                                "[sync] 强制推送：远端数据无法识别，将被本地数据覆盖: {}",
                                e
                            );
                            (None, version)
                        }
                    }
                }
                GetOutcome::NotFound => (None, RemoteVersion::default()),
                GetOutcome::NotModified => return Err("远端返回了意外的 304".to_string()),
            };

            if let Some(r) = &remote {
                let now = now_local();
                self.db
                    .with_transaction(|tx| -> rusqlite::Result<()> {
                        sync_store::force_push_prepare(tx, &r.todos, &r.tombstones, &now)?;
                        sync_store::force_push_prepare_lists(
                            tx,
                            r.todo_lists.as_deref(),
                            r.list_tombstones.as_deref().unwrap_or(&[]),
                            &now,
                        )?;
                        Ok(())
                    })
                    .map_err(|e: rusqlite::Error| format!("准备强制推送失败: {}", e))?;
            }

            let local = self.snapshot(&cutoff)?;
            let mut doc = build_sync_doc(
                &local,
                remote.as_ref(),
                DocMode::ForcePush,
                &self.device_id,
                &cutoff,
            );
            self.upload_images(&mut images);
            doc.images = images.merged_list(remote.as_ref());

            let precondition = choose_put_precondition(&version);
            match self.put_doc(&doc, &precondition)? {
                PushResult::Done(new_version) => {
                    let at = self.finish(
                        &new_version,
                        local.records.seq,
                        doc.settings_updated_at.as_deref().unwrap_or(""),
                        &cutoff,
                        images.upload_pending,
                    )?;
                    report.finalize(true, at, &images);
                    return Ok(report);
                }
                PushResult::Conflict => {
                    log::warn!("[sync] 强制推送遇到 412，重试（第 {} 次）", attempt + 1);
                    self.wait_before_retry(attempt);
                }
            }
        }
        Err(format!(
            "强制推送失败：远端在连续 {} 次尝试中都被其它设备同时修改，请稍后重试",
            MAX_ATTEMPTS
        ))
    }
}

/// K3-5：远端 settingsUpdatedAt 存在且比本地设置版本新（或本机首次同步）时应用远端设置
fn apply_remote_settings_if_newer(
    conn: &rusqlite::Connection,
    remote: &SyncData,
    first_sync: bool,
) -> rusqlite::Result<bool> {
    let (Some(remote_at), Some(obj)) = (
        remote.settings_updated_at.as_deref(),
        remote.settings.as_object(),
    ) else {
        return Ok(false);
    };
    if first_sync {
        let changed = adopt_settings_json(conn, obj, remote_at)?;
        // 本机设置此刻就是远端这个版本：同一事务里记下设置基准，"首次同步"到此为止。
        // 否则这次同步若在上传前失败（412 用尽、网络中断），下一次仍按首次同步无条件采用远端
        // 设置，把用户在两次同步之间改过的设置悄悄覆盖掉
        set_setting(conn, KEY_SYNCED_SETTINGS_AT, remote_at)?;
        return Ok(changed);
    }
    let local_at = settings_version(conn)?.unwrap_or_default();
    if remote_at > local_at.as_str() {
        adopt_settings_json(conn, obj, remote_at)
    } else {
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
