//! 同步互通测试里的"另一台设备"：在宿主机上用 PC 端的同一套 core（Windows 目标，同步 / 合并 / 墓碑代码与 PC 完全相同）
//! 对同一个测试 WebDAV 同步，检查手机端建的数据、再做一组改动给手机端拉。由
//! `mobile/integration_test/run_sync_interop.py` 编排，也可以手动跑：
//!
//! ```text
//! cargo run --example peer -- <数据目录> setup <url> <用户名> <密码>
//! cargo run --example peer -- <数据目录> sync | dump | verify-phone | mutate | verify-final
//! cargo run --example peer -- <数据目录> add <标题> [提醒时刻]      # 手动测自动同步 / 后台同步：新建一条待办（再 sync）
//! ```
//!
//! **只能指向临时数据目录与测试 WebDAV**：数据目录必须是一个新的空目录或之前由 peer 建的目录（里面有
//! `peer-marker.txt`），否则拒绝运行，避免误开真实的 `%LOCALAPPDATA%\mini-todo`。
//!
//! 场景（与 `integration_test/sync_interop_test.dart` 一一对应，按标题找记录）：
//! - 手机 phase 1：清单「手机清单」；待办 A（手机清单，描述带图片，子任务 A1 / A2(已完成)）、B（默认清单）、C（手机清单）
//! - peer `verify-phone`：上面全部到了，图片文件已下载
//! - peer `mutate`：A 改标题、A1 改名；删除 B；新建清单「PC 清单」+ 待办「PC 待办」（子任务「PC 子任务」）；C 移到「PC 清单」
//! - 手机 phase 2：收到上面全部（含 B 的墓碑）；再删除 C、删除子任务 A2、把「手机清单」改名、完成「PC 待办」
//! - peer `verify-final`：收到手机 phase 2 的改动（含 C / A2 的墓碑）

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use mini_todo_core::db::{paths, CreateSubTaskRequest, CreateTodoRequest, Todo, TodoList};
use mini_todo_core::sync::{self, SyncMode, SyncSettings};
use mini_todo_core::{lists, todo, Database};

const MARKER: &str = "peer-marker.txt";

const LIST_PHONE: &str = "手机清单";
const LIST_PHONE_RENAMED: &str = "手机清单（手机改名）";
const LIST_PC: &str = "PC 清单";
const TODO_A: &str = "手机待办 A";
const TODO_A_EDITED: &str = "手机待办 A（PC 改过）";
const TODO_B: &str = "手机待办 B";
const TODO_C: &str = "手机待办 C";
const SUB_A1: &str = "子任务 A1";
const SUB_A1_EDITED: &str = "子任务 A1（PC 改过）";
const SUB_A2: &str = "子任务 A2";
const TODO_PC: &str = "PC 待办";
const SUB_PC: &str = "PC 子任务";

fn main() {
    if let Err(e) = run() {
        // 命令行工具：错误直接给到终端，退出码非 0 让编排脚本停下
        eprintln!("peer 失败: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dir, command, rest) = match args.as_slice() {
        [dir, command, rest @ ..] => (dir, command.as_str(), rest),
        _ => return Err(usage()),
    };
    let db = open(Path::new(dir))?;
    match (command, rest) {
        ("setup", [url, user, password]) => setup(&db, url, user, password),
        ("sync", []) => run_sync(&db),
        ("dump", []) => dump(&db),
        ("verify-phone", []) => verify_phone(&db),
        ("mutate", []) => mutate(&db),
        ("verify-final", []) => verify_final(&db),
        ("add", [title]) => add(&db, title, None),
        ("add", [title, notify_at]) => add(&db, title, Some(notify_at)),
        _ => Err(usage()),
    }
}

fn usage() -> String {
    "用法: peer <数据目录> setup <url> <用户名> <密码> | sync | dump | verify-phone | mutate | verify-final \
     | add <标题> [提醒时刻 YYYY-MM-DD HH:MM:SS]"
        .into()
}

/// 手动测试用（自动同步 / 后台同步）：在默认清单新建一条待办，可带提醒；之后 `sync` 推上去
fn add(db: &Database, title: &str, notify_at: Option<&str>) -> Result<(), String> {
    let created = todo::create(
        db,
        &CreateTodoRequest {
            title: title.into(),
            description: None,
            color: "#409EFF".into(),
            quadrant: 4,
            notify_at: notify_at.map(str::to_string),
            notify_before: Some(0),
            start_time: None,
            end_time: None,
            list_id: Some(1),
        },
    )?;
    println!(
        "add：待办 {}「{}」 提醒 {:?}",
        created.id, created.title, created.notify_at
    );
    Ok(())
}

/// 只接受新的空目录或 peer 自己建过的目录
fn open(dir: &Path) -> Result<Database, String> {
    let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let marker = dir.join(MARKER);
    let empty = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .next()
        .is_none();
    if !marker.exists() {
        if !empty {
            return Err(format!(
                "{} 不是空目录，也不是 peer 建的目录（没有 {MARKER}），拒绝运行",
                dir.display()
            ));
        }
        std::fs::write(
            &marker,
            "mini-todo 同步互通测试的 peer 数据目录，可以随时删除\n",
        )
        .map_err(|e| e.to_string())?;
    }
    paths::set_app_data_dir(PathBuf::from(&dir))?;
    Database::new()
}

fn setup(db: &Database, url: &str, user: &str, password: &str) -> Result<(), String> {
    let mut settings = sync::get_settings(db)?;
    settings = SyncSettings {
        webdav_url: url.to_string(),
        webdav_username: user.to_string(),
        webdav_password: password.to_string(),
        auto_sync: false,
        ..settings
    };
    sync::save_settings(db, &settings)?;
    let ok = sync::test_connection(db, url, user, None)?;
    println!(
        "setup：{url}，设备 {}，连接测试 {ok}",
        sync::get_settings(db)?.device_id
    );
    if ok {
        Ok(())
    } else {
        Err("连接测试没有通过".into())
    }
}

fn run_sync(db: &Database) -> Result<(), String> {
    let report = sync::run(db, SyncMode::Smart { full: true })?;
    println!(
        "sync：{:?}；待办 +{} ~{} -{}；子任务 +{} ~{} -{}；清单 +{} ~{} -{}；跳过 {}；图片 ↑{} ↓{}",
        report.status,
        report.todos_inserted,
        report.todos_updated,
        report.todos_deleted,
        report.subtasks_inserted,
        report.subtasks_updated,
        report.subtasks_deleted,
        report.lists_inserted,
        report.lists_updated,
        report.lists_deleted,
        report.records_skipped,
        report.images_uploaded,
        report.images_downloaded,
    );
    Ok(())
}

struct Data {
    lists: Vec<TodoList>,
    todos: Vec<Todo>,
}

impl Data {
    fn load(db: &Database) -> Result<Self, String> {
        Ok(Self {
            lists: lists::list(db)?,
            todos: todo::list(db)?,
        })
    }

    fn list(&self, name: &str) -> Result<&TodoList, String> {
        self.lists
            .iter()
            .find(|l| l.name == name)
            .ok_or_else(|| format!("没有清单「{name}」"))
    }

    fn has_list(&self, name: &str) -> bool {
        self.lists.iter().any(|l| l.name == name)
    }

    fn todo(&self, title: &str) -> Result<&Todo, String> {
        self.todos
            .iter()
            .find(|t| t.title == title)
            .ok_or_else(|| format!("没有待办「{title}」"))
    }

    fn has_todo(&self, title: &str) -> bool {
        self.todos.iter().any(|t| t.title == title)
    }

    fn effective_list(&self, todo: &Todo) -> i64 {
        lists::effective_list_id(todo.list_id, &self.lists)
    }
}

fn dump(db: &Database) -> Result<(), String> {
    let data = Data::load(db)?;
    for list in &data.lists {
        println!(
            "清单 {}「{}」 updated {}",
            list.id, list.name, list.updated_at
        );
        for t in data
            .todos
            .iter()
            .filter(|t| data.effective_list(t) == list.id)
        {
            println!(
                "  待办 {}「{}」 完成={} 归属={:?}@{:?} updated {}",
                t.id, t.title, t.completed, t.list_id, t.list_updated_at, t.updated_at
            );
            for s in &t.subtasks {
                println!(
                    "    子任务 {}「{}」 完成={} 内容={:?}",
                    s.id, s.title, s.completed, s.content
                );
            }
        }
    }
    Ok(())
}

/// 检查一个条件，不满足时带上说明报错
fn check(ok: bool, what: &str) -> Result<(), String> {
    if ok {
        println!("  OK {what}");
        Ok(())
    } else {
        Err(format!("检查失败：{what}"))
    }
}

fn referenced_images(markdown: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    todo::collect_referenced_image_names(markdown, &mut names);
    names
}

fn verify_phone(db: &Database) -> Result<(), String> {
    println!("verify-phone：");
    let data = Data::load(db)?;
    let phone_list = data.list(LIST_PHONE)?;
    check(phone_list.id != 1, "「手机清单」到了，id 不是默认清单")?;

    let a = data.todo(TODO_A)?;
    check(
        a.list_id == Some(phone_list.id),
        "待办 A 的归属是「手机清单」（已知归属随同步传过来）",
    )?;
    check(
        a.color == "#EF4444" && a.quadrant == 1,
        "待办 A 的颜色 / 象限",
    )?;
    let description = a.description.clone().unwrap_or_default();
    let images = referenced_images(&description);
    check(
        images.len() == 1,
        "待办 A 的描述引用了一张 minitodo-image://",
    )?;
    let images_dir = todo::images_dir()?;
    for name in &images {
        check(
            images_dir.join(name).is_file(),
            &format!("图片 {name} 已下载到 peer 的 images 目录"),
        )?;
    }
    let sub_titles: Vec<(&str, bool)> = a
        .subtasks
        .iter()
        .map(|s| (s.title.as_str(), s.completed))
        .collect();
    check(
        sub_titles == vec![(SUB_A1, false), (SUB_A2, true)],
        &format!("待办 A 的子任务 A1（未完成）/ A2（已完成）：{sub_titles:?}"),
    )?;
    check(
        a.subtasks[0].content.as_deref() == Some("**手机上写的** 子任务内容"),
        "子任务 A1 的 Markdown 内容",
    )?;

    let b = data.todo(TODO_B)?;
    check(
        b.list_id == Some(1),
        "待办 B 在默认清单（具体的 1，不是未知）",
    )?;
    let c = data.todo(TODO_C)?;
    check(c.list_id == Some(phone_list.id), "待办 C 在「手机清单」")?;
    Ok(())
}

fn update_request(
    json: serde_json::Value,
) -> Result<mini_todo_core::db::UpdateTodoRequest, String> {
    serde_json::from_value(json).map_err(|e| e.to_string())
}

fn mutate(db: &Database) -> Result<(), String> {
    println!("mutate：");
    let data = Data::load(db)?;
    let a = data.todo(TODO_A)?;
    todo::update(
        db,
        a.id,
        &update_request(serde_json::json!({ "title": TODO_A_EDITED }))?,
    )?;
    println!("  改了待办 A 的标题");
    let a1 = a
        .subtasks
        .iter()
        .find(|s| s.title == SUB_A1)
        .ok_or("没有子任务 A1")?;
    todo::update_subtask(
        db,
        a1.id,
        &mini_todo_core::db::UpdateSubTaskRequest {
            title: Some(SUB_A1_EDITED.into()),
            content: None,
            completed: None,
            sort_order: None,
        },
    )?;
    println!("  改了子任务 A1 的标题");

    todo::delete(db, data.todo(TODO_B)?.id)?;
    println!("  删除了待办 B");

    let pc_list = lists::create(db, LIST_PC)?;
    let pc_todo = todo::create(
        db,
        &CreateTodoRequest {
            title: TODO_PC.into(),
            description: Some("PC 上建的".into()),
            color: "#10B981".into(),
            quadrant: 2,
            notify_at: None,
            notify_before: Some(0),
            start_time: Some("2026-12-01 00:00:00".into()),
            end_time: None,
            list_id: Some(pc_list.id),
        },
    )?;
    todo::create_subtask(
        db,
        &CreateSubTaskRequest {
            parent_id: pc_todo.id,
            title: SUB_PC.into(),
            content: Some("PC 子任务内容".into()),
        },
    )?;
    println!(
        "  新建了清单「{LIST_PC}」（id {}）与待办、子任务",
        pc_list.id
    );

    todo::move_to_list(db, data.todo(TODO_C)?.id, pc_list.id)?;
    println!("  把待办 C 移到了「{LIST_PC}」");
    Ok(())
}

fn verify_final(db: &Database) -> Result<(), String> {
    println!("verify-final：");
    let data = Data::load(db)?;
    check(
        data.has_list(LIST_PHONE_RENAMED) && !data.has_list(LIST_PHONE),
        "「手机清单」已按手机端改名",
    )?;
    check(
        !data.has_todo(TODO_C),
        "待办 C 已被手机端删除（墓碑传过来了）",
    )?;
    let a = data.todo(TODO_A_EDITED)?;
    let sub_titles: Vec<&str> = a.subtasks.iter().map(|s| s.title.as_str()).collect();
    check(
        sub_titles == vec![SUB_A1_EDITED],
        &format!("子任务 A2 已被手机端删除：{sub_titles:?}"),
    )?;
    let pc = data.todo(TODO_PC)?;
    check(pc.completed, "「PC 待办」已在手机上完成")?;
    check(
        !data.has_todo(TODO_B),
        "待办 B 仍然是删除状态（没有被复活）",
    )?;
    Ok(())
}
