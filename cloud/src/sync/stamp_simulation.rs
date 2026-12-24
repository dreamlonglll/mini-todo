//! 字段组版本（同步契约 §3.3.1）的多设备随机模拟：**真实的**云端写入、合并与上传文档，加上模拟的新 / 旧版 PC 与
//! 旧版 cloud，经同一份同步文档随机改动。停下来之后必须收敛、不再上传，而且该留下的修改一条都不能丢。
//!
//! 共享 crate 自己的模拟（`field_stamp.rs`）验证判定规则；这里验证云端的 JSON 读写、盖章与合并照着规则做了。
//! 模拟的 PC 只用共享 crate 的判定，不经过云端的 `field_groups`，两边各算各的才测得出对不上。

use chrono_tz::Tz;
use mini_todo_protocol::field_stamp::{
    format_stamp, needs_upload, read_stamp, resolve_remind, resolve_sort, sort_content,
    RemindFields, Side,
};
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::api::{subtasks::patch_subtask_tx, todos::patch_todo_tx};
use crate::db::{repo, schema};
use crate::model::{validate_todo_input, WriteMode};
use crate::sync::doc::{build_outgoing_doc, RemoteDoc};
use crate::sync::merge::{apply_remote_doc, remote_lacks_local_state};

const CUTOFF: &str = "2000-01-01 00:00:00";

fn tz() -> Tz {
    "Asia/Shanghai".parse().unwrap()
}

/// PC 的一条待办 / 子任务。子任务没有提醒：`remind` 恒为默认值、不写进 JSON。
#[derive(Debug, Clone, PartialEq)]
struct Rec {
    is_todo: bool,
    updated_at: String,
    title: String,
    sort: i64,
    sort_stamp: Option<String>,
    remind: RemindFields,
    remind_stamp: Option<String>,
}

impl Rec {
    fn new(is_todo: bool) -> Self {
        Rec {
            is_todo,
            updated_at: time(0),
            title: "t0".into(),
            sort: 0,
            sort_stamp: None,
            remind: RemindFields {
                notify_at: is_todo.then(|| "2026-12-24 09:00:00".into()),
                ..RemindFields::default()
            },
            remind_stamp: None,
        }
    }

    fn from_json(v: &Value, is_todo: bool) -> Self {
        let text = |key: &str| v[key].as_str().map(str::to_string);
        Rec {
            is_todo,
            updated_at: text("updatedAt").unwrap(),
            title: text("title").unwrap(),
            sort: v["sortOrder"].as_i64().unwrap(),
            sort_stamp: text("sortStamp"),
            remind: RemindFields {
                notify_at: text("notifyAt"),
                notified: v["notified"].as_bool().unwrap_or(false),
                ..RemindFields::default()
            },
            remind_stamp: text("remindStamp"),
        }
    }

    fn to_json(&self) -> Value {
        let mut v = json!({
            "id": if self.is_todo { 1 } else { 11 }, "title": self.title, "completed": false,
            "sortOrder": self.sort, "createdAt": time(0), "updatedAt": self.updated_at,
        });
        if let Some(stamp) = &self.sort_stamp {
            v["sortStamp"] = json!(stamp);
        }
        if self.is_todo {
            v["notifyAt"] = json!(self.remind.notify_at);
            v["notified"] = json!(self.remind.notified);
            v["notifyBefore"] = json!(0);
            v["repeatEnabled"] = json!(false);
            v["repeatType"] = json!(null);
            v["repeatInterval"] = json!(1);
            if let Some(stamp) = &self.remind_stamp {
                v["remindStamp"] = json!(stamp);
            }
        } else {
            v["parentId"] = json!(1);
        }
        v
    }

    fn sort_at(&self) -> Option<String> {
        let content = sort_content(self.sort);
        read_stamp(self.sort_stamp.as_deref(), &content, &self.updated_at)
    }

    fn remind_at(&self) -> Option<String> {
        let content = self.remind.content();
        read_stamp(self.remind_stamp.as_deref(), &content, &self.updated_at)
    }

    fn stamp(&mut self, sort_at: Option<String>, remind_at: Option<String>) {
        self.sort_stamp = sort_at.map(|at| format_stamp(&at, &sort_content(self.sort)));
        self.remind_stamp = remind_at.map(|at| format_stamp(&at, &self.remind.content()));
    }

    /// 新版 PC 的合并
    fn merge(&self, theirs: &Rec) -> Rec {
        let ours = self;
        let mut out = if theirs.updated_at > ours.updated_at {
            theirs.clone()
        } else {
            ours.clone()
        };
        let (oa, ta) = (ours.sort_at(), theirs.sort_at());
        let sort = resolve_sort(
            Side {
                updated_at: &ours.updated_at,
                at: oa.as_deref(),
                value: ours.sort,
            },
            Side {
                updated_at: &theirs.updated_at,
                at: ta.as_deref(),
                value: theirs.sort,
            },
        );
        let (oa, ta) = (ours.remind_at(), theirs.remind_at());
        let remind = resolve_remind(
            Side {
                updated_at: &ours.updated_at,
                at: oa.as_deref(),
                value: &ours.remind,
            },
            Side {
                updated_at: &theirs.updated_at,
                at: ta.as_deref(),
                value: &theirs.remind,
            },
        );
        out.sort = if sort.theirs { theirs.sort } else { ours.sort };
        out.remind = if remind.theirs { theirs } else { ours }.remind.clone();
        out.stamp(sort.at, remind.at.filter(|_| self.is_todo));
        out
    }

    /// 新版 PC 的上传判定
    fn differs(&self, doc: &Rec) -> bool {
        self.updated_at != doc.updated_at
            || needs_upload(
                self.sort_at().as_deref(),
                &self.sort,
                doc.sort_at().as_deref(),
                &doc.sort,
            )
            || needs_upload(
                self.remind_at().as_deref(),
                &self.remind,
                doc.remind_at().as_deref(),
                &doc.remind,
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// 真实的云端代码
    Cloud,
    /// 认识章的 PC / 手机
    NewPc,
    /// 旧版 PC / 手机：按 `updatedAt` 比整条，写出时丢掉章
    OldPc,
    /// 旧版 cloud：按 `updatedAt` 比整条，章原样留着、改字段时也不动它
    OldCloud,
}

enum State {
    Cloud(Connection),
    Pc { records: Box<[Rec; 2]>, dirty: bool },
}

struct Device {
    kind: Kind,
    state: State,
}

impl Device {
    fn new(kind: Kind, doc: &Value) -> Self {
        let state = if kind == Kind::Cloud {
            let mut c = Connection::open_in_memory().unwrap();
            schema::init(&c).unwrap();
            merge_into_cloud(&mut c, doc);
            State::Cloud(c)
        } else {
            State::Pc {
                records: Box::new(doc_records(doc)),
                dirty: false,
            }
        };
        Device { kind, state }
    }

    /// 认识章的版本：排序 / 提醒推进不动 `updatedAt`
    fn aware(&self) -> bool {
        matches!(self.kind, Kind::Cloud | Kind::NewPc)
    }

    /// `[待办, 子任务]`
    fn records(&self) -> [Rec; 2] {
        match &self.state {
            State::Pc { records, .. } => (**records).clone(),
            State::Cloud(c) => {
                let todo = repo::get_todo(c, "1").unwrap().unwrap().data_json;
                let sub = repo::get_subtask(c, "11").unwrap().unwrap().data_json;
                let parse = |raw: &str| serde_json::from_str::<Value>(raw).unwrap();
                [
                    Rec::from_json(&parse(&todo), true),
                    Rec::from_json(&parse(&sub), false),
                ]
            }
        }
    }

    /// 改待办（`which = 0`）或子任务（`1`）。
    fn edit(&mut self, which: usize, op: &Op, now: &str) {
        let kind = self.kind;
        match &mut self.state {
            State::Cloud(c) => {
                let body = match op {
                    Op::Title(title) => json!({ "title": title }),
                    Op::Sort(order) => json!({ "sortOrder": order }),
                    Op::NotifyAt(at) => json!({ "notifyAt": at }),
                    Op::Fire => json!({}),
                };
                let tx = c.transaction().unwrap();
                if which == 0 {
                    let patch = validate_todo_input(&body, WriteMode::Update, tz()).unwrap();
                    patch_todo_tx(&tx, "1", &body, patch, now, tz()).unwrap();
                } else {
                    patch_subtask_tx(&tx, "11", &body, now, tz()).unwrap();
                }
                tx.commit().unwrap();
            }
            State::Pc { records, dirty } => {
                *dirty = true;
                let rec = &mut records[which];
                let (mut sort_at, mut remind_at) = (rec.sort_at(), rec.remind_at());
                match op {
                    Op::Title(title) => rec.title = title.clone(),
                    Op::Sort(order) => rec.sort = *order,
                    Op::NotifyAt(at) => {
                        rec.remind.notify_at = Some(at.clone());
                        rec.remind.notified = false;
                    }
                    Op::Fire => rec.remind.notified = true,
                }
                let aware = kind == Kind::NewPc;
                if op.touches_record(aware) {
                    sort_at.get_or_insert_with(|| rec.updated_at.clone());
                    remind_at.get_or_insert_with(|| rec.updated_at.clone());
                    rec.updated_at = now.to_string();
                }
                if aware {
                    match op {
                        Op::Sort(_) => sort_at = Some(now.to_string()),
                        Op::NotifyAt(_) => remind_at = Some(now.to_string()),
                        Op::Title(_) | Op::Fire => {}
                    }
                    rec.stamp(sort_at, remind_at.filter(|_| which == 0));
                }
            }
        }
    }

    /// 同步一次；返回是否上传
    fn sync(&mut self, doc: &mut Value) -> bool {
        let kind = self.kind;
        match &mut self.state {
            State::Cloud(c) => {
                let behind = merge_into_cloud(c, doc);
                let upload = behind || repo::is_dirty(c).unwrap();
                if upload {
                    let envelope = RemoteDoc::from_value(doc.clone()).unwrap().envelope();
                    let out = build_outgoing_doc(c, &envelope, vec![], tz(), CUTOFF).unwrap();
                    *doc = Value::Object(out);
                    let g = repo::get_dirty_generation(c).unwrap();
                    repo::clear_dirty_if_unchanged(c, g).unwrap();
                }
                upload
            }
            State::Pc { records, dirty } => {
                let remote = doc_records(doc);
                let mut upload = std::mem::take(dirty) && kind != Kind::NewPc;
                for (rec, theirs) in records.iter_mut().zip(&remote) {
                    if kind == Kind::NewPc {
                        *rec = rec.merge(theirs);
                        upload |= rec.differs(theirs);
                    } else {
                        if theirs.updated_at > rec.updated_at {
                            *rec = theirs.clone();
                        }
                        if kind == Kind::OldPc {
                            rec.stamp(None, None);
                        }
                        upload |= rec.updated_at > theirs.updated_at;
                    }
                }
                if upload {
                    write_records(doc, records);
                }
                upload
            }
        }
    }
}

/// 合并进云端缓存；返回远端是否落后
fn merge_into_cloud(c: &mut Connection, doc: &Value) -> bool {
    let doc = RemoteDoc::from_value(doc.clone()).unwrap();
    let tx = c.transaction().unwrap();
    apply_remote_doc(&tx, &doc, tz(), CUTOFF).unwrap();
    let behind = remote_lacks_local_state(&tx, &doc, tz(), CUTOFF).unwrap();
    tx.commit().unwrap();
    behind
}

fn doc_records(doc: &Value) -> [Rec; 2] {
    let todo = &doc["todos"][0];
    [
        Rec::from_json(todo, true),
        Rec::from_json(&todo["subtasks"][0], false),
    ]
}

fn write_records(doc: &mut Value, records: &[Rec; 2]) {
    let mut todo = records[0].to_json();
    todo["subtasks"] = json!([records[1].to_json()]);
    doc["todos"] = json!([todo]);
}

enum Op {
    Title(String),
    Sort(i64),
    NotifyAt(String),
    /// 提醒到点标成已提醒（云端不做）
    Fire,
}

impl Op {
    fn touches_record(&self, aware: bool) -> bool {
        !aware || !matches!(self, Op::Sort(_) | Op::Fire)
    }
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
}

fn time(tick: u64) -> String {
    format!("2026-12-24 10:{:02}:{:02}", tick / 6, tick % 6 * 10)
}

/// 一次设置：时刻、值、是不是认识章的版本改的
type Setting<T> = (u64, T, bool);

/// 一条记录该有的结果，以及判断"能不能要求它"的依据
struct Expected {
    /// 最后一次改记录的设备当时的标题
    title: String,
    sort: Setting<i64>,
    notify_at: Setting<Option<String>>,
    last_touch: u64,
    last_old_edit: u64,
}

impl Expected {
    /// 认识章的版本改的：只要之后没有旧版本再改这条就不能丢。旧版本改的，或混用了会把章丢掉的旧版 PC：
    /// 之后谁都没再改过这条时不能丢；别处又改过的话和升级前一样可能丢，不要求
    fn must_survive<T>(&self, set: &Setting<T>, stamps_kept: bool) -> bool {
        let last = if set.2 && stamps_kept {
            self.last_old_edit
        } else {
            self.last_touch
        };
        last <= set.0
    }
}

fn simulate(seed: u64, kinds: [Kind; 4], stamped: bool) {
    let what = format!("种子 {seed} {kinds:?} stamped={stamped}");
    let mut rng = Rng(seed);
    let mut start = [Rec::new(true), Rec::new(false)];
    if stamped {
        start[0].stamp(Some(time(0)), Some(time(0)));
        start[1].stamp(Some(time(0)), None);
    }
    let mut expected = start.clone().map(|rec| Expected {
        title: rec.title,
        sort: (0, rec.sort, true),
        notify_at: (0, rec.remind.notify_at, true),
        last_touch: 0,
        last_old_edit: 0,
    });
    let mut fired = false;
    let mut doc = json!({"version": "4.1", "todos": [], "tombstones": []});
    write_records(&mut doc, &start);
    let mut devices = kinds.map(|kind| Device::new(kind, &doc));

    for tick in 1..40u64 {
        let d = &mut devices[rng.below(4) as usize];
        let (which, op) = match rng.below(8) {
            0 => (0, Op::Title(format!("t{tick}"))),
            1 => (1, Op::Title(format!("t{tick}"))),
            // 取值不重复：旧版 cloud 改走又改回原值时章又对上了，认不出来（契约里的已知限制）
            2 => (0, Op::Sort((rng.below(50) * 100 + tick) as i64)),
            3 => (1, Op::Sort((rng.below(50) * 100 + tick) as i64)),
            4 => {
                let day = 24 + rng.below(3);
                (0, Op::NotifyAt(format!("2026-12-{day} 09:{tick:02}:00")))
            }
            5 if d.kind != Kind::Cloud && !d.records()[0].remind.notified => (0, Op::Fire),
            _ => {
                d.sync(&mut doc);
                continue;
            }
        };
        d.edit(which, &op, &time(tick));
        let aware = d.aware();
        let exp = &mut expected[which];
        match &op {
            Op::Sort(order) => exp.sort = (tick, *order, aware),
            Op::NotifyAt(at) => {
                exp.notify_at = (tick, Some(at.clone()), aware);
                fired = false;
            }
            Op::Fire => fired |= d.records()[0].remind.notify_at == exp.notify_at.1,
            Op::Title(_) => {}
        }
        if op.touches_record(aware) {
            exp.title = d.records()[which].title.clone();
            exp.last_touch = tick;
        }
        if !aware {
            exp.last_old_edit = tick;
        }
    }

    // 停止改动后轮流同步：很快谁都不再上传，认识章的各端与文档一致
    let mut uploads = usize::MAX;
    for _ in 0..6 {
        uploads = 0;
        for d in &mut devices {
            uploads += usize::from(d.sync(&mut doc));
        }
    }
    assert_eq!(uploads, 0, "{what}：还在来回上传");
    let result = doc_records(&doc);
    let content = |r: &Rec| (r.title.clone(), r.sort, r.remind.clone());
    for d in devices.iter().filter(|d| d.aware()) {
        assert_eq!(
            d.records().each_ref().map(content),
            result.each_ref().map(content),
            "{what}"
        );
    }
    if devices.iter().all(Device::aware) {
        assert_eq!(
            result[0].remind.notified, fired,
            "{what}：已提醒的状态丢失会重复提醒，凭空出现会漏提醒"
        );
    }
    let stamps_kept = !kinds.contains(&Kind::OldPc);
    for (exp, rec) in expected.iter().zip(&result) {
        assert_eq!(rec.title, exp.title, "{what}：标题被旧内容盖掉");
        if exp.must_survive(&exp.sort, stamps_kept) {
            assert_eq!(rec.sort, exp.sort.1, "{what}：排序丢失");
        }
        if exp.must_survive(&exp.notify_at, stamps_kept) {
            assert_eq!(
                rec.remind.notify_at, exp.notify_at.1,
                "{what}：提醒时间丢失"
            );
        }
    }
}

#[test]
fn cloud_and_devices_converge_to_the_latest_title_order_and_reminder() {
    use Kind::{Cloud, NewPc, OldCloud, OldPc};
    std::thread::scope(|scope| {
        for kinds in [
            [Cloud, NewPc, NewPc, NewPc],
            [Cloud, Cloud, NewPc, OldPc],
            [Cloud, NewPc, NewPc, OldCloud],
            [Cloud, NewPc, OldPc, OldCloud],
        ] {
            for stamped in [false, true] {
                scope.spawn(move || {
                    for seed in 0..150 {
                        simulate(seed, kinds, stamped);
                    }
                });
            }
        }
    });
}
