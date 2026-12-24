//! 端到端同步场景测试：真实的 pull / push / 图片代码 + 进程内 mock WebDAV（`mock_dav`）。
//!
//! 全部是普通 `#[test]`：被测代码用 reqwest blocking，不能跑在 tokio runtime 线程里
//! （mock 服务自己跑在独立线程的 runtime 上）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono_tz::Tz;
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::api::{lists, todos};
use crate::config::Config;
use crate::db::repo::{self, meta_keys as mk};
use crate::db::Db;
use crate::model::{self, WriteMode};
use crate::sync::doc::{placeholder_settings, CLOUD_DEVICE_ID};
use crate::sync::mock_dav::{MockDav, XmlStyle};
use crate::sync::push::PRECONDITION_RETRY_DELAY;
use crate::sync::{gunzip, gzip, images, pull, push, SyncCtx, SYNC_DATA_FILE};
use crate::time::now_local_string;
use mini_todo_protocol::crypto;
use mini_todo_protocol::field_stamp::read_stamp;

struct Env {
    mock: MockDav,
    ctx: Arc<SyncCtx>,
    db: Db,
    _tmp: TempDir,
}

fn env(mock: MockDav) -> Env {
    env_with_passphrase(mock, None)
}

/// 同 `env`，`sync_passphrase` 配成 `passphrase`。
fn env_with_passphrase(mock: MockDav, passphrase: Option<&str>) -> Env {
    open_env(mock, TempDir::new().unwrap(), passphrase)
}

/// 停掉进程、改好 config.toml 的 `sync_passphrase` 再启动：同一个数据目录与 WebDAV。
fn restart(e: Env, passphrase: Option<&str>) -> Env {
    let Env {
        mock,
        ctx,
        db,
        _tmp: tmp,
    } = e;
    drop((ctx, db));
    open_env(mock, tmp, passphrase)
}

fn open_env(mock: MockDav, tmp: TempDir, passphrase: Option<&str>) -> Env {
    let data_dir = tmp.path().join("data");
    let images_dir = tmp.path().join("images");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&images_dir).unwrap();
    let mut cfg = Config::for_tests(
        "test-api-key-1234567890abcdef",
        data_dir.clone(),
        images_dir,
    );
    cfg.webdav_url = mock.base_url.clone();
    cfg.sync_passphrase = passphrase.map(str::to_string);
    let db = Db::open(&data_dir.join("data.db")).unwrap();
    let ctx = SyncCtx::new(Arc::new(cfg), db.clone());
    Env {
        mock,
        ctx,
        db,
        _tmp: tmp,
    }
}

fn tz() -> Tz {
    "Asia/Shanghai".parse().unwrap()
}

/// 规范格式的"现在 + offset 分钟"（墓碑必须落在 30 天保留期内，所以用相对时间）。
fn ts(offset_minutes: i64) -> String {
    (chrono::Utc::now() + chrono::TimeDelta::minutes(offset_minutes))
        .with_timezone(&tz())
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// PC 端形态的完整 todo 记录（字段与 `pc-gpui/crates/core/src/db/models.rs::Todo` 一致）。
fn pc_todo(id: i64, title: &str, updated_at: &str, subtasks: Vec<Value>) -> Value {
    json!({
        "id": id,
        "title": title,
        "description": null,
        "color": "#10B981",
        "quadrant": 4,
        "notifyAt": null,
        "notifyBefore": 0,
        "notified": false,
        "completed": false,
        "sortOrder": id,
        "startTime": null,
        "endTime": null,
        "createdAt": "2026-01-01 08:00:00",
        "updatedAt": updated_at,
        "repeatEnabled": false,
        "repeatType": null,
        "repeatInterval": 1,
        "repeatWeekdays": null,
        "repeatMonthDay": null,
        "subtasks": subtasks,
    })
}

fn pc_subtask(id: i64, parent_id: i64, title: &str, updated_at: &str) -> Value {
    json!({
        "id": id,
        "parentId": parent_id,
        "title": title,
        "content": null,
        "completed": false,
        "sortOrder": 0,
        "createdAt": "2026-01-01 08:00:00",
        "updatedAt": updated_at,
    })
}

/// 新版 PC 写出的文档（带 tombstones / settingsUpdatedAt）。
fn pc_doc(todos: Vec<Value>, tombstones: Vec<Value>) -> Value {
    json!({
        "version": "4.0",
        "deviceId": "dev_pc",
        "updatedAt": "2026-10-02T10:00:00+08:00",
        "todos": todos,
        "settings": {"isFixed": false, "windowPosition": null, "windowSize": null, "textTheme": "dark"},
        "settingsUpdatedAt": "2026-10-01 09:00:00",
        "images": [],
        "tombstones": tombstones,
    })
}

/// 与 API `POST /todos` 写路径相同的落库动作（upsert + 分配 seq + 标脏）。
fn api_create_todo(db: &Db, id: i64, title: &str) {
    let now = now_local_string(tz());
    let body = json!({
        "id": id, "title": title, "color": "#EF4444", "quadrant": 1, "completed": false,
        "notified": false, "notifyBefore": 0, "sortOrder": 0, "createdAt": now, "updatedAt": now
    });
    db.with_conn(|c| {
        repo::upsert_todo(c, &id.to_string(), &body.to_string(), &now).unwrap();
        repo::assign_seq(c, &id.to_string()).unwrap();
        repo::mark_dirty(c).unwrap();
    });
}

/// 与 API `DELETE /todos/:id` 写路径相同的落库动作（级联删除 + 墓碑 + 标脏）。
fn api_delete_todo(db: &Db, id: &str) {
    let now = now_local_string(tz());
    db.with_conn(|c| {
        let tx = c.transaction().unwrap();
        let subs: Vec<String> = repo::list_subtasks_for_todo(&tx, id)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert!(repo::delete_todo_cascade(&tx, id).unwrap());
        repo::add_tombstone(&tx, "todo", id, &now).unwrap();
        for s in subs {
            repo::add_tombstone(&tx, "subtask", &s, &now).unwrap();
        }
        repo::delete_seq(&tx, id).unwrap();
        repo::mark_dirty(&tx).unwrap();
        tx.commit().unwrap();
    });
}

fn todo_title(db: &Db, id: &str) -> Option<String> {
    db.with_conn(|c| {
        repo::get_todo(c, id).unwrap().map(|row| {
            serde_json::from_str::<Value>(&row.data_json).unwrap()["title"]
                .as_str()
                .unwrap()
                .to_string()
        })
    })
}

fn meta(db: &Db, key: &str) -> Option<String> {
    db.with_conn(|c| repo::get_meta(c, key)).unwrap()
}

fn is_dirty(db: &Db) -> bool {
    db.with_conn(|c| repo::is_dirty(c)).unwrap()
}

fn remote_ids(doc: &Value) -> Vec<i64> {
    let mut ids: Vec<i64> = doc["todos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_i64().unwrap())
        .collect();
    ids.sort();
    ids
}

fn remote_todo(doc: &Value, id: i64) -> Option<Value> {
    doc["todos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(id))
        .cloned()
}

fn has_tombstone(doc: &Value, entity_type: &str, id: i64) -> bool {
    doc["tombstones"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["entityType"] == json!(entity_type) && t["entityId"] == json!(id))
}

fn sync_data_calls(mock: &MockDav) -> Vec<(String, u16)> {
    mock.requests()
        .into_iter()
        .filter(|r| r.path == SYNC_DATA_FILE)
        .map(|r| (r.method, r.status))
        .collect()
}

/// 任何请求都不能带基于日期的前置条件（Apache 的 IUS 不可用，nginx 的 IMS 只有整秒精度）。
fn assert_no_date_preconditions(mock: &MockDav) {
    for r in mock.requests() {
        assert!(
            r.if_unmodified_since.is_none() && r.if_modified_since.is_none(),
            "{} {} 带了日期前置条件: {:?}",
            r.method,
            r.path,
            r
        );
    }
}

// =============================================================================
// K4：写前合并、基准、条件 PUT
// =============================================================================

/// 审查 A4 回归：push 先合并远端再上传，缓存 = 上传内容；基准取自 PUT 响应，
/// PUT 之后没有整包 GET；之后的 pull 304 不会让缓存停在旧版本。
#[test]
fn push_merges_remote_first_and_cache_matches_upload() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("A"));
    assert_eq!(
        meta(&e.db, mk::BASE_ETAG),
        e.mock.with(|s| s.etag_of(SYNC_DATA_FILE))
    );
    assert!(meta(&e.db, mk::BASE_LAST_MODIFIED).is_some());

    // PC 改了 1、新建了 2；与此同时 AI 通过云端 API 新建了 100
    e.mock.put_doc(&pc_doc(
        vec![
            pc_todo(1, "A-pc", "2026-10-01 11:00:00", vec![]),
            pc_todo(2, "B-pc", "2026-10-01 11:00:00", vec![]),
        ],
        vec![],
    ));
    let v2 = e.mock.with(|s| s.etag_of(SYNC_DATA_FILE));
    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();

    let report = push::push_once(&e.ctx).unwrap();
    assert!(report.pushed);
    assert!(report.dirty_cleared);
    assert_eq!(report.attempts, 1);
    assert!(!is_dirty(&e.db));

    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_ids(&remote), vec![1, 2, 100]);
    assert_eq!(remote_todo(&remote, 1).unwrap()["title"], json!("A-pc"));
    // 缓存已经合并了 PC 的修改（旧实现缓存停在 "A"，pull 随后永远 304）
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("A-pc"));
    assert_eq!(todo_title(&e.db, "2").as_deref(), Some("B-pc"));

    let reqs = e.mock.requests();
    let put_idx = reqs.iter().position(|r| r.method == "PUT").unwrap();
    assert_eq!(reqs[put_idx].if_match, v2, "PUT 用刚合并的版本做 If-Match");
    assert!(
        reqs[put_idx + 1..]
            .iter()
            .all(|r| r.method != "GET" && r.method != "PROPFIND"),
        "PUT 响应带了校验器，之后不该再有 GET / PROPFIND: {:?}",
        &reqs[put_idx + 1..]
    );
    assert_eq!(e.mock.count("MKCOL", ""), 0, "目录已存在时不 MKCOL");
    assert_eq!(
        meta(&e.db, mk::BASE_ETAG),
        e.mock.with(|s| s.etag_of(SYNC_DATA_FILE)),
        "基准 = 刚 PUT 的版本"
    );
    assert!(meta(&e.db, mk::LAST_PUSH_OK_AT).is_some());

    // 之后 pull：304，缓存不变
    e.mock.clear_log();
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(!r.changed);
    assert_eq!(sync_data_calls(&e.mock), vec![("GET".to_string(), 304)]);

    // PC 在云端上传的文档基础上再改：照常合并进来
    let mut pc_next = remote.clone();
    for t in pc_next["todos"].as_array_mut().unwrap() {
        if t["id"] == json!(1) {
            t["title"] = json!("A-pc2");
            t["updatedAt"] = json!("2026-10-01 12:00:00");
        }
    }
    e.mock.put_doc(&pc_next);
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(r.changed);
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("A-pc2"));
    assert_eq!(todo_title(&e.db, "100").as_deref(), Some("from AI"));
}

/// 另一个写入方在云端 GET 与 PUT 之间写入 → If-Match 412 → 无条件重新 GET → 合并 → 重试成功。
#[test]
fn concurrent_write_between_get_and_put_triggers_412_merge_and_retry() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    api_create_todo(&e.db, 100, "from AI");

    let pc_v2 = pc_doc(
        vec![
            pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
            pc_todo(2, "B-pc", "2026-10-01 11:00:00", vec![]),
        ],
        vec![],
    );
    e.mock
        .with(|s| s.before_put = Some(Box::new(move |s| s.write_doc(&pc_v2))));
    e.mock.clear_log();

    let t0 = Instant::now();
    let report = push::push_once(&e.ctx).unwrap();
    assert!(
        t0.elapsed() >= PRECONDITION_RETRY_DELAY,
        "412 之后至少等 {:?} 再重试",
        PRECONDITION_RETRY_DELAY
    );
    assert_eq!(report.attempts, 2);
    assert_eq!(
        sync_data_calls(&e.mock),
        vec![
            ("GET".to_string(), 304),
            ("PUT".to_string(), 412),
            ("GET".to_string(), 200),
            ("PUT".to_string(), 204),
        ]
    );
    let after_412_get = e
        .mock
        .requests()
        .into_iter()
        .filter(|r| r.method == "GET")
        .nth(1)
        .unwrap();
    assert!(
        after_412_get.if_none_match.is_none() && after_412_get.if_modified_since.is_none(),
        "412 之后必须无条件 GET"
    );
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_ids(&remote), vec![1, 2, 100]);
    assert_eq!(todo_title(&e.db, "2").as_deref(), Some("B-pc"));
    assert_no_date_preconditions(&e.mock);
}

/// Apache（e2e 实测）：写入后约 1 秒内 GET / HEAD 只给弱 ETag，`If-Match` 拿去掉 `W/`
/// 的值在这一秒内 412、1.1 秒后可以匹配；If-Unmodified-Since 不可用（亚秒级 mtime）。
/// 期望：GET 用 If-None-Match（弱 ETag 原样）→ 304；PUT If-Match "<opaque>" → 412 →
/// 等 1.1 秒 → 无条件 GET → 合并 → PUT 成功；PUT 响应没有 ETag → 一次 HEAD 取基准；
/// 全程没有 If-Unmodified-Since / If-Modified-Since。
#[test]
fn apache_weak_etag_window_412_is_retried_after_delay() {
    let e = env(MockDav::start_apache());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    e.mock.with(|s| s.touch(SYNC_DATA_FILE));
    pull::pull_once(&e.ctx).unwrap();
    let weak = meta(&e.db, mk::BASE_ETAG).unwrap();
    assert!(weak.starts_with("W/"), "刚写入的文件给弱 ETag: {}", weak);
    assert!(
        meta(&e.db, mk::BASE_LAST_MODIFIED).is_some(),
        "ETag 与 Last-Modified 一起存"
    );

    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    // 远端仍处于"刚写入"的一秒窗口内（PC 刚上传完）
    e.mock.with(|s| s.touch(SYNC_DATA_FILE));
    let t0 = Instant::now();
    let report = push::push_once(&e.ctx).unwrap();
    assert!(t0.elapsed() >= PRECONDITION_RETRY_DELAY);
    assert_eq!(report.attempts, 2);
    assert_eq!(
        sync_data_calls(&e.mock),
        vec![
            ("GET".to_string(), 304),
            ("PUT".to_string(), 412),
            ("GET".to_string(), 200),
            ("PUT".to_string(), 204),
            ("HEAD".to_string(), 200),
        ]
    );
    let reqs = e.mock.requests();
    assert_eq!(reqs[0].if_none_match.as_deref(), Some(weak.as_str()));
    let puts: Vec<_> = reqs.iter().filter(|r| r.method == "PUT").collect();
    let opaque = weak.trim_start_matches("W/");
    assert_eq!(
        puts[0].if_match.as_deref(),
        Some(opaque),
        "If-Match 去掉 W/"
    );
    assert_eq!(puts[1].if_match.as_deref(), Some(opaque));
    assert!(
        reqs.iter().all(|r| r.method != "PROPFIND"),
        "HEAD 已给出 ETag，不需要 PROPFIND"
    );
    assert_no_date_preconditions(&e.mock);
    let new_base = meta(&e.db, mk::BASE_ETAG).unwrap();
    let current = e.mock.with(|s| s.etag_of(SYNC_DATA_FILE)).unwrap();
    assert_eq!(
        new_base.trim_start_matches("W/"),
        current.trim_start_matches("W/"),
        "基准 = HEAD 给出的 ETag（刚写入时是弱 ETag）"
    );
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![1, 100]);

    // 一秒后 Apache 的 ETag 变强：304 响应带回强 ETag，基准随之升级，之后一次 PUT 就成功
    std::thread::sleep(Duration::from_millis(1100));
    pull::pull_once(&e.ctx).unwrap();
    let strong = meta(&e.db, mk::BASE_ETAG).unwrap();
    assert!(!strong.starts_with("W/"), "{}", strong);
    assert_eq!(strong, new_base.trim_start_matches("W/"));
    api_create_todo(&e.db, 101, "again");
    e.mock.clear_log();
    let report = push::push_once(&e.ctx).unwrap();
    assert_eq!(report.attempts, 1);
    let put = e
        .mock
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.if_match.as_deref(), Some(strong.as_str()));
    assert_no_date_preconditions(&e.mock);
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![1, 100, 101]);
}

/// PUT 响应与 HEAD 都没有 ETag、只有 PROPFIND 有：用一次 `PROPFIND Depth: 0` 的 getetag
/// 作为基准（不整包 GET）。
#[test]
fn base_falls_back_to_propfind_getetag() {
    let e = env(MockDav::start_with(|s| {
        s.dirs.insert("/mini-todo".into());
        s.put_returns_validators = false;
        s.head_etag = false;
        s.propfind_etag = crate::sync::mock_dav::PropfindEtag::Strong;
    }));
    api_create_todo(&e.db, 100, "from AI");
    push::push_once(&e.ctx).unwrap();
    let reqs = e.mock.requests();
    let put_idx = reqs.iter().position(|r| r.method == "PUT").unwrap();
    let after: Vec<(String, Option<String>)> = reqs[put_idx + 1..]
        .iter()
        .map(|r| (r.method.clone(), r.depth.clone()))
        .collect();
    assert_eq!(
        after,
        vec![
            ("HEAD".to_string(), None),
            ("PROPFIND".to_string(), Some("0".to_string()))
        ]
    );
    assert_eq!(
        meta(&e.db, mk::BASE_ETAG),
        e.mock.with(|s| s.etag_of(SYNC_DATA_FILE))
    );
    assert!(meta(&e.db, mk::BASE_LAST_MODIFIED).is_some());
}

/// 完全不给 ETag 的服务端：GET / PUT 都不带前置条件（绝不退回 IMS / IUS），
/// 写前 GET + 合并照样保住别人的写入。
#[test]
fn server_without_etags_uses_unconditional_requests_only() {
    let e = env(MockDav::start_with(|s| {
        s.dirs.insert("/mini-todo".into());
        s.etags_enabled = false;
        s.put_returns_validators = false;
    }));
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(meta(&e.db, mk::BASE_ETAG), None);
    assert!(meta(&e.db, mk::BASE_LAST_MODIFIED).is_some());

    // PC 在云端下次 push 之前写入
    e.mock.put_doc(&pc_doc(
        vec![
            pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
            pc_todo(2, "B-pc", "2026-10-01 11:00:00", vec![]),
        ],
        vec![],
    ));
    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    let calls = sync_data_calls(&e.mock);
    assert_eq!(
        &calls[..2],
        &[("GET".to_string(), 200), ("PUT".to_string(), 204)]
    );
    let reqs = e.mock.requests();
    assert!(reqs
        .iter()
        .all(|r| r.if_match.is_none() && r.if_none_match.is_none()));
    assert_no_date_preconditions(&e.mock);
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![1, 2, 100]);
    assert_eq!(todo_title(&e.db, "2").as_deref(), Some("B-pc"));
}

/// nginx dav（e2e 实测）：忽略前置条件、PUT 响应与 PROPFIND 都没有 ETag，只有 HEAD / GET
/// 有。期望：写前 GET + 合并保住 PC 的写入；PUT 之后一次 HEAD 取基准；之后的 pull 用
/// If-None-Match——与基准同一秒内的 PC 写入也能拉到（If-Modified-Since 会 304 漏掉）。
#[test]
fn nginx_uses_head_for_base_and_if_none_match_catches_same_second_write() {
    let e = env(MockDav::start_nginx());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    // PC 在云端下次 push 之前写入
    e.mock.put_doc(&pc_doc(
        vec![
            pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
            pc_todo(2, "B-pc", "2026-10-01 11:00:00", vec![]),
        ],
        vec![],
    ));
    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        sync_data_calls(&e.mock),
        vec![
            ("GET".to_string(), 200),
            ("PUT".to_string(), 204),
            ("HEAD".to_string(), 200),
        ]
    );
    assert_no_date_preconditions(&e.mock);
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![1, 2, 100]);
    let base = meta(&e.db, mk::BASE_ETAG).expect("HEAD 给出的 ETag 记为基准");
    assert_eq!(
        Some(base.clone()),
        e.mock.with(|s| s.etag_of(SYNC_DATA_FILE))
    );

    // PC 在与基准同一秒内改了标题（长度变了 → nginx 的 ETag 变了）
    let mut pc_next = e.mock.doc().unwrap();
    for t in pc_next["todos"].as_array_mut().unwrap() {
        if t["id"] == json!(1) {
            t["title"] = json!("A edited on the PC");
            t["updatedAt"] = json!("2026-10-01 12:00:00");
        }
    }
    let same_second = e.mock.with(|s| s.modified_of(SYNC_DATA_FILE)).unwrap();
    e.mock.with(|s| {
        s.write_at(
            SYNC_DATA_FILE,
            gzip(pc_next.to_string().as_bytes()).unwrap(),
            same_second,
        )
    });
    e.mock.clear_log();
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(r.changed, "If-None-Match 必须发现同一秒内的修改");
    assert_eq!(sync_data_calls(&e.mock), vec![("GET".to_string(), 200)]);
    assert_eq!(
        e.mock.requests()[0].if_none_match.as_deref(),
        Some(base.as_str())
    );
    assert_no_date_preconditions(&e.mock);
    assert_eq!(
        todo_title(&e.db, "1").as_deref(),
        Some("A edited on the PC")
    );
}

/// PUT 成功后、HEAD 之前远端又被别人覆盖：HEAD 报告的长度对不上 → 不把别人的版本记为
/// 基准（否则之后的 If-None-Match 会 304，永远合并不到那次写入）；下一次 pull 全量拉取。
#[test]
fn overwrite_right_after_put_is_not_recorded_as_base() {
    let e = env(MockDav::start_nginx());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    api_create_todo(&e.db, 100, "from AI");
    let pc_doc_v3 = pc_doc(
        vec![
            pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
            pc_todo(
                3,
                "C-pc with a much longer title",
                "2026-10-01 11:00:00",
                vec![],
            ),
        ],
        vec![],
    );
    e.mock
        .with(|s| s.after_put = Some(Box::new(move |s| s.write_doc(&pc_doc_v3))));
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        meta(&e.db, mk::BASE_ETAG),
        None,
        "长度不符的 HEAD 结果不能记为基准"
    );

    e.mock.clear_log();
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(r.changed);
    assert!(
        e.mock.requests()[0].if_none_match.is_none(),
        "没有基准 → 无条件 GET"
    );
    assert!(todo_title(&e.db, "3").is_some());
    assert!(r.repush_scheduled, "覆盖者的文档里没有 100 → 重推");
}

/// nginx 的 ETag 只有秒级精度：同一秒内写入、压缩后长度又相同的修改会被 304 掩盖。
/// 后台每隔若干轮做一次无条件全量拉取兜底（`pull_once_with(force_full = true)`）。
#[test]
fn nginx_same_second_same_length_write_is_caught_by_full_pull() {
    let e = env(MockDav::start_nginx());
    // 两份文档压缩后长度恰好相同（gzip 是确定性的，用一个未知顶层键的随机内容调长度）
    let padded = |title: &str, updated_at: &str, pad: &str| {
        let mut doc = pc_doc(vec![pc_todo(1, title, updated_at, vec![])], vec![]);
        doc["pad"] = json!(pad);
        gzip(doc.to_string().as_bytes()).unwrap()
    };
    let pad_a = "q7Zk3mWv9Xp2LrT8";
    let gz_a = padded("AAAA", "2026-10-01 10:00:00", pad_a);
    let gz_b = (0..pad_a.len() * 4)
        .map(|n| padded("BBBB", "2026-10-01 11:00:00", &pad_a.repeat(4)[..n]))
        .find(|gz| gz.len() == gz_a.len())
        .expect("测试前提：能构造出压缩后长度相同的文档");
    e.mock.with(|s| s.write(SYNC_DATA_FILE, gz_a));
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("AAAA"));

    let same_second = e.mock.with(|s| s.modified_of(SYNC_DATA_FILE)).unwrap();
    e.mock
        .with(|s| s.write_at(SYNC_DATA_FILE, gz_b, same_second));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(!r.changed, "秒级 ETag 相同 → 304（服务端局限）");
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("AAAA"));

    let r = pull::pull_once_with(&e.ctx, true).unwrap();
    assert!(r.changed);
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("BBBB"));
    assert!(!is_dirty(&e.db), "全量拉取到的内容与本地一致时不重推");
}

/// 服务端意外地 412（远端其实没变）：等 1.1 秒后无条件 GET、再用 If-Match 重试；
/// 不会退回 If-Unmodified-Since，也不会永久放弃 If-Match。
#[test]
fn spurious_412_is_retried_after_delay_with_if_match_again() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    api_create_todo(&e.db, 100, "from AI");
    e.mock.add_fault("PUT", "sync-data", 412, 1);
    e.mock.clear_log();
    let t0 = Instant::now();
    push::push_once(&e.ctx).unwrap();
    assert!(t0.elapsed() >= PRECONDITION_RETRY_DELAY);
    let puts: Vec<_> = e
        .mock
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 2);
    assert!(puts.iter().all(|p| p.if_match.is_some()));
    assert_no_date_preconditions(&e.mock);
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![1, 100]);

    // 下一次 push 照样用 If-Match
    api_create_todo(&e.db, 101, "again");
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert!(e
        .mock
        .requests()
        .iter()
        .filter(|r| r.method == "PUT")
        .all(|p| p.if_match.is_some()));
}

/// 连续 412 用完重试次数 → 报错、dirty 保留、记录 last_push_error。
#[test]
fn persistent_412_gives_up_after_bounded_attempts() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(vec![], vec![]));
    pull::pull_once(&e.ctx).unwrap();
    api_create_todo(&e.db, 100, "from AI");
    e.mock
        .add_fault("PUT", "sync-data", 412, push::MAX_PUT_ATTEMPTS as usize);
    e.mock.clear_log();
    let err = push::push_once(&e.ctx).unwrap_err();
    assert!(format!("{:#}", err).contains("412"), "{:#}", err);
    assert_eq!(
        e.mock.count("PUT", "sync-data"),
        push::MAX_PUT_ATTEMPTS as usize
    );
    assert!(is_dirty(&e.db));
    assert!(meta(&e.db, mk::LAST_PUSH_ERROR).is_some());
}

// =============================================================================
// 远端缺少本地内容 → 重新推送（与 PC 端一致）
// =============================================================================

/// 别的写入方在忽略前置条件的服务端（nginx）上用旧快照整包覆盖：远端丢了云端写入的
/// 记录与墓碑。pull 合并后发现远端落后 → 标脏 → push 把并集写回去；已删除的记录不复活。
#[test]
fn remote_overwritten_by_stale_writer_triggers_repush() {
    let e = env(MockDav::start_nginx());
    let stale = pc_doc(
        vec![
            pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
            pc_todo(5, "to delete", "2026-10-01 10:00:00", vec![]),
        ],
        vec![],
    );
    e.mock.put_doc(&stale);
    pull::pull_once(&e.ctx).unwrap();
    api_create_todo(&e.db, 100, "from AI");
    api_delete_todo(&e.db, "5");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_ids(&remote), vec![1, 100]);
    assert!(has_tombstone(&remote, "todo", 5));
    assert!(!is_dirty(&e.db));

    // PC 拿着旧快照（没有 100、没有墓碑、还带着 5）整包覆盖，外加它自己新建的 2
    let mut overwritten = stale.clone();
    overwritten["todos"].as_array_mut().unwrap().push(pc_todo(
        2,
        "B-pc",
        "2026-10-01 11:00:00",
        vec![],
    ));
    e.mock.put_doc(&overwritten);
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(r.changed);
    assert!(r.repush_scheduled);
    assert!(is_dirty(&e.db), "远端缺少本地记录 / 墓碑 → 标脏重推");
    assert!(todo_title(&e.db, "5").is_none(), "墓碑压制远端的陈旧副本");
    assert_eq!(todo_title(&e.db, "100").as_deref(), Some("from AI"));

    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_ids(&remote), vec![1, 2, 100]);
    assert!(has_tombstone(&remote, "todo", 5));
    assert!(!is_dirty(&e.db));

    // 远端已经包含全部本地内容 → 再拉取（含全量）不再重推
    let r = pull::pull_once_with(&e.ctx, true).unwrap();
    assert!(!r.repush_scheduled);
    assert!(!is_dirty(&e.db));
}

/// 远端记录比本地旧（本地有更新的编辑没进远端）同样重推；旧协议文档（没有 tombstones 键）
/// 缺墓碑不算落后——旧版 PC 不认识墓碑，比较会导致每轮重推。
#[test]
fn newer_local_version_triggers_repush_but_legacy_doc_tombstones_do_not() {
    let e = env(MockDav::start());
    let legacy = |todos: Vec<Value>| {
        json!({"version": "4.0", "deviceId": "old_pc", "updatedAt": "x", "todos": todos,
               "settings": {"isFixed": false, "windowPosition": null, "windowSize": null}, "images": []})
    };
    e.mock.put_doc(&legacy(vec![
        pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
        pc_todo(2, "B", "2026-10-01 10:00:00", vec![]),
    ]));
    pull::pull_once(&e.ctx).unwrap();
    // 本地有一个墓碑，旧版 PC 的文档里没有 tombstones 键
    e.db.with_conn(|c| repo::add_tombstone(c, "todo", "77", &ts(-5)))
        .unwrap();
    e.mock.put_doc(&legacy(vec![
        pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
        pc_todo(2, "B", "2026-10-01 10:00:00", vec![]),
    ]));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(!r.repush_scheduled, "旧协议文档缺墓碑不触发重推");
    assert!(!is_dirty(&e.db));

    // 本地对 1 有更新的编辑（例如远端被旧快照覆盖），远端还是旧版本 → 重推
    e.db.with_conn(|c| {
        repo::upsert_todo(
            c,
            "1",
            &pc_todo(1, "A-newer", "2026-10-01 12:00:00", vec![]).to_string(),
            "2026-10-01 12:00:00",
        )
    })
    .unwrap();
    e.mock.put_doc(&legacy(vec![
        pc_todo(1, "A", "2026-10-01 10:00:00", vec![]),
        pc_todo(2, "B", "2026-10-01 10:00:00", vec![]),
    ]));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(r.repush_scheduled);
    assert!(is_dirty(&e.db));
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("A-newer"));
}

/// 远端文件不见了（被删除 / 换了新的 WebDAV）而本地有数据 → 重推；本地为空 → 不推。
#[test]
fn remote_404_with_local_data_schedules_repush() {
    let e = env(MockDav::start());
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(!r.remote_exists);
    assert!(!r.repush_scheduled, "本地也是空的");
    assert!(!is_dirty(&e.db));

    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    e.mock.with(|s| {
        s.files.remove(SYNC_DATA_FILE);
    });
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(!r.remote_exists);
    assert!(r.repush_scheduled);
    assert!(is_dirty(&e.db));
    push::push_once(&e.ctx).unwrap();
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![1]);
}

/// 读不懂的远端绝不覆盖；读失败的 GET 不记为基准。
#[test]
fn unreadable_remote_is_never_overwritten_nor_recorded_as_base() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    let base = meta(&e.db, mk::BASE_ETAG);

    e.mock
        .with(|s| s.write(SYNC_DATA_FILE, b"definitely not gzip".to_vec()));
    let garbage = e.mock.file(SYNC_DATA_FILE).unwrap();
    assert!(pull::pull_once(&e.ctx).is_err());
    assert_eq!(
        meta(&e.db, mk::BASE_ETAG),
        base,
        "没合并的 GET 不能记为基准"
    );
    assert!(meta(&e.db, mk::LAST_PULL_ERROR).is_some());

    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    assert!(push::push_once(&e.ctx).is_err());
    assert_eq!(e.mock.count("PUT", ""), 0);
    assert_eq!(e.mock.file(SYNC_DATA_FILE).unwrap(), garbage);
    assert!(is_dirty(&e.db));
    assert!(meta(&e.db, mk::LAST_PUSH_ERROR).is_some());

    // 顶层不是对象的 JSON 同样拒绝
    e.mock
        .with(|s| s.write(SYNC_DATA_FILE, gzip(b"[1,2,3]").unwrap()));
    assert!(push::push_once(&e.ctx).is_err());
    assert_eq!(e.mock.count("PUT", ""), 0);
}

/// 父目录不存在时 PUT 404/409 → MKCOL 链 → 重试；目录已在时不再 MKCOL。
#[test]
fn mkcol_only_when_put_reports_missing_parent() {
    let e = env(MockDav::start_empty());
    api_create_todo(&e.db, 100, "from AI");
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        sync_data_calls(&e.mock),
        vec![
            ("GET".to_string(), 404),
            ("PUT".to_string(), 409),
            ("PUT".to_string(), 201),
        ]
    );
    assert_eq!(e.mock.count("MKCOL", ""), 1);
    let put = e
        .mock
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert!(
        put.if_match.is_none() && put.if_unmodified_since.is_none(),
        "远端不存在时 PUT 不带前置条件"
    );

    api_create_todo(&e.db, 101, "again");
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert_eq!(e.mock.count("MKCOL", ""), 0);
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![100, 101]);
}

// =============================================================================
// K2：以远端文档为底，未知顶层键 / settings 原样保留
// =============================================================================

#[test]
fn push_preserves_settings_unknown_keys_and_pc_records_even_on_304() {
    let e = env(MockDav::start());
    let todo1 = pc_todo(
        1,
        "A",
        "2026-10-01 10:00:00",
        vec![pc_subtask(11, 1, "child", "2026-10-01 10:00:00")],
    );
    let mut doc = pc_doc(vec![todo1.clone()], vec![]);
    doc["futureKey"] = json!({"nested": [1, {"x": true}]});
    doc["images"] = json!(["1715000000000_abc123.png"]);
    e.mock.put_doc(&doc);
    pull::pull_once(&e.ctx).unwrap();

    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        sync_data_calls(&e.mock)[0],
        ("GET".to_string(), 304),
        "远端没变：靠存下来的信封重建文档"
    );

    let remote = e.mock.doc().unwrap();
    assert_eq!(remote["settings"], doc["settings"]);
    assert_eq!(remote["settingsUpdatedAt"], doc["settingsUpdatedAt"]);
    assert_eq!(remote["futureKey"], doc["futureKey"]);
    assert_eq!(remote["version"], json!("4.0"));
    assert_eq!(remote["deviceId"], json!(CLOUD_DEVICE_ID));
    assert_ne!(remote["updatedAt"], doc["updatedAt"]);
    assert_eq!(remote["tombstones"], json!([]));
    assert!(remote["images"]
        .as_array()
        .unwrap()
        .contains(&json!("1715000000000_abc123.png")));
    // PC 记录（含嵌套子任务）原样往返
    assert_eq!(remote_todo(&remote, 1).unwrap(), todo1);
}

#[test]
fn first_push_to_empty_remote_writes_placeholder_settings_without_timestamp() {
    let e = env(MockDav::start());
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(!r.remote_exists);
    api_create_todo(&e.db, 100, "from AI");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote["settings"], placeholder_settings());
    assert!(remote.get("settingsUpdatedAt").is_none());
    assert_eq!(remote_ids(&remote), vec![100]);
    for key in [
        "version",
        "deviceId",
        "updatedAt",
        "todos",
        "settings",
        "images",
        "tombstones",
    ] {
        assert!(remote.get(key).is_some(), "missing {}", key);
    }
}

// =============================================================================
// K3：墓碑双向传播
// =============================================================================

#[test]
fn cloud_delete_propagates_as_tombstone_and_remote_tombstones_are_kept() {
    let e = env(MockDav::start());
    let recent = ts(-60);
    e.mock.put_doc(&pc_doc(
        vec![
            pc_todo(
                1,
                "A",
                "2026-10-01 10:00:00",
                vec![pc_subtask(11, 1, "child", "2026-10-01 10:00:00")],
            ),
            pc_todo(2, "B", "2026-10-01 10:00:00", vec![]),
        ],
        vec![json!({"entityType": "subtask", "entityId": 99, "deletedAt": recent})],
    ));
    pull::pull_once(&e.ctx).unwrap();
    api_delete_todo(&e.db, "1");
    push::push_once(&e.ctx).unwrap();

    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_ids(&remote), vec![2]);
    assert!(has_tombstone(&remote, "todo", 1));
    assert!(has_tombstone(&remote, "subtask", 11));
    assert!(has_tombstone(&remote, "subtask", 99), "远端墓碑并集保留");
    for t in remote["tombstones"].as_array().unwrap() {
        let d = t["deletedAt"].as_str().unwrap();
        assert_eq!(d.len(), 19);
        assert_eq!(&d[10..11], " ", "deletedAt 必须是规范格式: {}", d);
        assert!(t["entityId"].is_i64());
    }
}

#[test]
fn pull_applies_remote_tombstones_and_keeps_edit_after_delete() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![
            pc_todo(1, "A", "2026-01-01 10:00:00", vec![]),
            pc_todo(2, "B", "2026-01-01 10:00:00", vec![]),
            pc_todo(3, "C", "2026-01-01 10:00:00", vec![]),
        ],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    db_assign_seq(&e.db, "1");

    // PC 删了 1 和 3；但 3 在删除之后又被另一端编辑过
    let deleted_at = ts(-10);
    e.mock.put_doc(&pc_doc(
        vec![
            pc_todo(2, "B", "2026-01-01 10:00:00", vec![]),
            pc_todo(3, "C-edited", &ts(0), vec![]),
        ],
        vec![
            json!({"entityType": "todo", "entityId": 1, "deletedAt": deleted_at}),
            json!({"entityType": "todo", "entityId": 3, "deletedAt": deleted_at}),
        ],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.todos_deleted, 1);
    assert!(todo_title(&e.db, "1").is_none());
    assert_eq!(todo_title(&e.db, "3").as_deref(), Some("C-edited"));
    let stones = e.db.with_conn(|c| repo::list_tombstones(c)).unwrap();
    assert_eq!(stones.len(), 2);

    // 墓碑随后的 push 继续传播（并集）
    api_create_todo(&e.db, 100, "from AI");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_ids(&remote), vec![2, 3, 100]);
    assert!(has_tombstone(&remote, "todo", 1));
    assert!(has_tombstone(&remote, "todo", 3));
}

fn db_assign_seq(db: &Db, id: &str) {
    db.with_conn(|c| repo::assign_seq(c, id)).unwrap();
}

/// 旧版 PC 写的文档（没有 tombstones 键）+ 云端不 dirty → 沿用缺席清理；
/// 云端 dirty 时不清理。
#[test]
fn legacy_document_cleanup_only_when_not_dirty() {
    let e = env(MockDav::start());
    let legacy = |todos: Vec<Value>| {
        json!({"version": "4.0", "deviceId": "old_pc", "updatedAt": "x", "todos": todos,
               "settings": {"isFixed": false, "windowPosition": null, "windowSize": null}, "images": []})
    };
    e.mock.put_doc(&legacy(vec![
        pc_todo(1, "A", "2026-01-01 10:00:00", vec![]),
        pc_todo(2, "B", "2026-01-01 10:00:00", vec![]),
    ]));
    pull::pull_once(&e.ctx).unwrap();
    e.mock.put_doc(&legacy(vec![pc_todo(
        1,
        "A",
        "2026-01-01 10:00:00",
        vec![],
    )]));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(r.stats.legacy_cleanup);
    assert!(todo_title(&e.db, "2").is_none());

    api_create_todo(&e.db, 100, "from AI");
    e.mock.put_doc(&legacy(vec![pc_todo(
        1,
        "A",
        "2026-01-01 10:00:00",
        vec![],
    )]));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(!r.stats.legacy_cleanup);
    assert!(todo_title(&e.db, "100").is_some(), "dirty 时不得清理");
}

// =============================================================================
// K5：图片
// =============================================================================

/// 上传期间（不持 DB 锁）新入队的图片不能丢（审查 A8）。
#[test]
fn image_enqueued_during_upload_is_not_lost() {
    let e = env(MockDav::start());
    let images_dir = e.ctx.cfg.images_dir.clone();
    std::fs::write(images_dir.join("a.png"), b"AAA").unwrap();
    std::fs::write(images_dir.join("b.png"), b"BBB").unwrap();
    e.db.with_conn(|c| {
        repo::enqueue_dirty_image(c, "a.png").unwrap();
        repo::mark_dirty(c).unwrap();
    });
    e.mock.with(|s| {
        s.delays.push((
            "PUT".into(),
            "/mini-todo/images/a.png".into(),
            Duration::from_millis(800),
        ))
    });

    let ctx = e.ctx.clone();
    let worker = std::thread::spawn(move || push::push_once(&ctx));
    // 等 a.png 的上传真正开始（push 已经读过队列），再模拟 API 上传 b.png
    assert!(e
        .mock
        .wait_started("PUT", "/mini-todo/images/a.png", Duration::from_secs(10)));
    // 与 API `POST /images` 相同的入队动作
    e.db.with_conn(|c| {
        repo::enqueue_dirty_image(c, "b.png").unwrap();
        repo::mark_dirty(c).unwrap();
    });
    let report = worker.join().unwrap().unwrap();
    assert_eq!(report.images.uploaded, 1);
    assert_eq!(
        e.db.with_conn(|c| repo::dirty_image_queue(c)).unwrap(),
        vec!["b.png".to_string()],
        "上传期间入队的 b.png 必须留在队列里"
    );
    assert_eq!(e.mock.file("/mini-todo/images/a.png").unwrap(), b"AAA");
    // sync-data 的 images 清单不列还没上传的图片
    let listed = e.mock.doc().unwrap()["images"].clone();
    assert_eq!(listed, json!(["a.png"]));
    // 图片先于 sync-data 上传
    let order: Vec<String> = e
        .mock
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .map(|r| r.path)
        .collect();
    assert_eq!(order, vec!["/mini-todo/images/a.png", SYNC_DATA_FILE]);

    push::push_once(&e.ctx).unwrap();
    assert!(e
        .db
        .with_conn(|c| repo::dirty_image_queue(c))
        .unwrap()
        .is_empty());
    assert_eq!(e.mock.file("/mini-todo/images/b.png").unwrap(), b"BBB");
    assert_eq!(meta(&e.db, mk::IMAGE_QUEUE_SINCE), None);
    assert_eq!(e.mock.doc().unwrap()["images"], json!(["a.png", "b.png"]));
}

#[test]
fn remote_image_listing_works_for_all_xml_styles() {
    for style in [
        XmlStyle::NginxMultiLine,
        XmlStyle::GoSingleLine,
        XmlStyle::SabreLower,
        XmlStyle::DefaultNamespace,
    ] {
        let e = env(MockDav::start_with(|s| s.xml_style = style));
        e.mock.with(|s| {
            s.write("/mini-todo/images/a.png", b"A".to_vec());
            s.write("/mini-todo/images/b.jpg", b"B".to_vec());
            s.write("/mini-todo/images/bad name.png", b"X".to_vec());
            s.write("/mini-todo/images/sub/c.png", b"C".to_vec());
        });
        let names = images::list_remote_images(e.ctx.dav().unwrap()).unwrap();
        assert_eq!(names, vec!["a.png", "b.jpg"], "{:?}", style);
    }
}

/// pull 拿到新文档后镜像缺失图片；单行 XML（x/net/webdav）也能列出全部文件。
#[test]
fn mirror_downloads_missing_images() {
    let e = env(MockDav::start_with(|s| {
        s.xml_style = XmlStyle::GoSingleLine
    }));
    e.mock.with(|s| {
        s.write("/mini-todo/images/a.png", b"A".to_vec());
        s.write("/mini-todo/images/b.jpg", b"B".to_vec());
        s.write("/mini-todo/images/bad name.png", b"X".to_vec());
    });
    let images_dir = e.ctx.cfg.images_dir.clone();
    std::fs::write(images_dir.join("b.jpg"), b"local").unwrap();

    let r = images::mirror_once(&e.ctx).unwrap();
    assert!(r.listing_error.is_none());
    assert_eq!(r.remote_count, 2);
    assert_eq!(r.downloaded, 1);
    assert_eq!(r.failed, 0);
    assert_eq!(std::fs::read(images_dir.join("a.png")).unwrap(), b"A");
    assert_eq!(std::fs::read(images_dir.join("b.jpg")).unwrap(), b"local");
    assert!(!images_dir.join("bad name.png").exists());
    let leftovers: Vec<_> = std::fs::read_dir(&images_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .collect();
    assert!(leftovers.is_empty());

    // 再跑一次什么都不下载
    let r = images::mirror_once(&e.ctx).unwrap();
    assert_eq!(r.downloaded, 0);
}

/// PROPFIND 失败时退化为按 sync-data 的 images 清单下载（非法名照样跳过）。
#[test]
fn mirror_falls_back_to_document_image_list() {
    let e = env(MockDav::start());
    e.mock
        .with(|s| s.write("/mini-todo/images/a.png", b"A".to_vec()));
    let mut doc = pc_doc(vec![], vec![]);
    doc["images"] = json!(["a.png", "../evil.png", "gone.png"]);
    e.mock.put_doc(&doc);
    pull::pull_once(&e.ctx).unwrap();
    e.mock.add_fault("PROPFIND", "/mini-todo/images", 500, 1);

    let r = images::mirror_once(&e.ctx).unwrap();
    assert!(r.listing_error.is_some());
    assert_eq!(r.remote_count, 2);
    assert_eq!(r.downloaded, 1);
    assert_eq!(r.missing, 1);
    assert!(e.ctx.cfg.images_dir.join("a.png").exists());
    assert_eq!(e.mock.count("GET", "evil"), 0);
}

// =============================================================================
// 多清单：todoLists / listTombstones（契约 .trellis/tasks/11-09-multi-list-windows/contract.md）
// =============================================================================

/// 新版 PC 写出的清单记录（`{id, name, sortOrder, createdAt, updatedAt}`）。
fn pc_list(id: i64, name: &str, sort_order: i64, updated_at: &str) -> Value {
    json!({"id": id, "name": name, "sortOrder": sort_order,
           "createdAt": "2026-11-01 08:00:00", "updatedAt": updated_at})
}

fn pc_default_list() -> Value {
    Value::Object(model::default_list_record())
}

/// 新版 PC 写出的已知归属的待办：归属就是在这个版本里设置的（`listUpdatedAt = updatedAt`，契约 §13）。
fn pc_todo_in(id: i64, title: &str, updated_at: &str, list_id: i64) -> Value {
    pc_todo_owned(id, title, updated_at, list_id, updated_at)
}

/// 新版 PC 写出的已知归属的待办，归属版本单独给出。
fn pc_todo_owned(
    id: i64,
    title: &str,
    updated_at: &str,
    list_id: i64,
    list_updated_at: &str,
) -> Value {
    let mut t = pc_todo(id, title, updated_at, vec![]);
    t["listId"] = json!(list_id);
    t["listUpdatedAt"] = json!(list_updated_at);
    t
}

/// 远端某条待办的归属 `(listId, listUpdatedAt)`，缺失的键为 Null。
fn remote_owner(doc: &Value, id: i64) -> (Value, Value) {
    let t = remote_todo(doc, id).expect("todo exists");
    (
        t.get("listId").cloned().unwrap_or(Value::Null),
        t.get("listUpdatedAt").cloned().unwrap_or(Value::Null),
    )
}

/// cloud 本地某条待办的归属 `(listId, listUpdatedAt)`，缺失的键为 Null。
fn local_owner(db: &Db, id: &str) -> (Value, Value) {
    let t = local_todo(db, id);
    (
        t.get("listId").cloned().unwrap_or(Value::Null),
        t.get("listUpdatedAt").cloned().unwrap_or(Value::Null),
    )
}

/// 新版 PC（多清单）写出的文档：顶层多了 todoLists / listTombstones。
fn pc_doc_lists(
    todos: Vec<Value>,
    lists: Vec<Value>,
    list_tombstones: Vec<Value>,
    tombstones: Vec<Value>,
) -> Value {
    let mut doc = pc_doc(todos, tombstones);
    doc["todoLists"] = json!(lists);
    doc["listTombstones"] = json!(list_tombstones);
    doc
}

fn remote_list_names(doc: &Value) -> Vec<(i64, String)> {
    doc["todoLists"]
        .as_array()
        .expect("todoLists 必须写出")
        .iter()
        .map(|l| {
            (
                l["id"].as_i64().unwrap(),
                l["name"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn remote_list_tombstone_ids(doc: &Value) -> Vec<i64> {
    doc["listTombstones"]
        .as_array()
        .expect("listTombstones 必须写出")
        .iter()
        .map(|t| t["entityId"].as_i64().unwrap())
        .collect()
}

fn local_list_name(db: &Db, id: &str) -> Option<String> {
    db.with_conn(|c| repo::all_list_rows(c))
        .unwrap()
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| {
            serde_json::from_str::<Value>(&r.data_json).unwrap()["name"]
                .as_str()
                .unwrap()
                .to_string()
        })
}

fn local_todo(db: &Db, id: &str) -> Value {
    let row = db
        .with_conn(|c| repo::get_todo(c, id))
        .unwrap()
        .expect("todo exists");
    serde_json::from_str(&row.data_json).unwrap()
}

/// API `POST /lists` 的落库动作（`api::lists::create_list_tx`：查重名、分配 id、插入、标脏），
/// 返回新清单的 id。
fn api_create_list(db: &Db, name: &str) -> i64 {
    let now = now_local_string(tz());
    let patch = model::validate_list_input(&json!({ "name": name }), WriteMode::Create).unwrap();
    db.with_conn(|c| {
        let tx = c.transaction().unwrap();
        let record = lists::create_list_tx(&tx, &patch, &now).unwrap();
        tx.commit().unwrap();
        record["id"].as_i64().unwrap()
    })
}

/// API `PATCH /lists/:id` 改名的落库动作（`updatedAt = max(now, 旧值 + 1 秒)` + 标脏）。
fn api_rename_list(db: &Db, id: &str, name: &str) {
    let now = now_local_string(tz());
    let patch = model::validate_list_input(&json!({ "name": name }), WriteMode::Update).unwrap();
    db.with_conn(|c| {
        let tx = c.transaction().unwrap();
        let entry = lists::resolve_list_ref(&tx, id).unwrap();
        lists::update_list_tx(&tx, &entry, &patch, &now, tz()).unwrap();
        tx.commit().unwrap();
    });
}

/// API `DELETE /lists/:id` 的落库动作（契约 §5）：其下待办移到默认清单、删清单、写清单墓碑、标脏。
/// 返回移走的待办数。
fn api_delete_list(db: &Db, id: &str) -> usize {
    let now = now_local_string(tz());
    db.with_conn(|c| {
        let tx = c.transaction().unwrap();
        let entry = lists::resolve_list_ref(&tx, id).unwrap();
        let deleted = lists::delete_list_tx(&tx, &entry, &now, tz()).unwrap();
        tx.commit().unwrap();
        deleted.moved_todos
    })
}

/// 两端同时改同一个清单的名字：按 `updatedAt` 整条 LWW，较新的一方胜出、两端收敛。
#[test]
fn concurrent_list_renames_resolve_by_lww() {
    let e = env(MockDav::start());
    let t0 = "2026-11-01 10:00:00";
    e.mock.put_doc(&pc_doc_lists(
        vec![],
        vec![
            pc_default_list(),
            pc_list(5, "工作", 1, t0),
            pc_list(6, "生活", 2, t0),
        ],
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(local_list_name(&e.db, "5").as_deref(), Some("工作"));

    // 云端（AI）把两个都改了名；PC 同时也改了：5 比云端晚、6 比云端早
    api_rename_list(&e.db, "5", "工作-AI");
    api_rename_list(&e.db, "6", "生活-AI");
    e.mock.put_doc(&pc_doc_lists(
        vec![],
        vec![
            pc_default_list(),
            pc_list(5, "工作-PC", 1, &ts(60)),
            pc_list(6, "生活-PC", 2, &ts(-60)),
        ],
        vec![],
        vec![],
    ));
    let report = push::push_once(&e.ctx).unwrap();
    assert!(report.pushed);
    let remote = e.mock.doc().unwrap();
    assert_eq!(
        remote_list_names(&remote),
        vec![
            (1, "待办清单".to_string()),
            (5, "工作-PC".to_string()),
            (6, "生活-AI".to_string()),
        ]
    );
    assert_eq!(local_list_name(&e.db, "5").as_deref(), Some("工作-PC"));
    assert_eq!(local_list_name(&e.db, "6").as_deref(), Some("生活-AI"));
    assert!(!is_dirty(&e.db));
}

/// 删除双向传播：PC 删清单 → 云端删掉本地清单（待办不改写，读侧兜底）；云端删清单 → 其下待办
/// 移到默认清单、写出 listTombstones；之后陈旧写入方带回已删清单也不会复活。
#[test]
fn list_deletion_propagates_both_ways_without_resurrection() {
    let e = env(MockDav::start());
    let t0 = "2026-11-01 10:00:00";
    let lists = vec![
        pc_default_list(),
        pc_list(5, "工作", 1, t0),
        pc_list(6, "生活", 2, t0),
    ];
    e.mock.put_doc(&pc_doc_lists(
        vec![
            pc_todo_in(1, "写周报", t0, 5),
            pc_todo_in(2, "买菜", t0, 6),
            pc_todo_in(3, "云端也有", t0, 5),
        ],
        lists.clone(),
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();

    // PC 删了清单 5：自己把 1 移到默认清单（刷新 updatedAt）；3 在 PC 上没改写（旧设备编辑过等）
    let deleted_at = ts(-5);
    e.mock.put_doc(&pc_doc_lists(
        vec![
            pc_todo_in(1, "写周报", &ts(-5), 1),
            pc_todo_in(2, "买菜", t0, 6),
            pc_todo_in(3, "云端也有", t0, 5),
        ],
        vec![pc_default_list(), pc_list(6, "生活", 2, t0)],
        vec![json!({"entityId": 5, "deletedAt": deleted_at})],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.lists_deleted, 1);
    assert!(local_list_name(&e.db, "5").is_none());
    assert_eq!(local_todo(&e.db, "1")["listId"], json!(1));
    assert_eq!(
        local_todo(&e.db, "3")["listId"],
        json!(5),
        "收到清单墓碑不改写待办（读侧兜底到默认清单）"
    );
    assert!(!r.repush_scheduled);

    // 云端删清单 6：2 移到默认清单，只刷新归属版本 listUpdatedAt（§13-2），记录的 updatedAt 不动
    assert_eq!(api_delete_list(&e.db, "6"), 1);
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(
        remote_list_names(&remote),
        vec![(1, "待办清单".to_string())]
    );
    assert_eq!(remote_list_tombstone_ids(&remote), vec![5, 6]);
    let moved = remote_todo(&remote, 2).unwrap();
    assert_eq!(moved["listId"], json!(1));
    assert_eq!(moved["updatedAt"], t0);
    assert!(moved["listUpdatedAt"].as_str().unwrap() > t0);
    assert_eq!(
        remote["tombstones"],
        json!([]),
        "清单墓碑不进共用的 tombstones（旧版本会丢掉未知 entityType）"
    );

    // 陈旧写入方（例如还没同步到删除的 PC，在忽略前置条件的服务端上）整包覆盖：
    // 带回清单 5 / 6、没有清单墓碑
    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo_in(1, "写周报", t0, 5), pc_todo_in(2, "买菜", t0, 6)],
        lists,
        vec![],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(local_list_name(&e.db, "5").is_none(), "墓碑压制陈旧副本");
    assert!(local_list_name(&e.db, "6").is_none());
    assert!(r.repush_scheduled, "远端缺本地内容（含清单墓碑）→ 重推");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(
        remote_list_names(&remote),
        vec![(1, "待办清单".to_string())]
    );
    assert_eq!(remote_list_tombstone_ids(&remote), vec![5, 6]);
    assert_eq!(remote_todo(&remote, 2).unwrap()["listId"], json!(1));
}

/// 远端没有 todoLists 键（旧格式 / 某个写入方丢了它）：本地清单一条都不删，并重推把它补回去；
/// 本地只有初始值的默认清单时不为此上传。
#[test]
fn remote_without_todo_lists_keeps_local_lists() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(
        !r.repush_scheduled,
        "只有初始值的默认清单：远端缺它不算落后"
    );
    assert!(!is_dirty(&e.db));

    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo_in(1, "A", "2026-10-01 10:00:00", 5)],
        vec![
            pc_default_list(),
            pc_list(5, "工作", 1, "2026-11-01 10:00:00"),
        ],
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(local_list_name(&e.db, "5").as_deref(), Some("工作"));

    e.mock.put_doc(&pc_doc(
        vec![pc_todo_in(1, "A", "2026-10-01 10:00:00", 5)],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.lists_deleted, 0);
    assert_eq!(local_list_name(&e.db, "5").as_deref(), Some("工作"));
    assert!(r.repush_scheduled);
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        remote_list_names(&e.mock.doc().unwrap()),
        vec![(1, "待办清单".to_string()), (5, "工作".to_string())]
    );
}

/// 旧格式文档（todo 没有 listId、没有 todoLists）：记录原样往返（不替 PC 补 listId），
/// 上传时照常写出默认清单与空的清单墓碑。
#[test]
fn legacy_todos_without_list_id_round_trip_unchanged() {
    let e = env(MockDav::start());
    let todo1 = pc_todo(1, "A", "2026-10-01 10:00:00", vec![]);
    assert!(todo1.get("listId").is_none());
    e.mock.put_doc(&pc_doc(vec![todo1.clone()], vec![]));
    pull::pull_once(&e.ctx).unwrap();
    api_create_todo(&e.db, 100, "from AI");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_todo(&remote, 1).unwrap(), todo1);
    assert_eq!(remote["todoLists"], json!([pc_default_list()]));
    assert_eq!(remote["listTombstones"], json!([]));
}

/// 默认清单（entityId = 1）的清单墓碑一律忽略：不存、不传播；默认清单的改名照常生效。
#[test]
fn default_list_tombstone_is_ignored_and_not_propagated() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc_lists(
        vec![],
        vec![pc_list(1, "收件箱", 0, &ts(-5))],
        vec![
            json!({"entityId": 1, "deletedAt": ts(0)}),
            json!({"entityId": 9, "deletedAt": ts(-1)}),
        ],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.list_tombstones_applied, 1);
    assert_eq!(local_list_name(&e.db, "1").as_deref(), Some("收件箱"));
    let stones = e.db.with_conn(|c| repo::all_list_tombstones(c)).unwrap();
    assert_eq!(stones.len(), 1);
    assert_eq!(stones[0].0, "9");

    api_create_todo(&e.db, 100, "from AI");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_list_tombstone_ids(&remote), vec![9]);
    assert_eq!(remote_list_names(&remote), vec![(1, "收件箱".to_string())]);
}

/// 云端 GET 与 PUT 之间 PC 改了清单：412 → 重新 GET 合并 → 重试；两边的清单与清单墓碑都在。
#[test]
fn lists_survive_412_merge_and_retry() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc_lists(
        vec![],
        vec![
            pc_default_list(),
            pc_list(5, "工作", 1, "2026-11-01 10:00:00"),
        ],
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    // 新清单排最后：sortOrder = 现有最大值 + 1 = 2
    let ai_list = api_create_list(&e.db, "AI 建的");

    let pc_v2 = pc_doc_lists(
        vec![],
        vec![
            pc_default_list(),
            pc_list(5, "工作-PC", 1, &ts(-1)),
            pc_list(8, "PC 新建", 3, &ts(-1)),
        ],
        vec![json!({"entityId": 9, "deletedAt": ts(-1)})],
        vec![],
    );
    e.mock
        .with(|s| s.before_put = Some(Box::new(move |s| s.write_doc(&pc_v2))));
    let report = push::push_once(&e.ctx).unwrap();
    assert_eq!(report.attempts, 2);
    assert_eq!(
        sync_data_calls(&e.mock)
            .into_iter()
            .filter(|(m, _)| m == "PUT")
            .map(|(_, s)| s)
            .collect::<Vec<_>>(),
        vec![412, 204]
    );
    let remote = e.mock.doc().unwrap();
    assert_eq!(
        remote_list_names(&remote),
        vec![
            (1, "待办清单".to_string()),
            (5, "工作-PC".to_string()),
            (ai_list, "AI 建的".to_string()),
            (8, "PC 新建".to_string()),
        ],
        "按 (sortOrder, id) 排序"
    );
    assert_eq!(
        local_list_name(&e.db, &ai_list.to_string()).as_deref(),
        Some("AI 建的")
    );
    assert_eq!(remote_list_tombstone_ids(&remote), vec![9]);
    assert_eq!(local_list_name(&e.db, "8").as_deref(), Some("PC 新建"));
}

/// 从不认识清单的旧版 cloud 升级：旧信封里还原样存着 PC 写的 todoLists / listTombstones，本地清单表
/// 是空的。升级后第一次推送前的 GET 必须是全量 GET 并把清单合并进来，不能 304 后用只有默认清单的
/// 本地表把它们从远端抹掉。
#[test]
fn upgrade_from_cloud_without_lists_merges_remote_lists_before_first_push() {
    let e = env(MockDav::start());
    let doc = pc_doc_lists(
        vec![pc_todo_in(1, "A", "2026-11-01 10:00:00", 5)],
        vec![
            pc_default_list(),
            pc_list(5, "工作", 1, "2026-11-01 10:00:00"),
        ],
        vec![json!({"entityId": 9, "deletedAt": ts(-1)})],
        vec![],
    );
    e.mock.put_doc(&doc);
    // 旧版 cloud 留下的状态：基准 = 当前远端版本，信封里带着清单键，本地清单表里只有默认清单
    let mut old_envelope = doc.as_object().unwrap().clone();
    old_envelope.remove("todos");
    old_envelope.remove("tombstones");
    let etag = e.mock.with(|s| s.etag_of(SYNC_DATA_FILE)).unwrap();
    e.db.with_conn(|c| -> rusqlite::Result<()> {
        repo::upsert_todo(
            c,
            "1",
            &pc_todo_in(1, "A", "2026-11-01 10:00:00", 5).to_string(),
            "2026-11-01 10:00:00",
        )?;
        repo::set_meta(c, mk::BASE_ETAG, &etag)?;
        repo::set_meta(
            c,
            mk::REMOTE_ENVELOPE,
            &Value::Object(old_envelope).to_string(),
        )?;
        repo::delete_meta(c, "lists_base_reset_v1")
    })
    .unwrap();
    // 升级后重启
    e.db.with_conn(|c| crate::db::schema::init(c)).unwrap();

    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        sync_data_calls(&e.mock)[0],
        ("GET".to_string(), 200),
        "升级后第一次 GET 不带 If-None-Match"
    );
    let remote = e.mock.doc().unwrap();
    assert_eq!(
        remote_list_names(&remote),
        vec![(1, "待办清单".to_string()), (5, "工作".to_string())]
    );
    assert_eq!(remote_list_tombstone_ids(&remote), vec![9]);
    assert_eq!(local_list_name(&e.db, "5").as_deref(), Some("工作"));
}

// =============================================================================
// 契约 §12 修订 1：待办的 listId 缺失 = 未知（旧版本每次上传都会丢掉全部 listId）
// 契约 §13 修订 2：归属 (listId, listUpdatedAt) 按自己的版本做字段级 LWW
// =============================================================================

/// API `PATCH /todos/:id` 的落库动作（`api::todos::patch_todo_tx`）。
fn api_patch_todo(db: &Db, id: &str, body: Value) {
    let now = now_local_string(tz());
    let patch = model::validate_todo_input(&body, WriteMode::Update, tz()).unwrap();
    db.with_conn(|c| todos::patch_todo_tx(c, id, &body, patch, &now, tz()))
        .unwrap()
        .expect("todo exists");
}

fn api_patch_title(db: &Db, id: &str, title: &str) {
    api_patch_todo(db, id, json!({ "title": title }));
}

/// 再跑两轮"全量拉取 + 推送"：结果稳定，不会来回推送。
fn assert_stable_for_two_rounds(e: &Env) {
    let before = e.mock.doc().unwrap();
    for round in 0..2 {
        e.mock.clear_log();
        let r = pull::pull_once_with(&e.ctx, true).unwrap();
        assert!(!r.repush_scheduled, "第 {} 轮不该再重推", round);
        assert!(!is_dirty(&e.db), "第 {} 轮", round);
        push::push_once(&e.ctx).unwrap();
        assert_eq!(
            e.mock.count("PUT", "sync-data"),
            0,
            "第 {} 轮来回推送",
            round
        );
    }
    assert_eq!(e.mock.doc().unwrap(), before, "远端文档不再变化");
}

/// 旧写入方（≤ 3.0.x）改了一条待办后整份上传：所有待办都没有 listId、版本更新。合并后这条的清单
/// 保持不变（沿用本地已知值）；cloud 补传一次修复文档（不改 updatedAt），之后两轮往返都稳定。
/// 一直未知的待办保持未知（不补成 1）。
#[test]
fn old_writer_upload_without_list_ids_keeps_the_known_list() {
    let e = env(MockDav::start());
    let t0 = "2026-11-01 10:00:00";
    let lists = vec![pc_default_list(), pc_list(5, "工作", 1, t0)];
    e.mock.put_doc(&pc_doc_lists(
        vec![
            pc_todo_in(1, "写周报", t0, 5),
            pc_todo(2, "从没归过类", t0, vec![]),
        ],
        lists.clone(),
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(local_todo(&e.db, "1")["listId"], 5);

    // 旧版本设备改了 1 的标题后上传：它不认识清单，全部待办都丢了 listId（todoLists 经 extra 原样带回）
    let edited = ts(-5);
    e.mock.put_doc(&pc_doc_lists(
        vec![
            pc_todo(1, "写周报（改）", &edited, vec![]),
            pc_todo(2, "从没归过类", t0, vec![]),
        ],
        lists,
        vec![],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.list_ids_carried, 1);
    let local = local_todo(&e.db, "1");
    assert_eq!(local["title"], "写周报（改）");
    assert_eq!(local["listId"], 5, "清单保持不变");
    assert_eq!(local["updatedAt"], json!(edited), "版本是旧设备的");
    assert!(
        local_todo(&e.db, "2").get("listId").is_none(),
        "一直未知：不补成 1"
    );
    assert!(
        r.repush_scheduled,
        "远端那一版的归属（未知）比本地旧 → 补传一次修复文档（§13-6）"
    );

    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    let fixed = remote_todo(&remote, 1).unwrap();
    assert_eq!(
        remote_owner(&remote, 1),
        (json!(5), json!(t0)),
        "补传带着归属的版本（§13-7）"
    );
    assert_eq!(fixed["updatedAt"], json!(edited), "补传不改 updatedAt");
    assert!(
        remote_todo(&remote, 2).unwrap().get("listId").is_none(),
        "未知不写 listId 键（§12-5）"
    );
    assert_stable_for_two_rounds(&e);
}

/// 新写入方（升级后的 PC）上传了真实归属：cloud 本地原本缺 listId（未知）的记录采纳远端的值。
/// 版本相同（平局）时只补 listId，不改 updatedAt、不标脏、不为它推送。
#[test]
fn new_writer_list_ids_fill_unknown_cloud_records_without_a_push() {
    let e = env(MockDav::start());
    let t0 = "2026-11-01 10:00:00";
    // 旧格式文档：cloud 学到的两条都不知道清单
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", t0, vec![]), pc_todo(2, "B", t0, vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    assert!(local_todo(&e.db, "1").get("listId").is_none());

    // 升级后的 PC 学到了真实归属（§12-3 在 PC 上同样生效）后上传：版本都没变
    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo_in(1, "A", t0, 5), pc_todo_in(2, "B", t0, 1)],
        vec![pc_default_list(), pc_list(5, "工作", 1, t0)],
        vec![],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.list_ids_adopted, 2);
    assert_eq!(r.stats.todos_upserted, 0, "平局保留本地，只补 listId");
    for (id, list) in [("1", 5), ("2", 1)] {
        let t = local_todo(&e.db, id);
        assert_eq!(t["listId"], list, "{}", id);
        assert_eq!(t["updatedAt"], t0, "不改 updatedAt");
    }
    let row = e.db.with_conn(|c| repo::get_todo(c, "1")).unwrap().unwrap();
    assert_eq!(row.updated_at, t0);
    assert!(!r.repush_scheduled, "远端本来就有这些 listId");
    assert!(!is_dirty(&e.db));
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert_eq!(e.mock.count("PUT", ""), 0, "不为采纳多推一次");
    assert_stable_for_two_rounds(&e);
}

/// 本地较新（AI 刚改过、清单仍未知）也采纳远端的 listId：AI 的修改带着它推出去。
#[test]
fn new_writer_list_id_is_adopted_under_a_newer_local_edit() {
    let e = env(MockDav::start());
    let t0 = "2026-11-01 10:00:00";
    e.mock
        .put_doc(&pc_doc(vec![pc_todo(1, "A", t0, vec![])], vec![]));
    pull::pull_once(&e.ctx).unwrap();
    api_patch_title(&e.db, "1", "A-ai");
    let ai_version = local_todo(&e.db, "1")["updatedAt"].clone();
    assert!(
        local_todo(&e.db, "1").get("listId").is_none(),
        "PATCH 不带 listId：仍未知"
    );

    let new_pc = pc_doc_lists(
        vec![pc_todo_in(1, "A", t0, 5)],
        vec![pc_default_list(), pc_list(5, "工作", 1, t0)],
        vec![],
        vec![],
    );
    e.mock.put_doc(&new_pc);
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.list_ids_adopted, 1);
    let t = local_todo(&e.db, "1");
    assert_eq!(t["listId"], 5);
    assert_eq!(t["title"], "A-ai", "本地较新的版本保留");
    assert_eq!(t["updatedAt"], ai_version, "不改 updatedAt");

    push::push_once(&e.ctx).unwrap();
    let pushed = remote_todo(&e.mock.doc().unwrap(), 1).unwrap();
    assert_eq!(pushed["title"], "A-ai");
    assert_eq!(pushed["listId"], 5);
    assert_eq!(pushed["updatedAt"], ai_version);
    assert_stable_for_two_rounds(&e);
}

/// F1 的初始状态：远端（与 cloud）只有 Z 在 t0 放进清单 5 的版本；随后旧设备 O（不认识清单）
/// 拿到设备 A 在 t1 把 Z 移到 6 的版本，在 t2 改了标题后整份上传——归属全丢了。cloud 拉到 O 的
/// 上传时只能沿用自己（陈旧但带版本）的 5@t0，并标脏补传。
const F1_T0: &str = "2026-11-01 10:00:00";
const F1_T1: &str = "2026-11-01 11:00:00";
const F1_T2: &str = "2026-11-01 12:00:00";

fn f1_lists() -> Vec<Value> {
    vec![
        pc_default_list(),
        pc_list(5, "工作", 1, F1_T0),
        pc_list(6, "生活", 2, F1_T0),
    ]
}

/// A 在 t1 移动、又拿到 O 在 t2 的编辑之后的版本（PC 按 §13 合并的结果）。
fn f1_a_version() -> Value {
    pc_todo_owned(1, "Z-旧设备改", F1_T2, 6, F1_T1)
}

fn f1_cloud_after_old_device(e: &Env) {
    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo_in(1, "Z", F1_T0, 5)],
        f1_lists(),
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo(1, "Z-旧设备改", F1_T2, vec![])],
        f1_lists(),
        vec![],
        vec![],
    ));
    // 全量 GET：nginx 的 ETag 只有秒级精度，同一秒内的两次写入可能 304
    let r = pull::pull_once_with(&e.ctx, true).unwrap();
    assert_eq!(r.stats.list_ids_carried, 1);
    assert_eq!(local_owner(&e.db, "1"), (json!(5), json!(F1_T0)));
    assert!(r.repush_scheduled, "远端那一版没有归属 → 补传");
}

/// F1 情形 1：cloud 的补传先落到远端，A 收到后保留自己更新的归属并再补传；cloud 采纳 A 的 6，
/// 记录平局不动、不标脏、不再推送，两轮往返稳定。（§12 时 A 的移动会被 cloud 的陈旧值覆盖。）
#[test]
fn stale_cloud_ownership_yields_to_a_newer_move_after_its_repush() {
    let e = env(MockDav::start());
    f1_cloud_after_old_device(&e);
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        remote_owner(&e.mock.doc().unwrap(), 1),
        (json!(5), json!(F1_T0)),
        "cloud 补传的是它自己带版本的归属"
    );

    e.mock.put_doc(&pc_doc_lists(
        vec![f1_a_version()],
        f1_lists(),
        vec![],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.list_ids_adopted, 1);
    assert_eq!(r.stats.todos_upserted, 0, "记录平局：保留本地，只换归属");
    assert_eq!(local_owner(&e.db, "1"), (json!(6), json!(F1_T1)));
    assert_eq!(local_todo(&e.db, "1")["updatedAt"], F1_T2, "不改 updatedAt");
    assert!(!r.repush_scheduled);
    assert!(!is_dirty(&e.db), "采纳不标脏");
    assert_stable_for_two_rounds(&e);
}

/// F1 情形 2：cloud 补传前的 GET 之后、PUT 之前，A 的补传先到（A 先收到了 O 的上传）：If-Match
/// 412 → 重新 GET 合并时采纳 A 的 6 → 推出去的是 6；两轮往返稳定。
#[test]
fn newer_move_arriving_during_the_repush_is_adopted_on_412_retry() {
    let e = env(MockDav::start());
    f1_cloud_after_old_device(&e);
    let a_doc = pc_doc_lists(vec![f1_a_version()], f1_lists(), vec![], vec![]);
    e.mock
        .with(|s| s.before_put = Some(Box::new(move |s| s.write_doc(&a_doc))));
    let report = push::push_once(&e.ctx).unwrap();
    assert_eq!(report.attempts, 2, "第一次 PUT 412，重新合并后成功");
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_owner(&remote, 1), (json!(6), json!(F1_T1)));
    assert_eq!(remote_todo(&remote, 1).unwrap()["title"], "Z-旧设备改");
    assert_eq!(local_owner(&e.db, "1"), (json!(6), json!(F1_T1)));
    assert_stable_for_two_rounds(&e);
}

/// F1 在忽略前置条件的服务端（nginx）：cloud 的补传盖掉了 A 的补传，远端回到 5@t0。A 看到远端那一版
/// 的归属比自己旧，再补传一次（§13-6；§12 时远端"已知"就不补传，永久分叉）；cloud 随后采纳 6。
#[test]
fn newer_move_overwritten_by_a_stale_repush_still_converges() {
    let e = env(MockDav::start_nginx());
    f1_cloud_after_old_device(&e);
    let a_doc = pc_doc_lists(vec![f1_a_version()], f1_lists(), vec![], vec![]);
    e.mock
        .with(|s| s.before_put = Some(Box::new(move |s| s.write_doc(&a_doc))));
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        remote_owner(&e.mock.doc().unwrap(), 1),
        (json!(5), json!(F1_T0)),
        "nginx 忽略 If-Match：cloud 的 PUT 盖掉了 A 的补传"
    );

    // A 拉到这份文档：记录平局，归属仍是自己的 6@t1，远端那一版落后 → 再补传
    e.mock.put_doc(&pc_doc_lists(
        vec![f1_a_version()],
        f1_lists(),
        vec![],
        vec![],
    ));
    let r = pull::pull_once_with(&e.ctx, true).unwrap();
    assert_eq!(r.stats.list_ids_adopted, 1);
    assert!(!r.repush_scheduled);
    assert_eq!(local_owner(&e.db, "1"), (json!(6), json!(F1_T1)));
    assert_stable_for_two_rounds(&e);
}

/// §13-3：一样新（listUpdatedAt 相同）但 listId 不同 → 两端都取较大的 listId：cloud 持有较大值的
/// 那条补传一次，持有较小值的那条直接采纳；之后两轮往返稳定。
#[test]
fn same_time_ownerships_converge_on_the_larger_list_id() {
    let e = env(MockDav::start());
    let t0 = "2026-11-01 10:00:00";
    let lists = vec![
        pc_default_list(),
        pc_list(5, "工作", 1, t0),
        pc_list(6, "生活", 2, t0),
    ];
    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo_in(1, "A", t0, 6), pc_todo_in(2, "B", t0, 5)],
        lists.clone(),
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();

    // 另一个写入方的同一秒：1 在 5、2 在 6（记录版本也相同）
    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo_in(1, "A", t0, 5), pc_todo_in(2, "B", t0, 6)],
        lists,
        vec![],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.list_ids_adopted, 1);
    assert_eq!(
        local_owner(&e.db, "1"),
        (json!(6), json!(t0)),
        "本地的 6 较大：保留"
    );
    assert_eq!(
        local_owner(&e.db, "2"),
        (json!(6), json!(t0)),
        "远端的 6 较大：采纳"
    );
    assert!(r.repush_scheduled, "远端的 1 落后");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_owner(&remote, 1), (json!(6), json!(t0)));
    assert_eq!(remote_owner(&remote, 2), (json!(6), json!(t0)));
    assert_stable_for_two_rounds(&e);
}

/// §13-11（F6）：畸形记录（listId 是字符串）不参与归属合并：cloud 不从它采纳；它在记录级胜出时
/// 归属取本地合法的那个，并补传一次；之后两轮往返稳定，不来回推送。
#[test]
fn malformed_remote_records_never_lend_their_list_id() {
    let e = env(MockDav::start());
    let t0 = "2026-11-01 10:00:00";
    let lists = vec![pc_default_list(), pc_list(5, "工作", 1, t0)];
    e.mock.put_doc(&pc_doc_lists(
        vec![pc_todo(1, "A", t0, vec![]), pc_todo_in(2, "B", t0, 5)],
        lists.clone(),
        vec![],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();

    let mut a = pc_todo(1, "A", t0, vec![]);
    a["listId"] = json!("5");
    let mut b = pc_todo(2, "B-改", &ts(-5), vec![]);
    b["listId"] = json!("1");
    b["listUpdatedAt"] = json!(ts(-5));
    e.mock
        .put_doc(&pc_doc_lists(vec![a, b], lists, vec![], vec![]));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert_eq!(r.stats.list_ids_adopted, 0);
    assert_eq!(
        local_owner(&e.db, "1"),
        (Value::Null, Value::Null),
        "不从畸形记录采纳"
    );
    assert_eq!(local_todo(&e.db, "2")["title"], "B-改", "记录级照旧");
    assert_eq!(
        local_owner(&e.db, "2"),
        (json!(5), json!(t0)),
        "归属仍是本地合法的那个"
    );
    assert!(r.repush_scheduled, "远端那一版的归属畸形、本地已知 → 补传");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(remote_owner(&remote, 1), (Value::Null, Value::Null));
    assert_eq!(remote_owner(&remote, 2), (json!(5), json!(t0)));
    assert_stable_for_two_rounds(&e);
}

// =============================================================================
// 字段组版本（同步契约 §3.3.1）：排序与提醒不跟着整条记录的 updatedAt 走
// =============================================================================

const TODAY: &str = "2026-12-24 09:30:00";
const TOMORROW: &str = "2026-12-25 09:30:00";

/// 新版 PC 写出的重复提醒待办 1（带子任务 11），`sort` / `remind` = (版本, 值)。
fn pc_stamped(updated_at: &str, sort: (&str, i64), remind: (&str, &str)) -> Value {
    let mut sub = pc_subtask(11, 1, "子", updated_at);
    sub["sortOrder"] = json!(sort.1);
    sub["sortStamp"] = json!(format!("{}|{}", sort.0, sort.1));
    let mut t = pc_todo(1, "A", updated_at, vec![sub]);
    t["sortOrder"] = json!(sort.1);
    t["notifyAt"] = json!(remind.1);
    t["repeatEnabled"] = json!(true);
    t["repeatType"] = json!("daily");
    t["sortStamp"] = json!(format!("{}|{}", sort.0, sort.1));
    t["remindStamp"] = json!(format!("{}|{}|0|0|1|daily|1||", remind.0, remind.1));
    t
}

/// 旧版 PC / 手机写出同一条：不认识章，丢掉。
fn without_stamps(mut todo: Value) -> Value {
    let strip = |v: &mut Value| crate::field_groups::strip_stamps(v.as_object_mut().unwrap());
    strip(&mut todo);
    for sub in todo["subtasks"].as_array_mut().unwrap() {
        strip(sub);
    }
    todo
}

/// `(待办排序, 子任务排序, 提醒时间)`
fn fields(todo: &Value, sub: &Value) -> (i64, i64, String) {
    (
        todo["sortOrder"].as_i64().unwrap(),
        sub["sortOrder"].as_i64().unwrap(),
        todo["notifyAt"].as_str().unwrap().to_string(),
    )
}

fn local_fields(db: &Db) -> (i64, i64, String) {
    let row = db.with_conn(|c| repo::get_subtask(c, "11")).unwrap();
    fields(
        &local_todo(db, "1"),
        &serde_json::from_str(&row.unwrap().data_json).unwrap(),
    )
}

fn remote_fields(mock: &MockDav) -> (i64, i64, String) {
    let t = remote_todo(&mock.doc().unwrap(), 1).unwrap();
    fields(&t, &t["subtasks"][0])
}

/// PC 拖动排序、提醒到点推进（`updatedAt` 都没变）→ 云端采纳，不为它推送；旧版 PC 随后带回丢了章的旧副本 →
/// 云端补传一次改回来；带回内容相同的副本则不补传。两种服务端上都没有多余的 PUT。
#[test]
fn order_and_reminder_changes_settle_without_extra_uploads() {
    let t0 = "2026-12-01 10:00:00";
    for start in [MockDav::start_apache, MockDav::start_nginx] {
        let e = env(start());
        let old = pc_stamped(t0, (t0, 1), (t0, TODAY));
        let new = pc_stamped(t0, ("2026-12-02 10:00:00", 7), (t0, TOMORROW));
        e.mock.put_doc(&pc_doc(vec![old.clone()], vec![]));
        pull::pull_once_with(&e.ctx, true).unwrap();

        let expected = (7, 7, TOMORROW.to_string());
        e.mock.put_doc(&pc_doc(vec![new.clone()], vec![]));
        let r = pull::pull_once_with(&e.ctx, true).unwrap();
        assert_eq!(r.stats.fields_adopted, 2);
        assert_eq!(local_fields(&e.db), expected);
        assert_eq!(local_todo(&e.db, "1")["updatedAt"], t0);
        assert!(!r.repush_scheduled);
        assert_stable_for_two_rounds(&e);

        e.mock.clear_log();
        let stale = pc_doc(vec![without_stamps(old)], vec![]);
        e.mock.put_doc(&stale);
        assert!(pull::pull_once_with(&e.ctx, true).unwrap().repush_scheduled);
        assert_eq!(local_fields(&e.db), expected);
        assert!(push::push_once(&e.ctx).unwrap().pushed);
        assert_eq!(remote_fields(&e.mock), expected);
        assert_stable_for_two_rounds(&e);

        let same = pc_doc(vec![without_stamps(new)], vec![]);
        e.mock.put_doc(&same);
        assert!(!pull::pull_once_with(&e.ctx, true).unwrap().repush_scheduled);
        assert_stable_for_two_rounds(&e);
    }
}

/// 云端自己的写入（只改排序、只改提醒、删清单移动）推一次就稳定，不会反复推。
#[test]
fn local_field_edits_are_pushed_once() {
    let t0 = "2026-12-01 10:00:00";
    for start in [MockDav::start_apache, MockDav::start_nginx] {
        let e = env(start());
        let mut todo = pc_stamped(t0, (t0, 1), (t0, TODAY));
        todo["listId"] = json!(5);
        todo["listUpdatedAt"] = json!(t0);
        let lists = vec![pc_default_list(), pc_list(5, "工作", 1, t0)];
        let doc = pc_doc_lists(vec![todo], lists, vec![], vec![]);
        e.mock.put_doc(&doc);
        pull::pull_once_with(&e.ctx, true).unwrap();
        for edit in [json!({"sortOrder": 4}), json!({"notifyAt": TOMORROW})] {
            api_patch_todo(&e.db, "1", edit);
            assert!(push::push_once(&e.ctx).unwrap().pushed);
            assert_stable_for_two_rounds(&e);
        }
        api_delete_list(&e.db, "5");
        assert!(push::push_once(&e.ctx).unwrap().pushed);
        assert_stable_for_two_rounds(&e);
        assert_eq!(remote_fields(&e.mock), (4, 1, TOMORROW.to_string()));
        assert_eq!(remote_owner(&e.mock.doc().unwrap(), 1).0, json!(1));
    }
}

/// 从不认识章的旧版 cloud 升级：旧版按 `updatedAt` 比，忽略了 PC 的拖动与推进，却照样把那份文档记成了基准；
/// 升级后第一次拉取是全量的，补上它们。旧版自己改过提醒却没重新盖章的记录按那次修改算，不会被当成旧的丢掉。
#[test]
fn upgrade_from_cloud_without_stamps_catches_up_with_the_remote() {
    let e = env(MockDav::start());
    let t0 = "2026-12-01 10:00:00";
    let remote = pc_stamped(t0, ("2026-12-02 10:00:00", 7), (t0, TOMORROW));
    let mut second = pc_stamped(t0, (t0, 2), (t0, TODAY));
    second["id"] = json!(2);
    second["subtasks"] = json!([]);
    e.mock
        .put_doc(&pc_doc(vec![remote, second.clone()], vec![]));
    let etag = e.mock.with(|s| s.etag_of(SYNC_DATA_FILE)).unwrap();
    // 旧版留下的缓存：1 停在旧内容（没有章）；2 被 AI 改了提醒时间，章还是 PC 盖的那个
    let mut first = without_stamps(pc_stamped(t0, (t0, 1), (t0, TODAY)));
    let sub = first["subtasks"][0].take();
    first.as_object_mut().unwrap().remove("subtasks");
    let edited_at = "2026-12-03 10:00:00";
    second["notifyAt"] = json!("2026-12-24 08:00:00");
    second["updatedAt"] = json!(edited_at);
    second.as_object_mut().unwrap().remove("subtasks");
    e.db.with_conn(|c| -> rusqlite::Result<()> {
        repo::upsert_todo(c, "1", &first.to_string(), t0)?;
        repo::upsert_subtask(c, "11", "1", &sub.to_string(), t0)?;
        repo::upsert_todo(c, "2", &second.to_string(), edited_at)?;
        repo::mark_dirty(c)?;
        repo::set_meta(c, mk::BASE_ETAG, &etag)?;
        repo::set_meta(c, mk::REMOTE_ENVELOPE, "{}")?;
        repo::set_meta(c, mk::PASSPHRASE_CHECK, "null")?;
        repo::delete_meta(c, "stamps_base_reset_v1")
    })
    .unwrap();
    // 升级后重启
    e.db.with_conn(|c| crate::db::schema::init(c)).unwrap();

    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        sync_data_calls(&e.mock)[0],
        ("GET".to_string(), 200),
        "升级后第一次 GET 不带 If-None-Match"
    );
    assert_eq!(local_fields(&e.db), (7, 7, TOMORROW.to_string()));
    assert_eq!(remote_fields(&e.mock), (7, 7, TOMORROW.to_string()));
    let second = remote_todo(&e.mock.doc().unwrap(), 2).unwrap();
    assert_eq!(second["notifyAt"], "2026-12-24 08:00:00");
    let content = "2026-12-24 08:00:00|0|0|1|daily|1||";
    let version = read_stamp(second["remindStamp"].as_str(), content, edited_at);
    assert_eq!(version.as_deref(), Some(edited_at));
    assert_stable_for_two_rounds(&e);
}

/// §13-10：清单墓碑永不过期。早于 todo 墓碑保留期（30 天）的清单墓碑照样合并进来、照样写出，推送后的
/// 本地清理也不动它；长期离线的设备带回已删的清单时不会复活。todo 墓碑照旧只留 30 天。
#[test]
fn list_tombstones_older_than_the_retention_are_kept_and_propagated() {
    let e = env(MockDav::start());
    let sixty_days_ago = ts(-60 * 24 * 60);
    e.mock.put_doc(&pc_doc_lists(
        vec![],
        vec![pc_default_list()],
        vec![json!({"entityId": 5, "deletedAt": sixty_days_ago})],
        vec![json!({"entityType": "todo", "entityId": 9, "deletedAt": sixty_days_ago})],
    ));
    pull::pull_once(&e.ctx).unwrap();
    api_create_todo(&e.db, 100, "from AI");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(
        remote_list_tombstone_ids(&remote),
        vec![5],
        "推送后照样写出"
    );
    assert_eq!(remote["tombstones"], json!([]), "todo 墓碑照旧 30 天");
    let stones = e.db.with_conn(|c| repo::all_list_tombstones(c)).unwrap();
    assert_eq!(stones.len(), 1, "推送后的本地清理不动清单墓碑");

    // 长期离线的设备（在忽略前置条件的服务端上）整包覆盖：带回清单 5（它离线前的版本），
    // 文档里没有清单墓碑；其余内容与远端相同
    e.mock.put_doc(&pc_doc_lists(
        vec![remote_todo(&remote, 100).unwrap()],
        vec![pc_default_list(), pc_list(5, "工作", 1, &ts(-90 * 24 * 60))],
        vec![],
        vec![],
    ));
    let r = pull::pull_once(&e.ctx).unwrap();
    assert!(local_list_name(&e.db, "5").is_none(), "已删的清单不复活");
    assert!(r.repush_scheduled, "远端缺清单墓碑 → 补传");
    push::push_once(&e.ctx).unwrap();
    let remote = e.mock.doc().unwrap();
    assert_eq!(
        remote_list_names(&remote),
        vec![(1, "待办清单".to_string())]
    );
    assert_eq!(remote_list_tombstone_ids(&remote), vec![5]);
    assert_stable_for_two_rounds(&e);
}

// =============================================================================
// 端到端加密：口令与基准的绑定
// =============================================================================

const PASS: &str = "正确-passphrase";

/// 像配了口令的 PC 一样写 sync-data。
fn put_encrypted_doc(mock: &MockDav, doc: &Value, passphrase: &str) {
    let gz = gzip(doc.to_string().as_bytes()).unwrap();
    let sealed = crypto::encrypt(&gz, passphrase).unwrap();
    mock.with(|s| s.write(SYNC_DATA_FILE, sealed));
}

/// 远端必须是密文，并且能用 `passphrase` 解开。
fn encrypted_doc(mock: &MockDav, passphrase: &str) -> Value {
    let body = mock.file(SYNC_DATA_FILE).unwrap();
    assert!(crypto::is_encrypted(&body), "远端必须是密文");
    let gz = crypto::decrypt(&body, passphrase).unwrap();
    serde_json::from_str(&gunzip(&gz).unwrap()).unwrap()
}

/// PC 与 cloud 用 `PASS` 加密同步过一轮、cloud 已有基准的状态。
fn synced_encrypted_env() -> Env {
    let e = env_with_passphrase(MockDav::start(), Some(PASS));
    put_encrypted_doc(
        &e.mock,
        &pc_doc(vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])], vec![]),
        PASS,
    );
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("A"));
    e
}

/// 口令对不上：拉取与推送都报错（错误说明怎么办），什么都不上传，本地改动保持待推送。
fn assert_refuses_to_push(e: &Env, expected_hint: &str) {
    let before = e.mock.file(SYNC_DATA_FILE).unwrap();
    e.mock.clear_log();
    let pushed = push::push_once(&e.ctx);
    assert_eq!(e.mock.count("PUT", ""), 0, "口令不对时绝不上传");
    assert!(pushed.is_err());
    assert!(pull::pull_once(&e.ctx).is_err());
    assert_eq!(e.mock.file(SYNC_DATA_FILE).unwrap(), before);
    assert!(is_dirty(&e.db), "本地改动留着等口令改对");
    for key in [mk::LAST_PULL_ERROR, mk::LAST_PUSH_ERROR] {
        let err = meta(&e.db, key).unwrap();
        assert!(
            err.contains("sync_passphrase") && err.contains(expected_hint),
            "{}: {}",
            key,
            err
        );
    }
}

/// 去掉口令后重启：远端没变（基准 ETag 仍匹配），但密文不能被明文覆盖。
#[test]
fn removed_passphrase_never_replaces_ciphertext_with_plaintext() {
    let e = restart(synced_encrypted_env(), None);
    api_create_todo(&e.db, 100, "from AI");
    assert_refuses_to_push(&e, "没有配置");
}

/// 写错口令后重启：不能用错误的口令重新加密远端；改回正确口令后照常合并并推送。
#[test]
fn wrong_passphrase_never_reencrypts_the_remote_and_recovers_once_fixed() {
    let e = restart(synced_encrypted_env(), Some("typo"));
    api_create_todo(&e.db, 100, "from AI");
    assert_refuses_to_push(&e, "解不开");

    let e = restart(e, Some(PASS));
    assert!(push::push_once(&e.ctx).unwrap().dirty_cleared);
    assert_eq!(remote_ids(&encrypted_doc(&e.mock, PASS)), vec![1, 100]);
    assert_eq!(meta(&e.db, mk::LAST_PUSH_ERROR), None);
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(meta(&e.db, mk::LAST_PULL_ERROR), None);
}

/// 新加口令而远端还是明文：不等下一次写入，拉取时就安排一次重推把远端转成密文（与 PC 一致），
/// 之后不再重复上传。
#[test]
fn new_passphrase_converts_the_plaintext_remote_to_ciphertext() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    assert!(!is_dirty(&e.db));

    let e = restart(e, Some(PASS));
    assert!(pull::pull_once(&e.ctx).unwrap().repush_scheduled);
    assert!(push::push_once(&e.ctx).unwrap().dirty_cleared);
    assert_eq!(remote_ids(&encrypted_doc(&e.mock, PASS)), vec![1]);

    e.mock.clear_log();
    let r = pull::pull_once_with(&e.ctx, true).unwrap();
    assert!(!r.repush_scheduled && !is_dirty(&e.db));
    assert_eq!(sync_data_calls(&e.mock), vec![("GET".to_string(), 200)]);
}

/// 口令没变：重启后照常用基准 ETag（304），加密往返不丢内容。
#[test]
fn unchanged_passphrase_keeps_the_base_across_restarts() {
    let e = restart(synced_encrypted_env(), Some(PASS));
    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    assert_eq!(
        sync_data_calls(&e.mock),
        vec![("GET".to_string(), 304), ("PUT".to_string(), 204)]
    );
    let remote = encrypted_doc(&e.mock, PASS);
    assert_eq!(remote_ids(&remote), vec![1, 100]);

    // PC 在这个版本上继续改，cloud 照常合并
    let mut next = remote.clone();
    for t in next["todos"].as_array_mut().unwrap() {
        if t["id"] == json!(1) {
            t["title"] = json!("A2");
            t["updatedAt"] = json!("2026-10-01 11:00:00");
        }
    }
    put_encrypted_doc(&e.mock, &next, PASS);
    assert!(pull::pull_once(&e.ctx).unwrap().changed);
    assert_eq!(todo_title(&e.db, "1").as_deref(), Some("A2"));

    let e = restart(e, Some(PASS));
    e.mock.clear_log();
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(sync_data_calls(&e.mock), vec![("GET".to_string(), 304)]);
}

/// 改口令之后还没成功拉取过就反复重启（WebDAV 离线）：校验值已经换成新口令的，但基准也已作废，
/// 恢复后的第一次 GET 仍是无条件的，绕不过验证。
#[test]
fn restarts_while_offline_do_not_bypass_the_passphrase_check() {
    let mut e = synced_encrypted_env();
    for _ in 0..2 {
        e = restart(e, None);
        e.mock.add_fault("GET", "sync-data", 503, 1);
        assert!(pull::pull_once(&e.ctx).is_err());
    }
    let e = restart(e, None);
    api_create_todo(&e.db, 100, "from AI");
    assert_refuses_to_push(&e, "没有配置");
}

/// 从没有口令校验值的版本升级：当作未知，作废一次基准；口令对就照常合并推送，只多一次全量 GET。
#[test]
fn upgrade_without_a_passphrase_check_verifies_the_remote_once() {
    let forget_check = |e: &Env| {
        e.db.with_conn(|c| {
            repo::delete_meta(c, mk::PASSPHRASE_CHECK).unwrap();
            repo::delete_meta(c, mk::BASE_ENCRYPTED).unwrap();
        })
    };
    let e = synced_encrypted_env();
    forget_check(&e);
    let e = restart(e, Some("typo"));
    api_create_todo(&e.db, 100, "from AI");
    assert_refuses_to_push(&e, "解不开");

    forget_check(&e);
    let e = restart(e, Some(PASS));
    e.mock.clear_log();
    push::push_once(&e.ctx).unwrap();
    pull::pull_once(&e.ctx).unwrap();
    assert_eq!(
        sync_data_calls(&e.mock),
        vec![
            ("GET".to_string(), 200),
            ("PUT".to_string(), 204),
            ("GET".to_string(), 304),
        ]
    );
    assert_eq!(remote_ids(&encrypted_doc(&e.mock, PASS)), vec![1, 100]);
}

/// 纵深防御：就算口令变化没被发现、写前 GET 命中 304，已知基准是密文而没配口令时也拒绝推送。
#[test]
fn known_ciphertext_base_is_never_overwritten_with_plaintext() {
    let e = env(MockDav::start());
    e.mock.put_doc(&pc_doc(
        vec![pc_todo(1, "A", "2026-10-01 10:00:00", vec![])],
        vec![],
    ));
    pull::pull_once(&e.ctx).unwrap();
    e.db.with_conn(|c| repo::set_meta(c, mk::BASE_ENCRYPTED, "true"))
        .unwrap();
    api_create_todo(&e.db, 100, "from AI");
    e.mock.clear_log();
    let err = push::push_once(&e.ctx).unwrap_err().to_string();
    assert!(err.contains("sync_passphrase"), "{}", err);
    assert_eq!(sync_data_calls(&e.mock), vec![("GET".to_string(), 304)]);
    assert!(is_dirty(&e.db));

    // 远端文件被删掉：没有密文要保护了，照常首次上传
    e.mock.with(|s| s.files.remove(SYNC_DATA_FILE));
    push::push_once(&e.ctx).unwrap();
    assert_eq!(remote_ids(&e.mock.doc().unwrap()), vec![1, 100]);
}
