//! 字段组版本（契约 `.trellis/spec/backend/sync-protocol.md` §3.3.1）的端到端测试：几台设备各一个内存库，经同一个
//! mock WebDAV 同步。

use super::*;
use crate::db::{
    CreateSubTaskRequest, CreateTodoRequest, SubTask, UpdateSubTaskRequest, UpdateTodoRequest,
};
use crate::{reminder, todo};
use chrono::Timelike;
use std::collections::HashMap;

/// 各次改动的时刻，按先后
const T: [&str; 6] = [
    "2026-10-01 09:00:00",
    "2026-10-02 09:00:00",
    "2026-10-03 09:00:00",
    "2026-10-04 09:00:00",
    "2026-10-05 09:00:00",
    "2026-10-06 09:00:00",
];

/// 记录里表示"什么时候改的"的列
const VERSION_COLUMNS: [(&str, &str); 8] = [
    ("todos", "created_at"),
    ("todos", "updated_at"),
    ("todos", "list_updated_at"),
    ("todos", "sort_updated_at"),
    ("todos", "remind_updated_at"),
    ("subtasks", "created_at"),
    ("subtasks", "updated_at"),
    ("subtasks", "sort_updated_at"),
];

/// 在 `when` 这一刻做一次改动：先照常执行（版本都是现在），再把这次写下的版本改成 `when`。
/// 各设备改动的先后由 `when` 决定，不用真的等
fn at<R>(db: &Database, when: &str, op: impl FnOnce() -> R) -> R {
    // 用 SQLite 的"现在"：Windows 上它取的时钟比 `now_local` 的粗，刚跨过一秒时可能还停在上一秒
    let before: String = db
        .with_connection(|c| {
            c.query_row("SELECT datetime('now', 'localtime')", [], |row| row.get(0))
        })
        .unwrap();
    let out = op();
    db.with_connection(|c| {
        for (table, column) in VERSION_COLUMNS {
            c.execute(
                &format!("UPDATE {table} SET {column} = ?1 WHERE {column} >= ?2"),
                [when, &before],
            )?;
        }
        Ok(())
    })
    .unwrap();
    out
}

/// 与 `fx` 用同一个远端的另一台设备
fn device<'a>(fx: &'a Fixture, db: &'a Database, name: &str) -> SyncEngine<'a> {
    SyncEngine {
        db,
        device_id: name.to_string(),
        ..fx.engine()
    }
}

fn create(db: &Database, title: &str, notify_at: Option<&str>) -> i64 {
    todo::create(
        db,
        &CreateTodoRequest {
            title: title.to_string(),
            description: None,
            color: "#EF4444".to_string(),
            quadrant: 1,
            notify_at: notify_at.map(str::to_string),
            notify_before: None,
            start_time: None,
            end_time: None,
            list_id: None,
        },
    )
    .unwrap()
    .id
}

/// 编辑表单保存；没写的字段不提交
fn edit(db: &Database, id: i64, fields: Value) {
    let request: UpdateTodoRequest = serde_json::from_value(fields).unwrap();
    todo::update(db, id, &request).unwrap();
}

fn edit_subtask(db: &Database, id: i64, fields: Value) {
    let request: UpdateSubTaskRequest = serde_json::from_value(fields).unwrap();
    todo::update_subtask(db, id, &request).unwrap();
}

fn get(db: &Database, id: i64) -> Todo {
    todo::get(db, id).unwrap()
}

/// 本机墙钟 `minutes` 分钟之后（负数 = 之前）
fn minutes_from_now(minutes: i64) -> String {
    crate::db::time::format_canonical(
        &(chrono::Local::now().naive_local() + chrono::Duration::minutes(minutes)),
    )
}

/// 到点的提醒全部弹出
fn fire_due(db: &Database) {
    reminder::run_due(db, &mut |_| Ok(())).unwrap();
}

/// 待办的列表顺序（id）
fn order(db: &Database) -> Vec<i64> {
    todo::list(db).unwrap().into_iter().map(|t| t.id).collect()
}

/// 提醒到点只推进提醒：别的设备刚改好、本机还没拉到的描述不能被本机的旧副本盖掉
#[test]
fn a_reminder_that_fires_keeps_the_text_synced_by_another_device() {
    let fx = Fixture::new("groups-reminder");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let notify_at = minutes_from_now(-1);
    let id = at(&fx.db, T[0], || {
        let id = create(&fx.db, "交周报", Some(&notify_at));
        edit(
            &fx.db,
            id,
            json!({"description": "旧描述", "repeatEnabled": true, "repeatType": "daily",
                   "repeatInterval": 1}),
        );
        id
    });
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    at(&phone_db, T[1], || {
        edit(&phone_db, id, json!({"description": "手机上写的新描述"}))
    });
    phone.sync(false).unwrap();
    at(&fx.db, T[2], || fire_due(&fx.db));
    let advanced = get(&fx.db, id).notify_at;
    assert!(
        advanced.as_deref() > Some(notify_at.as_str()),
        "前提：推进到了下一次"
    );
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    for db in [&fx.db, &phone_db] {
        let t = get(db, id);
        assert_eq!(t.description.as_deref(), Some("手机上写的新描述"));
        assert_eq!(t.notify_at, advanced, "推进照样传到另一台");
        assert!(!t.notified);
    }
}

/// 置顶 / 拖动会改一串待办的排序：其中任何一条的内容在别处刚改过都要留下
#[test]
fn moving_a_todo_to_the_top_keeps_edits_synced_by_another_device() {
    let fx = Fixture::new("groups-reorder");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let ids: Vec<i64> = at(&fx.db, T[0], || {
        (0..5)
            .map(|i| create(&fx.db, &format!("第 {i} 条"), None))
            .collect()
    });
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    at(&phone_db, T[1], || {
        edit(
            &phone_db,
            ids[1],
            json!({"description": "手机上写的新描述"}),
        )
    });
    phone.sync(false).unwrap();
    let on_top = vec![ids[4], ids[0], ids[1], ids[2], ids[3]];
    at(&fx.db, T[2], || todo::reorder(&fx.db, &on_top).unwrap());
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    for db in [&fx.db, &phone_db] {
        assert_eq!(
            get(db, ids[1]).description.as_deref(),
            Some("手机上写的新描述")
        );
        assert_eq!(order(db), on_top, "置顶照样传到另一台");
    }
}

/// 反过来：拿着旧排序的设备后来改了标题，不能把别处刚拖好的顺序带回去
#[test]
fn editing_a_stale_copy_keeps_the_order_set_by_another_device() {
    let fx = Fixture::new("groups-stale-order");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let ids: Vec<i64> = at(&fx.db, T[0], || {
        (0..3)
            .map(|i| create(&fx.db, &format!("第 {i} 条"), None))
            .collect()
    });
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    let on_top = vec![ids[2], ids[0], ids[1]];
    at(&fx.db, T[1], || todo::reorder(&fx.db, &on_top).unwrap());
    pc.sync(false).unwrap();
    at(&phone_db, T[2], || {
        edit(&phone_db, ids[2], json!({"title": "手机上改的标题"}))
    });
    phone.sync(false).unwrap();
    pc.sync(false).unwrap();

    for db in [&fx.db, &phone_db] {
        assert_eq!(get(db, ids[2]).title, "手机上改的标题");
        assert_eq!(order(db), on_top);
    }
}

/// 手机隔了一段时间打开：先结算到点的提醒、后同步。电脑上改过的标题、描述、完成状态都要留下
#[test]
fn settling_reminders_before_syncing_keeps_the_edits_of_another_device() {
    let fx = Fixture::new("groups-phone");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let notify_at = minutes_from_now(-1);
    let id = at(&fx.db, T[0], || create(&fx.db, "买菜", Some(&notify_at)));
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    at(&fx.db, T[1], || {
        edit(
            &fx.db,
            id,
            json!({"title": "买菜（改）", "description": "电脑上写的长描述", "completed": true}),
        )
    });
    pc.sync(false).unwrap();
    at(&phone_db, T[2], || fire_due(&phone_db));
    phone.sync(false).unwrap();
    pc.sync(false).unwrap();

    for db in [&fx.db, &phone_db] {
        let t = get(db, id);
        assert_eq!(t.title, "买菜（改）");
        assert_eq!(t.description.as_deref(), Some("电脑上写的长描述"));
        assert!(t.completed);
        assert!(t.notified, "提醒过的状态照样传到另一台");
    }
}

/// 一台改提醒时间、另一台按旧时间到点标成已提醒：新的时间留下，而且会再提醒
#[test]
fn a_new_reminder_time_beats_the_old_one_firing_elsewhere() {
    for edit_syncs_first in [true, false] {
        let fx = Fixture::new("groups-new-time");
        let phone_db = Database::new_in_memory().unwrap();
        let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
        let id = at(&fx.db, T[0], || {
            create(&fx.db, "吃药", Some(&minutes_from_now(-1)))
        });
        pc.sync(false).unwrap();
        phone.sync(false).unwrap();

        let tonight = minutes_from_now(600);
        at(&fx.db, T[1], || {
            edit(&fx.db, id, json!({"notifyAt": tonight}))
        });
        at(&phone_db, T[2], || fire_due(&phone_db));
        assert!(get(&phone_db, id).notified, "前提：手机按旧时间提醒过了");
        let (first, second) = if edit_syncs_first {
            (&pc, &phone)
        } else {
            (&phone, &pc)
        };
        first.sync(false).unwrap();
        second.sync(false).unwrap();
        first.sync(false).unwrap();

        for db in [&fx.db, &phone_db] {
            let t = get(db, id);
            assert_eq!(t.notify_at.as_deref(), Some(tonight.as_str()));
            assert!(!t.notified, "到新的时间还要提醒");
        }
    }
}

/// 子任务拖动排序：别处刚改的子任务正文、完成状态都要留下
#[test]
fn dragging_subtasks_keeps_their_edits_from_another_device() {
    let fx = Fixture::new("groups-subtasks");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let (id, subs) = at(&fx.db, T[0], || {
        let id = create(&fx.db, "旅行", None);
        let subs: Vec<SubTask> = ["护照", "机票", "酒店"]
            .iter()
            .map(|title| {
                todo::create_subtask(
                    &fx.db,
                    &CreateSubTaskRequest {
                        parent_id: id,
                        title: title.to_string(),
                        content: None,
                    },
                )
                .unwrap()
            })
            .collect();
        (id, subs)
    });
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    at(&phone_db, T[1], || {
        edit_subtask(
            &phone_db,
            subs[1].id,
            json!({"content": "手机上记的航班号", "completed": true}),
        )
    });
    phone.sync(false).unwrap();
    let dragged = vec![subs[2].id, subs[0].id, subs[1].id];
    at(&fx.db, T[2], || {
        todo::reorder_subtasks(&fx.db, &dragged).unwrap()
    });
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();

    for db in [&fx.db, &phone_db] {
        let t = get(db, id);
        let shown: Vec<i64> = t.subtasks.iter().map(|s| s.id).collect();
        assert_eq!(shown, dragged, "拖好的顺序照样传到另一台");
        assert_eq!(t.subtasks[2].content.as_deref(), Some("手机上记的航班号"));
        assert!(t.subtasks[2].completed);
    }
}

/// 移到另一个清单、删掉清单（其下待办移进默认清单）：只改归属，别处刚改的标题要留下
#[test]
fn moving_between_lists_keeps_edits_synced_by_another_device() {
    for delete_list in [false, true] {
        let fx = Fixture::new("groups-lists");
        let phone_db = Database::new_in_memory().unwrap();
        let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
        let work = lists::create(&fx.db, "工作").unwrap();
        let life = lists::create(&fx.db, "生活").unwrap();
        let id = at(&fx.db, T[0], || {
            let id = create(&fx.db, "原标题", None);
            todo::move_to_list(&fx.db, id, work.id).unwrap();
            id
        });
        pc.sync(false).unwrap();
        phone.sync(false).unwrap();

        at(&phone_db, T[1], || {
            edit(&phone_db, id, json!({"title": "手机上改的标题"}))
        });
        phone.sync(false).unwrap();
        let target = at(&fx.db, T[2], || {
            if delete_list {
                assert_eq!(lists::delete(&fx.db, work.id).unwrap(), 1);
                DEFAULT_LIST_ID
            } else {
                todo::move_to_list(&fx.db, id, life.id).unwrap();
                life.id
            }
        });
        pc.sync(false).unwrap();
        phone.sync(false).unwrap();

        for db in [&fx.db, &phone_db] {
            let t = get(db, id);
            assert_eq!(
                (t.title.as_str(), t.list_id),
                ("手机上改的标题", Some(target)),
                "删清单：{delete_list}"
            );
        }
    }
}

// ---- 上传次数：版本不同步时补传一次就停，不会来回 ----

/// 依次同步几轮，返回上传了几次
fn uploads(fx: &Fixture, engines: &[&SyncEngine<'_>], rounds: usize) -> usize {
    fx.clear_log();
    for _ in 0..rounds {
        for engine in engines {
            engine.sync(true).unwrap();
        }
    }
    fx.count(PUT_DOC)
}

/// 两台新版本设备：每种改动只由改的那一台上传一次，另一台拿到之后谁都不再上传
#[test]
fn each_kind_of_change_is_uploaded_exactly_once() {
    let fx = Fixture::new("groups-put-count");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let work = lists::create(&fx.db, "工作").unwrap();
    let (first, second, sub) = at(&fx.db, T[0], || {
        let first = create(&fx.db, "一", Some(&minutes_from_now(-1)));
        let second = create(&fx.db, "二", None);
        let sub = |title: &str| {
            let request = CreateSubTaskRequest {
                parent_id: first,
                title: title.to_string(),
                content: None,
            };
            todo::create_subtask(&fx.db, &request).unwrap().id
        };
        (first, second, [sub("甲"), sub("乙")])
    });
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();
    assert_eq!(uploads(&fx, &[&pc, &phone], 2), 0, "前提：已经一致");

    type Change<'a> = (&'a str, &'a dyn Fn(&Database));
    let changes: [Change; 6] = [
        ("置顶", &|db| todo::reorder(db, &[second, first]).unwrap()),
        ("提醒到点", &|db| fire_due(db)),
        ("移动清单", &|db| {
            todo::move_to_list(db, second, work.id).unwrap();
        }),
        ("子任务排序", &|db| {
            todo::reorder_subtasks(db, &[sub[1], sub[0]]).unwrap()
        }),
        ("改标题", &|db| {
            edit(db, first, json!({"title": "一（改）"}))
        }),
        ("改提醒时间", &|db| {
            edit(db, first, json!({"notifyAt": minutes_from_now(60)}))
        }),
    ];
    for (i, (what, change)) in changes.iter().enumerate() {
        // 两台轮流改
        let (db, engines) = if i % 2 == 0 {
            (&fx.db, [&pc, &phone])
        } else {
            (&phone_db, [&phone, &pc])
        };
        at(db, &format!("2026-10-02 09:0{i}:00"), || change(db));
        assert_eq!(uploads(&fx, &engines, 3), 1, "{what}");
        assert_eq!(snapshot(&fx.db), snapshot(&phone_db), "{what}");
    }
}

/// 全部待办（含子任务）除字段组版本以外的内容，按 id
fn snapshot(db: &Database) -> Vec<Value> {
    let mut todos = todo::list(db).unwrap();
    todos.sort_by_key(|t| t.id);
    todos
        .iter()
        .map(|t| serde_json::to_value(t).unwrap())
        .collect()
}

/// 还没升级的写入方：按 `updatedAt` 比整条（平局保留自己的），不认识章
struct OldDevice {
    todos: Vec<Value>,
    dirty: bool,
    /// 旧版 cloud 原样留着不认识的键、改字段时也不动它们；旧版 PC / 手机按自己的模型重新序列化，全部丢掉
    keeps_stamps: bool,
}

impl OldDevice {
    fn new(keeps_stamps: bool) -> Self {
        Self {
            todos: Vec::new(),
            dirty: false,
            keeps_stamps,
        }
    }

    fn edit(&mut self, id: i64, when: &str, fields: Value) {
        let todo = self.todos.iter_mut().find(|t| t["id"] == id).unwrap();
        for (key, value) in fields.as_object().unwrap() {
            todo[key] = value.clone();
        }
        todo["updatedAt"] = json!(when);
        self.dirty = true;
    }

    /// 与文档里的待办同步一次，返回是否上传（改了 `doc`）
    fn sync(&mut self, doc: &mut Vec<Value>) -> bool {
        adopt_newer(&mut self.todos, doc);
        if !self.keeps_stamps {
            self.todos.iter_mut().for_each(drop_stamps);
        }
        let ahead = self.todos.iter().any(|ours| {
            !doc.iter()
                .any(|t| t["id"] == ours["id"] && t["updatedAt"] == ours["updatedAt"])
        });
        let upload = std::mem::take(&mut self.dirty) || ahead;
        if upload {
            *doc = self.todos.clone();
        }
        upload
    }

    fn sync_with(&mut self, fx: &Fixture) -> bool {
        let mut doc = fx.remote();
        let mut todos = doc["todos"].as_array().unwrap().clone();
        let uploaded = self.sync(&mut todos);
        if uploaded {
            doc["todos"] = json!(todos);
            fx.other_device_writes(&doc);
        }
        uploaded
    }
}

fn adopt_newer(ours: &mut Vec<Value>, theirs: &[Value]) {
    for theirs in theirs {
        let Some(ours) = ours.iter_mut().find(|t| t["id"] == theirs["id"]) else {
            ours.push(theirs.clone());
            continue;
        };
        let mut subtasks = sync_store::value_subtasks(ours).to_vec();
        adopt_newer(&mut subtasks, sync_store::value_subtasks(theirs));
        if theirs["updatedAt"].as_str() > ours["updatedAt"].as_str() {
            *ours = theirs.clone();
        }
        if ours.get("subtasks").is_some() {
            ours["subtasks"] = json!(subtasks);
        }
    }
}

fn drop_stamps(record: &mut Value) {
    let fields = record.as_object_mut().unwrap();
    fields.remove("sortStamp");
    fields.remove("remindStamp");
    if let Some(subtasks) = fields.get_mut("subtasks").and_then(Value::as_array_mut) {
        subtasks.iter_mut().for_each(drop_stamps);
    }
}

/// 与旧版 PC / 手机混用：它看不到只改了排序的那次上传（`updatedAt` 没变），下次上传就把旧排序连同没有章的记录写回去。
/// 新版本认得出那是不知道新旧的副本：自己的排序留下、补传一次，之后谁都不再上传
#[test]
fn an_old_pc_writing_back_a_stale_order_is_repaired_by_one_upload() {
    let fx = Fixture::new("groups-old-pc");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let mut old = OldDevice::new(false);
    let ids: Vec<i64> = at(&fx.db, T[0], || {
        (0..4)
            .map(|i| create(&fx.db, &format!("第 {i} 条"), None))
            .collect()
    });
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();
    assert!(!old.sync_with(&fx), "第一次只是拿到数据");

    // 旧版本改的是没挪位置的最后一条：改挪过的，它的旧位置会随那次编辑胜出，两条排序值相同，
    // 先后只看 id，而同一毫秒里建的几条 id 先后是随机的
    let on_top = vec![ids[2], ids[0], ids[1], ids[3]];
    at(&fx.db, T[1], || todo::reorder(&fx.db, &on_top).unwrap());
    pc.sync(false).unwrap();
    old.edit(ids[3], T[2], json!({"title": "旧版本改的标题"}));
    assert!(old.sync_with(&fx));
    let written = todo_of(&fx.remote(), ids[2]);
    assert_eq!(written["sortOrder"], 2, "前提：旧排序被写了回去");
    assert!(written.get("sortStamp").is_none(), "前提：章被丢掉了");

    fx.clear_log();
    for engine in [&pc, &phone] {
        engine.sync(false).unwrap();
    }
    assert_eq!(fx.count(PUT_DOC), 1, "补传一次");
    for db in [&fx.db, &phone_db] {
        assert_eq!(order(db), on_top);
        assert_eq!(get(db, ids[3]).title, "旧版本改的标题");
    }
    // 旧版本拿到补传的文档：`updatedAt` 都一样，它不采纳、也不会再写回去
    for _ in 0..3 {
        assert!(!old.sync_with(&fx));
        assert_eq!(uploads(&fx, &[&pc, &phone], 1), 0, "不来回上传");
    }
}

/// 与旧版 cloud 混用：它改提醒时间时原样留着旧的章。章与内容对不上，就是盖章之后又改过：新的时间不丢，也不会来回上传
#[test]
fn a_reminder_changed_by_an_old_cloud_is_not_mistaken_for_a_stale_one() {
    let fx = Fixture::new("groups-old-cloud");
    let phone_db = Database::new_in_memory().unwrap();
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let mut cloud = OldDevice::new(true);
    let id = at(&fx.db, T[0], || {
        create(&fx.db, "吃药", Some(&minutes_from_now(-1)))
    });
    // 提醒改过一次：章上的版本是 T[1]，不是记录原来的版本
    let soon = minutes_from_now(-2);
    at(&fx.db, T[1], || edit(&fx.db, id, json!({"notifyAt": soon})));
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();
    cloud.sync_with(&fx);

    let tonight = minutes_from_now(600);
    cloud.edit(id, T[2], json!({"notifyAt": tonight}));
    assert!(cloud.sync_with(&fx));
    assert!(
        todo_of(&fx.remote(), id)["remindStamp"]
            .as_str()
            .unwrap()
            .contains(&soon),
        "前提：章还是旧的"
    );
    // 手机还没拿到新时间，按旧时间提醒过了
    at(&phone_db, T[3], || fire_due(&phone_db));
    for engine in [&phone, &pc] {
        engine.sync(false).unwrap();
    }
    cloud.edit(id, T[4], json!({"title": "吃药（饭后）"}));
    assert!(cloud.sync_with(&fx));
    for engine in [&phone, &pc] {
        engine.sync(false).unwrap();
    }

    for db in [&fx.db, &phone_db] {
        let t = get(db, id);
        assert_eq!(t.title, "吃药（饭后）");
        assert_eq!(t.notify_at.as_deref(), Some(tonight.as_str()));
        assert!(!t.notified, "到新的时间还要提醒");
    }
    assert!(!cloud.sync_with(&fx));
    assert_eq!(uploads(&fx, &[&pc, &phone], 2), 0, "不来回上传");
}

/// 升级后第一次同步（真的从 v31 的库迁移上来）。旧版本合并时只看 `updatedAt`：别的设备拖动过、提醒过的那份文档它看过却没采纳，
/// 基准也已经记成那一份。迁移作废基准，第一次同步无条件 GET，把漏掉的学到；内容本来就相同的不会为补章上传
#[test]
fn the_first_sync_after_upgrading_learns_what_the_old_version_ignored() {
    let fx = Fixture::new("groups-upgrade");
    let new_db = Database::new_in_memory().unwrap();
    let upgraded = device(&fx, &new_db, "upgraded");
    let ids: Vec<i64> = at(&new_db, T[0], || {
        (0..3)
            .map(|i| {
                create(
                    &new_db,
                    &format!("第 {i} 条"),
                    Some(&minutes_from_now(if i == 0 { -1 } else { 60 })),
                )
            })
            .collect()
    });
    upgraded.sync(false).unwrap();
    let first = fx.remote();
    let on_top = vec![ids[2], ids[0], ids[1]];
    at(&new_db, T[1], || {
        todo::reorder(&new_db, &on_top).unwrap();
        fire_due(&new_db);
    });
    upgraded.sync(false).unwrap();

    // 本机的旧版本：待办停在第一份文档，基准是第二份，没有未同步的变更
    let path = fx.dir.join("v31").join("data.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let etag = fx.server().files[SYNC_DATA_FILE].etag.clone();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        crate::db::migrations::run_migrations_to(&conn, 31).unwrap();
        for t in first["todos"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO todos (id, title, color, quadrant, notify_at, notified, sort_order,
                                    created_at, updated_at, list_id, list_updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    t["id"].as_i64(),
                    t["title"].as_str(),
                    t["color"].as_str(),
                    t["quadrant"].as_i64(),
                    t["notifyAt"].as_str(),
                    t["sortOrder"].as_i64(),
                    t["createdAt"].as_str(),
                    t["updatedAt"].as_str(),
                    t["listId"].as_i64(),
                    t["listUpdatedAt"].as_str(),
                ],
            )
            .unwrap();
        }
        conn.execute("UPDATE settings SET updated_at = '2026-01-01 00:00:00'", [])
            .unwrap();
        for (key, value) in [
            (KEY_REMOTE_ETAG, etag.as_str()),
            (KEY_LAST_SYNC_AT, "2026-10-02T10:00:00+08:00"),
            (
                KEY_SYNCED_SETTINGS_AT,
                first["settingsUpdatedAt"].as_str().unwrap(),
            ),
            (KEY_IMAGES_PENDING, "false"),
        ] {
            set_setting(&conn, key, value).unwrap();
        }
        let seq = sync_store::local_seq(&conn).unwrap();
        sync_store::set_synced_seq(&conn, seq).unwrap();
    }
    let db = Database::open(&path).unwrap();
    let this = device(&fx, &db, "just-upgraded");
    assert!(
        !this.read_pre_state().unwrap().dirty(),
        "前提：迁移不算本地变更"
    );

    fx.clear_log();
    let report = this.sync(false).unwrap();
    assert_eq!(
        fx.server().get_conditions.last(),
        Some(&(None, None)),
        "无条件 GET"
    );
    assert_eq!(report.status, SyncStatus::Pulled);
    assert_eq!(order(&db), on_top, "学到旧版本忽略掉的排序");
    assert!(get(&db, ids[0]).notified, "也学到已经提醒过");
    assert_eq!(snapshot(&db), snapshot(&new_db));

    assert_eq!(this.sync(false).unwrap().status, SyncStatus::NoChanges);
    assert_eq!(uploads(&fx, &[&upgraded, &this], 2), 0);
    drop(db);
}

/// 远端是旧版本写的（没有章）、内容与本机相同：不为补章上传，否则旧版本每传一次新版本就跟着多传一次
#[test]
fn a_remote_without_stamps_but_equal_content_is_left_alone() {
    let fx = Fixture::new("groups-no-stamps");
    let pc = fx.engine();
    at(&fx.db, T[0], || {
        let id = create(&fx.db, "一", Some(&minutes_from_now(60)));
        edit(&fx.db, id, json!({"sortOrder": 4}));
    });
    pc.sync(false).unwrap();
    let mut doc = fx.remote();
    assert!(doc["todos"][0]["sortStamp"].is_string() && doc["todos"][0]["remindStamp"].is_string());
    drop_stamps(&mut doc["todos"][0]);
    fx.other_device_writes(&doc);
    assert_eq!(uploads(&fx, &[&pc], 2), 0);
}

// ---- 看不懂的远端记录、重复的 id ----

/// 远端某条的提醒 / 排序写坏了（类型不对）：PC 整条跳过，本机的不动、远端的原样留着，也不会因此一直上传
#[test]
fn malformed_groups_on_the_remote_do_not_cause_repeated_uploads() {
    for (field, bad) in [
        ("notifyBefore", json!("很久")),
        ("sortOrder", json!({"at": 1})),
        ("notifyAt", json!("改天")),
    ] {
        for updated_at in [T[0], T[2]] {
            let fx = Fixture::new("groups-malformed");
            let pc = fx.engine();
            let id = at(&fx.db, T[0], || {
                create(&fx.db, "本机的", Some(&minutes_from_now(60)))
            });
            pc.sync(false).unwrap();
            let before = get(&fx.db, id);
            let mut doc = fx.remote();
            doc["todos"][0][field] = bad.clone();
            doc["todos"][0]["updatedAt"] = json!(updated_at);
            fx.other_device_writes(&doc);

            fx.clear_log();
            let report = pc.sync(false).unwrap();
            assert_eq!(report.records_skipped, 1, "{field}");
            assert_eq!(get(&fx.db, id), before, "{field}");
            assert_eq!(uploads(&fx, &[&pc], 3), 0, "{field} {updated_at}");
            assert_eq!(fx.remote()["todos"], doc["todos"], "原样留着");
        }
    }
}

/// 章本身写坏了只当作没有版本，记录照常合并
#[test]
fn malformed_stamps_count_as_missing() {
    for bad in [json!(5), json!(""), json!("昨天|1"), json!(null)] {
        let fx = Fixture::new("groups-bad-stamps");
        let pc = fx.engine();
        let id = at(&fx.db, T[0], || create(&fx.db, "一", None));
        pc.sync(false).unwrap();
        let mut doc = fx.remote();
        doc["todos"][0]["sortStamp"] = bad.clone();
        doc["todos"][0]["remindStamp"] = bad.clone();
        doc["todos"][0]["title"] = json!("别处改的");
        doc["todos"][0]["sortOrder"] = json!(8);
        doc["todos"][0]["updatedAt"] = json!(T[1]);
        fx.other_device_writes(&doc);
        pc.sync(false).unwrap();
        let t = get(&fx.db, id);
        assert_eq!((t.title.as_str(), t.sort_order), ("别处改的", 8), "{bad}");
        assert_eq!(uploads(&fx, &[&pc], 2), 0, "{bad}");
    }
}

/// 远端数组里同一个 id 出现多次、各自带着不同的排序：都参与比较，留下最新的，补传一次把文档整理好
#[test]
fn duplicate_remote_records_settle_after_one_upload() {
    for newest_first in [true, false] {
        let fx = Fixture::new("groups-duplicates");
        let pc = fx.engine();
        let id = at(&fx.db, T[0], || create(&fx.db, "一", None));
        pc.sync(false).unwrap();
        let mut doc = fx.remote();
        let mut copies: Vec<Value> = [(3, T[1]), (7, T[2])]
            .map(|(sort, at)| {
                let mut copy = doc["todos"][0].clone();
                copy["sortOrder"] = json!(sort);
                copy["sortStamp"] = json!(format!("{at}|{sort}"));
                copy
            })
            .into();
        if newest_first {
            copies.reverse();
        }
        doc["todos"] = json!(copies);
        fx.other_device_writes(&doc);
        fx.clear_log();
        pc.sync(false).unwrap();
        assert_eq!(get(&fx.db, id).sort_order, 7);
        assert_eq!(fx.count(PUT_DOC), 1);
        assert_eq!(remote_ids(&fx.remote()), vec![id]);
        assert_eq!(uploads(&fx, &[&pc], 2), 0);
    }
}

// ---- 强制操作与导入导出 ----

/// 一条待办（两条子任务）在两台设备上：远端 = 手机那一版，排序、提醒的版本都比电脑的新
fn diverged(fx: &Fixture, phone_db: &Database) -> (i64, [i64; 2]) {
    let phone = device(fx, phone_db, "phone");
    let (id, subs) = at(&fx.db, T[0], || {
        let id = create(&fx.db, "原标题", Some(&minutes_from_now(-1)));
        create(&fx.db, "另一条", None);
        let subs = ["甲", "乙"].map(|title| {
            let request = CreateSubTaskRequest {
                parent_id: id,
                title: title.to_string(),
                content: None,
            };
            todo::create_subtask(&fx.db, &request).unwrap().id
        });
        (id, subs)
    });
    fx.engine().sync(false).unwrap();
    phone.sync(false).unwrap();
    at(phone_db, T[3], || {
        edit(phone_db, id, json!({"sortOrder": 9}));
        todo::reorder_subtasks(phone_db, &[subs[1], subs[0]]).unwrap();
    });
    at(phone_db, T[4], || {
        edit(phone_db, id, json!({"notifyAt": minutes_from_now(600)}))
    });
    phone.sync(false).unwrap();
    // 电脑上改得更早，还没同步
    at(&fx.db, T[1], || {
        edit(
            &fx.db,
            id,
            json!({"notifyAt": minutes_from_now(90), "sortOrder": 5}),
        )
    });
    (id, subs)
}

/// 用云端覆盖本地：排序、提醒连同远端的版本照搬，哪怕本机的更新；之后同步不会再传回去
#[test]
fn force_pull_copies_the_groups_with_their_versions() {
    for stamped in [true, false] {
        let fx = Fixture::new("groups-force-pull");
        let phone_db = Database::new_in_memory().unwrap();
        let (id, _) = diverged(&fx, &phone_db);
        at(&fx.db, T[5], || edit(&fx.db, id, json!({"sortOrder": 6})));
        if !stamped {
            let mut doc = fx.remote();
            for todo in doc["todos"].as_array_mut().unwrap() {
                drop_stamps(todo);
            }
            fx.other_device_writes(&doc);
        }

        let pc = fx.engine();
        pc.force_pull().unwrap();
        assert_eq!(snapshot(&fx.db), snapshot(&phone_db));
        let (local, cloud) = (get(&fx.db, id), get(&phone_db, id));
        if stamped {
            assert_eq!(local, cloud, "连同版本");
        } else {
            assert_eq!(
                (local.sort_updated_at, local.remind_updated_at),
                (None, None),
                "没有章就是没有版本"
            );
        }
        assert_eq!(uploads(&fx, &[&pc], 2), 0);
    }
}

/// 用本地覆盖云端：别的设备手里的排序、提醒版本更新，推上去的也要在它们那里胜出
#[test]
fn force_push_wins_on_every_device_even_against_newer_groups() {
    let fx = Fixture::new("groups-force-push");
    let phone_db = Database::new_in_memory().unwrap();
    let (id, subs) = diverged(&fx, &phone_db);
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let mine = get(&fx.db, id);
    pc.force_push().unwrap();
    phone.sync(false).unwrap();

    for db in [&fx.db, &phone_db] {
        let t = get(db, id);
        assert_eq!((t.sort_order, &t.notify_at), (5, &mine.notify_at));
        let shown: Vec<i64> = t.subtasks.iter().map(|s| s.id).collect();
        assert_eq!(shown, subs, "子任务顺序也是本机的");
    }
    assert_eq!(snapshot(&fx.db), snapshot(&phone_db));
    assert_eq!(uploads(&fx, &[&phone, &pc], 2), 0);
}

/// 导入备份之后排序、提醒都以备份为准，哪怕别处（与本机）的版本更新；导出文件里没有这些版本
#[test]
fn importing_a_backup_wins_over_newer_groups() {
    let fx = Fixture::new("groups-import");
    let phone_db = Database::new_in_memory().unwrap();
    let (id, _) = diverged(&fx, &phone_db);
    let (pc, phone) = (fx.engine(), device(&fx, &phone_db, "phone"));
    let backup = crate::data::export_json(&fx.db).unwrap();
    for key in ["Stamp", "sortUpdatedAt", "remindUpdatedAt"] {
        assert!(!backup.contains(key), "{key} 不进导出文件");
    }
    let saved = get(&fx.db, id);

    // 拿到手机更新的排序、提醒之后，又把备份导回来
    pc.sync(false).unwrap();
    assert_eq!(get(&fx.db, id).sort_order, 9);
    // 手机时钟偏快：它改的排序版本比"现在"还晚
    fx.db
        .with_connection(|c| {
            c.execute(
                "UPDATE todos SET sort_updated_at = '2099-01-01 08:00:00' WHERE id = ?1",
                [id],
            )
        })
        .unwrap();
    pc.sync(false).unwrap();
    phone.sync(false).unwrap();
    crate::data::import_json(&fx.db, &backup).unwrap();
    let imported = get(&fx.db, id);
    assert_eq!(imported.updated_at, "2099-01-01 08:00:01");
    assert_eq!(
        imported.sort_updated_at.as_ref(),
        Some(&imported.updated_at)
    );
    assert_eq!(
        imported.remind_updated_at.as_ref(),
        Some(&imported.updated_at)
    );

    pc.sync(false).unwrap();
    phone.sync(false).unwrap();
    for db in [&fx.db, &phone_db] {
        let t = get(db, id);
        assert_eq!(
            (t.sort_order, &t.notify_at),
            (saved.sort_order, &saved.notify_at)
        );
    }
    assert_eq!(snapshot(&fx.db), snapshot(&phone_db));
}

// ---- 随机多设备模拟：真实的写入、合并与出文档，只把网络换成内存里的一份文档 ----

/// 第 `tick` 步的时刻
fn time(tick: u64) -> String {
    let s = tick * 10;
    format!("2026-10-01 09:{:02}:{:02}", s / 60, s % 60)
}

/// 简单的线性同余随机数：结果固定，失败能重现
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }

    fn pick(&mut self, items: &[i64]) -> i64 {
        items[self.below(items.len() as u64) as usize]
    }

    fn shuffled(&mut self, items: &[i64]) -> Vec<i64> {
        let mut out = items.to_vec();
        for i in (1..out.len()).rev() {
            out.swap(i, self.below(i as u64 + 1) as usize);
        }
        out
    }
}

struct SimDevice {
    db: Database,
    synced: i64,
}

impl SimDevice {
    fn new() -> Self {
        let db = Database::new_in_memory().unwrap();
        db.with_connection(|c| {
            c.execute_batch(
                "INSERT INTO todo_lists (id, name, created_at, updated_at)
                 VALUES (7, '工作', '2026-01-01 00:00:00', '2026-01-01 00:00:00')",
            )
        })
        .unwrap();
        Self { db, synced: 0 }
    }

    /// 从头开始：库里只有 `todos`，与文档一致
    fn reset(&mut self, todos: &[Todo]) {
        self.db
            .with_transaction(|tx| -> rusqlite::Result<()> {
                tx.execute_batch(
                    "DELETE FROM subtasks; DELETE FROM todos; DELETE FROM tombstones;",
                )?;
                for t in todos {
                    insert_todo_row(tx, t)?;
                    for s in &t.subtasks {
                        sync_store::insert_subtask_row(tx, s)?;
                    }
                }
                Ok(())
            })
            .unwrap();
        self.synced = todo::change_seq(&self.db).unwrap();
    }

    /// 同 `SyncEngine::sync` 的一轮，返回是否上传
    fn sync(&mut self, doc: &mut SyncData) -> bool {
        const CUTOFF: &str = "2000-01-01 00:00:00";
        let dirty = todo::change_seq(&self.db).unwrap() != self.synced;
        let remote = sync_store::parse_remote_todos(&doc.todos);
        self.db
            .with_transaction(|tx| sync_store::merge_remote(tx, &remote, &doc.tombstones, CUTOFF))
            .unwrap();
        let local = local_state(&self.db);
        let merged = build_sync_doc(&local, Some(doc), DocMode::Merge, "sim", CUTOFF);
        self.synced = local.records.seq;
        let upload = dirty || doc_differs(&merged, doc, CUTOFF);
        if upload {
            *doc = serde_json::from_value(serde_json::to_value(&merged).unwrap()).unwrap();
        }
        upload
    }
}

/// 一条待办该有的结果
#[derive(Default)]
struct Expected {
    /// 最后一次改记录的设备当时的标题
    title: String,
    /// 最后一次设置的 (第几步, 值, 是不是新版本改的)
    sort: (u64, i64, bool),
    notify_at: (u64, String, bool),
    /// 现在这个提醒时间弹过没有
    fired: bool,
    list: Option<i64>,
    /// 子任务 id → 最后一次设置的标题、排序
    subtasks: HashMap<i64, (String, i32)>,
    last_touch: u64,
    last_old_edit: u64,
    deleted: bool,
}

/// 几台设备随机改动、随机同步，最后轮流同步到谁都不再上传，再看结果。
///
/// `old`：第四台设备是旧版本（`Some(true)` = 旧版 cloud，见 [`OldDevice::keeps_stamps`]），`None` = 只有三台新版本；
/// `stamped`：开始时的记录已经有版本；`deletes`：还会删除
fn simulate(
    devices: &mut [SimDevice; 3],
    old: Option<bool>,
    stamped: bool,
    deletes: bool,
    seed: u64,
) {
    const IDS: [i64; 3] = [1, 2, 3];
    let context = format!("种子 {seed} 旧版本 {old:?} 有版本 {stamped} 删除 {deletes}");
    let mut rng = Rng(seed);
    // 离现在半天远：重复提醒推进到的下一次不会因为跑到一半跨过这个时刻而差一天
    let hour = (chrono::Local::now().hour() + 12) % 24;
    let first_notify_at = format!("2026-09-01 {hour:02}:00:00");
    let version = stamped.then(|| time(0));
    let start: Vec<Todo> = IDS
        .iter()
        .map(|&id| {
            let mut t: Todo = serde_json::from_value(todo_json(id, "最初", &time(0))).unwrap();
            t.notify_at = Some(first_notify_at.clone());
            if id == 3 {
                t.repeat_enabled = true;
                t.repeat_type = Some("daily".to_string());
                t.repeat_interval = 1;
            }
            t.sort_updated_at = version.clone();
            t.remind_updated_at = version.clone();
            t.subtasks = (0..2)
                .map(|i| SubTask {
                    id: id * 10 + i,
                    parent_id: id,
                    title: "最初".to_string(),
                    content: None,
                    completed: false,
                    sort_order: i as i32,
                    created_at: time(0),
                    updated_at: time(0),
                    sort_updated_at: version.clone(),
                })
                .collect();
            t
        })
        .collect();
    for device in devices.iter_mut() {
        device.reset(&start);
    }
    let local = local_state(&devices[0].db);
    let mut doc = build_sync_doc(&local, None, DocMode::Merge, "sim", "2000-01-01 00:00:00");
    let mut old_device = old.map(OldDevice::new);
    if let Some(old) = &mut old_device {
        old.sync(&mut doc.todos);
    }
    let mut expected: HashMap<i64, Expected> = start
        .iter()
        .map(|t| {
            let subtasks = t.subtasks.iter();
            let start = Expected {
                title: t.title.clone(),
                sort: (0, t.sort_order.into(), true),
                notify_at: (0, first_notify_at.clone(), true),
                subtasks: subtasks
                    .map(|s| (s.id, (s.title.clone(), s.sort_order)))
                    .collect(),
                ..Expected::default()
            };
            (t.id, start)
        })
        .collect();

    for tick in 1..40u64 {
        let id = rng.pick(&IDS);
        let when = time(tick);
        let notify_at = format!("2026-09-{} {hour:02}:{tick:02}:00", 10 + rng.below(15));
        let who = rng.below(if old.is_some() { 4 } else { 3 }) as usize;
        if who == 3 {
            let old = old_device.as_mut().unwrap();
            let e = expected.get_mut(&id).unwrap();
            let fields = match rng.below(5) {
                0 => json!({"title": when}),
                1 => {
                    // 取值不重复：旧版 cloud 改走又改回原值时章又对上了，认不出来（契约里的已知限制）
                    e.sort = (tick, 1000 + tick as i64, false);
                    json!({"sortOrder": e.sort.1})
                }
                2 => {
                    e.notify_at = (tick, notify_at.clone(), false);
                    e.fired = false;
                    json!({"notifyAt": notify_at, "notified": false})
                }
                3 => json!({"notified": true}),
                _ => {
                    old.sync(&mut doc.todos);
                    continue;
                }
            };
            old.edit(id, &when, fields);
            let mine = old.todos.iter().find(|t| t["id"] == id).unwrap();
            e.title = mine["title"].as_str().unwrap().to_string();
            (e.last_touch, e.last_old_edit) = (tick, tick);
            continue;
        }

        let device = &mut devices[who];
        let db = &device.db;
        let op = rng.below(if deletes { 11 } else { 10 });
        if op < 2 {
            device.sync(&mut doc);
            continue;
        }
        let before: HashMap<i64, Todo> = todo::list(db)
            .unwrap()
            .into_iter()
            .map(|t| (t.id, t))
            .collect();
        let Some(current) = before.get(&id) else {
            continue; // 这台设备上已经删掉了
        };
        let subtasks: Vec<i64> = current.subtasks.iter().map(|s| s.id).collect();
        at(db, &when, || match op {
            2 | 3 => edit(db, id, json!({"title": when})),
            4 => edit(db, id, json!({"notifyAt": notify_at})),
            5 | 6 => todo::reorder(db, &rng.shuffled(&IDS)).unwrap(),
            7 => fire_due(db),
            8 => {
                todo::move_to_list(db, id, rng.pick(&[1, 7])).unwrap();
            }
            9 if subtasks.is_empty() => {}
            9 => {
                todo::reorder_subtasks(db, &rng.shuffled(&subtasks)).unwrap();
                edit_subtask(db, rng.pick(&subtasks), json!({"title": when}));
            }
            _ => todo::delete(db, id).unwrap(),
        });
        for t in todo::list(db).unwrap() {
            let e = expected.get_mut(&t.id).unwrap();
            let was = &before[&t.id];
            if t.sort_order != was.sort_order {
                e.sort = (tick, t.sort_order.into(), true);
            }
            if t.list_id != was.list_id {
                e.list = t.list_id;
            }
            if op == 7 && was.notify_at.as_deref() == Some(e.notify_at.1.as_str()) {
                // 弹的是最近一次设置的时间：一次性的记成已提醒，重复的推进到下一次
                e.notify_at.1 = t.notify_at.clone().unwrap();
                e.fired = t.notified;
            }
            for s in &t.subtasks {
                let was = was.subtasks.iter().find(|was| was.id == s.id).unwrap();
                let (title, sort_order) = e.subtasks.get_mut(&s.id).unwrap();
                if s.title != was.title {
                    *title = s.title.clone();
                }
                if s.sort_order != was.sort_order {
                    *sort_order = s.sort_order;
                }
            }
            if t.id == id && (2..5).contains(&op) {
                e.title = t.title;
                e.last_touch = tick;
                if op == 4 {
                    e.notify_at = (tick, notify_at.clone(), true);
                    e.fired = false;
                }
            }
        }
        if op == 10 {
            expected.get_mut(&id).unwrap().deleted = true;
        }
    }

    // 停止改动后轮流同步：第一轮各自传完就停。旧版 PC 那一轮还会丢掉章，之后由手里有版本的设备补上，
    // 先补的那台版本较旧时，版本最新的再补一次
    for round in 0.. {
        let mut uploaded = false;
        for device in devices.iter_mut() {
            uploaded |= device.sync(&mut doc);
        }
        if let Some(old) = &mut old_device {
            uploaded |= old.sync(&mut doc.todos);
        }
        if !uploaded {
            break;
        }
        let allowed = if old.is_some() { 3 } else { 1 };
        assert!(round < allowed, "{context}：还在来回上传");
    }
    let by_id = |mut records: Vec<Value>| {
        for t in &mut records {
            drop_stamps(t);
            t["subtasks"]
                .as_array_mut()
                .unwrap()
                .sort_by_key(|s| s["id"].as_i64());
        }
        records.sort_by_key(|t| t["id"].as_i64());
        records
    };
    let settled = by_id(doc.todos.clone());
    for device in devices.iter() {
        assert_eq!(by_id(snapshot(&device.db)), settled, "{context}");
    }

    for t in todo::list(&devices[0].db).unwrap() {
        let e = &expected[&t.id];
        if e.deleted {
            continue; // 删了又被别处改活的：内容取决于谁先同步，只要求各端一致
        }
        let context = format!("{context} #{}", t.id);
        assert_eq!(t.title, e.title, "{context}：标题被旧内容盖掉");
        if old.is_none() {
            assert_eq!(t.list_id, e.list, "{context}：清单");
            assert_eq!(t.notified, e.fired, "{context}：是否已提醒");
            let subtasks = t.subtasks.into_iter();
            let subtasks: HashMap<_, _> =
                subtasks.map(|s| (s.id, (s.title, s.sort_order))).collect();
            assert_eq!(subtasks, e.subtasks, "{context}：子任务");
        }
        // 新版本改的，只要之后没有旧版本再改这条就不能丢；旧版本改的、或没有版本可依据的（旧版 PC 会把章丢掉），
        // 之后谁都没再改过这条时不能丢——别处又改过的话和升级前一样可能丢，不要求
        let last_overwrite = |by_new: bool| {
            if by_new && (old.is_none() || (stamped && old == Some(true))) {
                e.last_old_edit
            } else {
                e.last_touch
            }
        };
        if last_overwrite(e.sort.2) <= e.sort.0 {
            assert_eq!(i64::from(t.sort_order), e.sort.1, "{context}：排序丢失");
        }
        if last_overwrite(e.notify_at.2) <= e.notify_at.0 {
            assert_eq!(
                t.notify_at.as_deref(),
                Some(e.notify_at.1.as_str()),
                "{context}：改过的提醒时间丢失"
            );
        }
    }
}

#[test]
fn new_devices_converge_to_the_latest_of_every_group() {
    let mut devices = [(); 3].map(|_| SimDevice::new());
    for seed in 0..120 {
        simulate(&mut devices, None, seed % 2 == 0, seed % 4 < 2, seed);
    }
}

#[test]
fn new_devices_converge_with_an_old_version_in_the_mix() {
    let mut devices = [(); 3].map(|_| SimDevice::new());
    for seed in 0..120 {
        simulate(&mut devices, Some(seed % 2 == 0), seed % 4 < 2, false, seed);
    }
}
