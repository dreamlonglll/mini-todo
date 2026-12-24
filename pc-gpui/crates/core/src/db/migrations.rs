use rusqlite::{Connection, OptionalExtension, Result, Transaction, TransactionBehavior};
use std::collections::BTreeSet;

/// 执行单个迁移，并把"迁移体 + 版本号 INSERT"包进同一个事务。
///
/// 迁移中途失败（多语句迁移尤其容易）时整体回滚，数据库停留在上一个版本，
/// 下次启动可以安全重跑；否则会出现"前半截 DDL 已生效、版本号没记上"，
/// 重跑时在已变更的 schema 上再次报错，用户陷入"启动即失败"的死循环。
///
/// 提交前做 `PRAGMA foreign_key_check`：迁移新引入了外键违规（典型是重建表时漏拷 / 错拷
/// 数据）就报错回滚。迁移前就存在的违规（例如外部工具在外键关闭时删过待办留下的孤儿子任务）
/// 不算在这次迁移头上，否则这类用户会永远无法升级。
///
/// `run_migrations` 只拿得到 `&Connection`（`Database::with_connection` 的约束），
/// 用不了需要 `&mut` 的 `conn.transaction()`，因此走 `Transaction::new_unchecked`；
/// 返回的 guard 默认 drop 即 ROLLBACK。
fn apply_migration<F>(conn: &Connection, version: i32, f: F) -> Result<()>
where
    F: FnOnce(&Connection) -> Result<()>,
{
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let before = foreign_key_violations(&tx)?;
    f(&tx)?;
    let introduced: Vec<FkViolation> = foreign_key_violations(&tx)?
        .difference(&before)
        .cloned()
        .collect();
    if !introduced.is_empty() {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            Some(format!(
                "迁移 v{} 破坏了外键约束，已回滚：{}",
                version,
                describe_violations(&introduced)
            )),
        ));
    }
    tx.execute("INSERT INTO migrations (version) VALUES (?1)", [version])?;
    tx.commit()
}

/// `PRAGMA foreign_key_check` 的一行：(子表, 子表 rowid, 父表, 外键序号)
type FkViolation = (String, Option<i64>, String, i64);

fn foreign_key_violations(conn: &Connection) -> Result<BTreeSet<FkViolation>> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    rows.collect()
}

fn describe_violations(violations: &[FkViolation]) -> String {
    const SHOWN: usize = 5;
    let mut text = violations
        .iter()
        .take(SHOWN)
        .map(|(table, rowid, parent, _)| match rowid {
            Some(rowid) => format!("{}#{} → {}", table, rowid, parent),
            None => format!("{} → {}", table, parent),
        })
        .collect::<Vec<_>>()
        .join("，");
    if violations.len() > SHOWN {
        text.push_str(&format!(" 等共 {} 处", violations.len()));
    }
    text
}

/// 启动路径的迁移入口（C5）。
///
/// 迁移期间关闭外键：`PRAGMA foreign_keys` 在事务内是 no-op，只能在事务外改。外键开着时，
/// 将来"重建表"式迁移（建新表 → 拷数据 → DROP 旧表 → 改名）里 DROP todos 会把 subtasks
/// 级联删光。每个迁移提交前各自做外键检查（见 [`apply_migration`]）；全部完成后再整体检查一遍——
/// 此时剩下的只可能是迁移前就存在的违规，记日志后照常打开外键。
pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch("PRAGMA foreign_keys = OFF")?;
    let migrated = run_migrations(conn);
    let remaining = migrated.as_ref().ok().map(|_| foreign_key_violations(conn));
    // 不论成败都恢复外键（失败时调用方会放弃这个连接，恢复也无害）
    let restored = conn.execute_batch("PRAGMA foreign_keys = ON");
    migrated?;
    restored?;
    ensure_runtime_indexes(conn)?;
    if let Some(remaining) = remaining {
        let remaining: Vec<FkViolation> = remaining?.into_iter().collect();
        if !remaining.is_empty() {
            log::warn!(
                "[db] 数据库里有迁移前就存在的外键违规（不影响使用）：{}",
                describe_violations(&remaining)
            );
        }
    }
    Ok(())
}

/// 运行时性能索引（幂等，不改变迁移版本号，兼容已升级到最新版本的存量库）。
///
/// 提醒调度每分钟扫描 `completed = 0 AND notified = 0 AND notify_at IS NOT NULL`：
/// 部分索引仅收录极少数待提醒记录，避免对历史已完成待办做全量扫描。
fn ensure_runtime_indexes(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_todos_pending_notify
         ON todos(notify_at)
         WHERE completed = 0 AND notified = 0 AND notify_at IS NOT NULL;",
    )
}

type MigrationFn = fn(&Connection) -> Result<()>;

/// 全部迁移，按版本号升序。新增迁移只需在末尾追加一项。
const MIGRATIONS: &[(i32, MigrationFn)] = &[
    (1, migration_v1),
    (2, migration_v2),
    (3, migration_v3),
    (4, migration_v4),
    (5, migration_v5),
    (6, migration_v6),
    (7, migration_v7),
    (8, migration_v8),
    (9, migration_v9),
    (10, migration_v10),
    (11, migration_v11),
    (12, migration_v12),
    (13, migration_v13),
    (14, migration_v14),
    (15, migration_v15),
    (16, migration_v16),
    (17, migration_v17),
    (18, migration_v18),
    (19, migration_v19),
    (20, migration_v20),
    (21, migration_v21),
    (22, migration_v22),
    (23, migration_v23),
    (24, migration_v24),
    (25, migration_v25),
    (26, migration_v26),
    (27, migration_v27),
    (28, migration_v28),
    (29, migration_v29),
    (30, migration_v30),
    (31, migration_v31),
    (32, migration_v32),
];

/// 最新迁移版本号（启动时可与 [`current_version`] 比较，判断是否有待执行迁移，例如迁移前备份）
pub const LATEST_VERSION: i32 = 32;

fn ensure_migrations_table(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (datetime('now', 'localtime'))
        )",
        [],
    )?;
    Ok(())
}

/// 当前已应用的最高迁移版本（全新库为 0）
pub fn current_version(conn: &Connection) -> Result<i32> {
    ensure_migrations_table(conn)?;
    conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM migrations",
        [],
        |row| row.get(0),
    )
}

pub fn run_migrations(conn: &Connection) -> Result<()> {
    run_migrations_to(conn, i32::MAX)
}

/// 依次应用 `(当前版本, target]` 区间内的迁移；每个迁移各自一个事务（见 `apply_migration`）。
pub(crate) fn run_migrations_to(conn: &Connection, target: i32) -> Result<()> {
    debug_assert_eq!(MIGRATIONS.last().map(|(v, _)| *v), Some(LATEST_VERSION));
    let current = current_version(conn)?;
    for &(version, migration) in MIGRATIONS {
        if version > current && version <= target {
            apply_migration(conn, version, migration)?;
        }
    }
    Ok(())
}

/// 迁移 v32：排序与提醒各有自己的版本（字段组版本，契约 `.trellis/spec/backend/sync-protocol.md` §3.3.1）。
///
/// - `todos.sort_updated_at` / `subtasks.sort_updated_at`：`sort_order` 的版本；`todos.remind_updated_at`：提醒那组字段的版本。
///   都可空，NULL = 没有版本、跟着记录的 `updated_at` 走。存量行不回填：回填成 `updated_at` 会把旧的排序 / 提醒说得比实际新，
///   盖掉别处更新的。`ALTER TABLE` 不触发 `local_seq` 触发器，不算本地变更；旧版本按显式列读写，新建的行就是 NULL
/// - 作废 WebDAV 基准 ETag：旧版本合并时只比较 `updatedAt`，"只有排序 / 提醒变了"的文档它看过却没采纳，基准已经记成那一份。
///   升级后要重新看一遍全文，否则条件 GET 只会得到 304
///
/// 可以重跑（同 v31）
fn migration_v32(conn: &Connection) -> Result<()> {
    for (table, column) in [
        ("todos", "sort_updated_at"),
        ("todos", "remind_updated_at"),
        ("subtasks", "sort_updated_at"),
    ] {
        if conn
            .prepare(&format!("SELECT {column} FROM {table} LIMIT 0"))
            .is_err()
        {
            conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT"), [])?;
        }
    }
    crate::db::settings_kv::set_setting(conn, "webdav_remote_etag", "")?;
    Ok(())
}

/// 迁移 v31：多待办清单（11-09 multi-list-windows，PC ↔ cloud 数据契约见该任务的 `contract.md`）。
///
/// 参与同步（`todo_lists` 接 v28 的 `local_seq` 触发器）：
/// - `todo_lists`：清单。`id` 不用 AUTOINCREMENT——新清单的 id 由 `ids::new_id` 生成（毫秒 × 1000 + 随机，
///   与 cloud 同一算法），两台设备离线各建一个也不撞号。名称**不加**唯一约束：同步造成的重名要能落库（容忍），
///   PC 只在本机新建 / 改名时校验
/// - 默认清单：id 1、"待办清单"、`sort_order` 0、`created_at` = `updated_at` = `2000-01-01 00:00:00`（固定的早时间：
///   两台设备各自迁移出的 id 1 不互相"抢"，任何一次改名都胜出）。在建触发器之前插入，不算本地变更
/// - `todos.list_id INTEGER`（可空，契约 §12）：NULL = 归属**未知**，不等于默认清单。存量待办全部是 NULL——它们可能
///   早已被别的设备放进了某个清单，这台设备（以前跑的是不认识清单的旧版本）只是不知道；写成 1 的话，同一版本平局保留本地，
///   它永远学不到真实归属，之后一上传还会把文档里的 `listId` 全改成 1。未知时界面按默认清单显示，合并时从远端学到真实归属。
///   新建 / 导入旧备份一律写具体值。`ALTER TABLE` 不触发 UPDATE 触发器，也不算本地变更。不加外键：指向不存在（含已删除）
///   的清单时由读侧兜底按默认清单显示，记录不改写
/// - `todos.list_updated_at TEXT`（可空，契约 §13）：`list_id` 这一个字段自己的版本，归属按它做字段级 LWW（过时的副本
///   不会把旧归属带进新版本、吞掉别处的「移到清单」）。只有显式设置清单时才写；存量行是 NULL
/// - 作废 WebDAV 基准 ETag（`webdav_remote_etag`）：升级后第一次同步一定是无条件 GET——远端没变时条件 GET 只会得到 304，
///   存量待办就迟迟学不到归属
/// - `list_tombstones(entity_id, deleted_at)`：清单删除墓碑，同步文档里是独立顶层键 `listTombstones`——不进共用的
///   `tombstones`：v2.5.0 / 3.0.x 丢弃未知 `entityType` 后按本地表重建 `tombstones`，会把它抹掉，已删的清单随后复活。
///   与 `tombstones` 一样不接触发器（合并远端墓碑不是本地变更；本地删除清单时 `todo_lists` 的 DELETE 已经计数）；
///   与 `tombstones` 不同的是永不过期（契约 §13-10）
///
/// 设备本地（不同步、不导出、不接 `local_seq`，性质同 `screen_configs` / 收纳箱表）：
/// - `window_prefs`：每个窗口（清单窗口 `list:<清单 id>`、日历窗口 `calendar`）的隐藏 / 深色 / 视图模式 /
///   展开全部子任务 / 日历清单筛选（`NULL` = 全部，否则清单 id 的 JSON 数组）
/// - `window_layouts`：每个 (窗口, 屏幕组合) 的客户区物理像素几何与是否锁定（口径同 `screen_configs`），
///   随 `window_prefs` 行级联删除
/// - 种子：`list:1` 继承原主窗口——`text_theme`（`"light"` = 深色主题，语义反转）、`view_mode`，以及每条
///   `screen_configs` 的位置 / 尺寸 / `is_fixed`；`calendar` 隐藏 = `!show_calendar`、深色同 `list:1`。原来开着日历时
///   把每条 `screen_configs` 的矩形按左 40%（取整）/ 右 60% 切开，左给 `list:1`、右给 `calendar`，两者锁定相同；没开
///   日历时 `calendar` 没有布局（第一次显示时由界面决定位置）。展开全部子任务存在 app 的 `ui-state.json` 里，由 app
///   首次启动时迁移，不在这里
fn migration_v31(conn: &Connection) -> Result<()> {
    use crate::db::models::{DEFAULT_LIST_CREATED_AT, DEFAULT_LIST_ID, DEFAULT_LIST_NAME};

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS todo_lists (
            id          INTEGER PRIMARY KEY,
            name        TEXT    NOT NULL,
            sort_order  INTEGER NOT NULL DEFAULT 0,
            created_at  TEXT    NOT NULL,
            updated_at  TEXT    NOT NULL
        );
        CREATE TABLE IF NOT EXISTS list_tombstones (
            entity_id   INTEGER PRIMARY KEY,
            deleted_at  TEXT    NOT NULL
        );
        CREATE TABLE IF NOT EXISTS window_prefs (
            window_key      TEXT    PRIMARY KEY,
            hidden          INTEGER NOT NULL DEFAULT 0,
            dark            INTEGER NOT NULL DEFAULT 0,
            view_mode       TEXT    NOT NULL DEFAULT 'list',
            expand_all      INTEGER NOT NULL DEFAULT 0,
            calendar_filter TEXT,
            updated_at      TEXT    NOT NULL
        );
        CREATE TABLE IF NOT EXISTS window_layouts (
            window_key       TEXT    NOT NULL REFERENCES window_prefs(window_key) ON DELETE CASCADE,
            screen_config_id TEXT    NOT NULL,
            x                INTEGER NOT NULL,
            y                INTEGER NOT NULL,
            width            INTEGER NOT NULL,
            height           INTEGER NOT NULL,
            is_fixed         INTEGER NOT NULL DEFAULT 0,
            updated_at       TEXT    NOT NULL,
            PRIMARY KEY (window_key, screen_config_id)
        );
        CREATE INDEX IF NOT EXISTS idx_window_layouts_screen ON window_layouts(screen_config_id);",
    )?;
    // 整个迁移可以重跑（同 v18 / v19 的写法）：外部工具回退过版本号、但表和列还在的库（e2e 用最新库逆向造旧库）
    // 不会因"列已存在"启动失败；表 / 触发器都是 IF NOT EXISTS，种子都是 INSERT OR IGNORE
    let has_column = |column: &str| {
        conn.prepare(&format!("SELECT {column} FROM todos LIMIT 0"))
            .is_ok()
    };
    if !has_column("list_id") {
        // 不给默认值：存量行是 NULL（未知），见上
        conn.execute("ALTER TABLE todos ADD COLUMN list_id INTEGER", [])?;
    }
    if !has_column("list_updated_at") {
        conn.execute("ALTER TABLE todos ADD COLUMN list_updated_at TEXT", [])?;
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_todos_list_id ON todos(list_id)",
        [],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO todo_lists (id, name, sort_order, created_at, updated_at)
         VALUES (?1, ?2, 0, ?3, ?3)",
        rusqlite::params![DEFAULT_LIST_ID, DEFAULT_LIST_NAME, DEFAULT_LIST_CREATED_AT],
    )?;
    // 升级后第一次同步无条件 GET（`webdav_remote_etag` 是设备本地的同步状态键，不参与设置同步）
    crate::db::settings_kv::set_setting(conn, "webdav_remote_etag", "")?;
    // 种子在建触发器之前写入：迁移本身不算本地变更
    for event in ["insert", "update", "delete"] {
        conn.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS trg_todo_lists_{event}_local_seq
             AFTER {upper} ON todo_lists
             BEGIN
                 UPDATE sync_meta SET value = value + 1 WHERE key = 'local_seq';
             END;",
            upper = event.to_uppercase(),
        ))?;
    }
    seed_window_prefs(conn)
}

/// v31 窗口属性的种子数据：默认清单窗口继承原主窗口，日历窗口按原来是否显示日历（见 [`migration_v31`]）
fn seed_window_prefs(conn: &Connection) -> Result<()> {
    let setting = |key: &str| -> Result<Option<String>> {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()
    };
    // text_theme 描述的是文字颜色："light"（浅色文字）= 深色主题开启（同 app `AppState.is_dark_theme`）
    let dark = setting("text_theme")?.as_deref() == Some("light");
    let view_mode = match setting("view_mode")?.as_deref() {
        Some("quadrant") => "quadrant",
        _ => "list",
    };
    let show_calendar = setting("show_calendar")?.as_deref() == Some("true");

    conn.execute(
        "INSERT OR IGNORE INTO window_prefs (window_key, hidden, dark, view_mode, updated_at)
         VALUES ('list:1', 0, ?1, ?2, datetime('now', 'localtime'))",
        rusqlite::params![dark as i32, view_mode],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO window_prefs (window_key, hidden, dark, updated_at)
         VALUES ('calendar', ?1, ?2, datetime('now', 'localtime'))",
        rusqlite::params![!show_calendar as i32, dark as i32],
    )?;

    let configs: Vec<(String, i32, i32, i32, i32, i32)> = {
        let mut stmt = conn.prepare(
            "SELECT config_id, window_x, window_y, window_width, window_height, is_fixed
             FROM screen_configs ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        rows.collect::<Result<_>>()?
    };
    let mut layout = conn.prepare(
        "INSERT OR IGNORE INTO window_layouts
             (window_key, screen_config_id, x, y, width, height, is_fixed, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now', 'localtime'))",
    )?;
    for (screen, x, y, width, height, fixed) in configs {
        let fixed = (fixed != 0) as i32;
        // 开着日历时主窗口是加宽后的整体：左栏（清单）默认占 40%（`main_window` 的 `relative(0.4)`），右边是日历。
        // 尺寸不合法的记录（app 恢复时本来就忽略几何）原样留给默认清单，只继承锁定
        if show_calendar && width >= 2 && height > 0 {
            let left = ((f64::from(width) * 0.4).round() as i32).clamp(1, width - 1);
            layout.execute(rusqlite::params![
                "list:1", screen, x, y, left, height, fixed
            ])?;
            layout.execute(rusqlite::params![
                "calendar",
                screen,
                x.saturating_add(left),
                y,
                width - left,
                height,
                fixed
            ])?;
        } else {
            layout.execute(rusqlite::params![
                "list:1", screen, x, y, width, height, fixed
            ])?;
        }
    }
    Ok(())
}

/// 迁移 v30：收纳箱隐藏图标（10-16 fence-hidden-items）。
///
/// - `fence_items.hidden`：右键「隐藏」的标记。只影响收纳箱的显示，不改文件属性、不移动文件；以 `.` 开头的
///   项目按名字自动隐藏（`fence_fs::is_auto_hidden_name`），不存标记
/// - `fences.show_hidden`：每个收纳箱「显示隐藏的图标」的开关（开启时隐藏项半透明显示）
///
/// 两列都有默认值 0：升级后已有项目全部可见、开关关闭。旧版本（3.0.0 等）按显式列名读写这两张表，新列不影响它们，
/// 只是回退后看不到隐藏效果。与 v29 一样是设备本地数据：不接 `local_seq` 触发器与墓碑，不导出、不同步
fn migration_v30(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE fence_items ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE fences ADD COLUMN show_hidden INTEGER NOT NULL DEFAULT 0;",
    )
}

/// 迁移 v29：桌面收纳箱（10-15 desktop-fence）。
///
/// - `fences`：收纳箱元数据。`x` / `y` / `width` / `height` 是物理像素（虚拟屏幕坐标），
///   `width` / `height` 为展开态尺寸；`folder_name` 是收纳根目录下的子文件夹名
/// - `fence_items`：只是排序与原始路径的附加信息，内容以收纳文件夹为准（集成阶段按文件夹对账）
/// - `fence_layouts`：按屏幕组合分别记忆的位置与尺寸（PRD R5），`screen_config_id` 与 `screen_configs.config_id`
///   同一格式；`fences.x/y/width/height` 保留为"最近一次用户调整的位置"，当前组合没有记录时回退到它
///
/// 三张表都是设备相关数据（路径、屏幕坐标），性质同 `screen_configs`：不进导出 / WebDAV 同步，
/// **不**接 v28 的 `local_seq` 变更计数触发器与墓碑。
///
/// - settings 键 `fence_onedrive_notice_shown`：桌面被 OneDrive 重定向时，首次收纳的一次性提示是否
///   已显示过。同样是设备本地状态：不在 `SYNCED_SETTING_KEYS`、不在 `AppSettings`，不导出、不同步
fn migration_v29(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS fences (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            title        TEXT    NOT NULL,
            folder_name  TEXT    NOT NULL UNIQUE,
            x            INTEGER NOT NULL,
            y            INTEGER NOT NULL,
            width        INTEGER NOT NULL,
            height       INTEGER NOT NULL,
            collapsed    INTEGER NOT NULL DEFAULT 0,
            locked       INTEGER NOT NULL DEFAULT 0,
            bg_color     TEXT    NOT NULL DEFAULT '#000000',
            bg_alpha     REAL    NOT NULL DEFAULT 0.45,
            icon_size    INTEGER NOT NULL DEFAULT 48,
            sort_order   INTEGER NOT NULL DEFAULT 0,
            created_at   TEXT    NOT NULL,
            updated_at   TEXT    NOT NULL
        );
        CREATE TABLE IF NOT EXISTS fence_items (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            fence_id      INTEGER NOT NULL REFERENCES fences(id) ON DELETE CASCADE,
            file_name     TEXT    NOT NULL,
            original_path TEXT,
            sort_order    INTEGER NOT NULL DEFAULT 0,
            UNIQUE (fence_id, file_name)
        );
        CREATE TABLE IF NOT EXISTS fence_layouts (
            fence_id         INTEGER NOT NULL REFERENCES fences(id) ON DELETE CASCADE,
            screen_config_id TEXT    NOT NULL,
            x                INTEGER NOT NULL,
            y                INTEGER NOT NULL,
            width            INTEGER NOT NULL,
            height           INTEGER NOT NULL,
            updated_at       TEXT    NOT NULL,
            PRIMARY KEY (fence_id, screen_config_id)
        );
        INSERT OR IGNORE INTO settings (key, value, updated_at)
            VALUES ('fence_onedrive_notice_shown', 'false', datetime('now', 'localtime'));",
    )
}

/// 迁移 v28：同步重构（10-02 全面优化 R1）。
///
/// - `sync_meta(key, value)`：本地变更计数。`local_seq` 由 todos / subtasks 的
///   AFTER INSERT / UPDATE / DELETE 触发器递增，`synced_seq` 记录最近一次成功同步时的
///   `local_seq`；二者不等即"有未上传的本地变更"。替代旧的 `updated_at > last_sync_at`
///   字符串比较（两边格式不同，当天修改永远判成无变更，A1）。
///   种子 `local_seq=1, synced_seq=0`：升级后首次同步必定执行一次合并上传。
/// - `tombstones(entity_type, entity_id, deleted_at)`：删除墓碑，删除随同步传播（A3）。
/// - 存量时间规范化为 `YYYY-MM-DD HH:MM:SS`（K1）：只改格式，不刷新 `updated_at`；
///   在建触发器之前执行，不计为本地变更。无法识别的值原样保留。
/// - 新 settings 键：`webdav_remote_etag`（条件请求基准 ETag）、
///   `webdav_synced_settings_at`（基准版本里的 settingsUpdatedAt）。`webdav_last_modified` 保留。
fn migration_v28(conn: &Connection) -> Result<()> {
    normalize_stored_datetimes(conn)?;

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_meta (
            key   TEXT PRIMARY KEY,
            value INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO sync_meta (key, value) VALUES ('local_seq', 1);
        INSERT OR IGNORE INTO sync_meta (key, value) VALUES ('synced_seq', 0);
        CREATE TABLE IF NOT EXISTS tombstones (
            entity_type TEXT    NOT NULL,
            entity_id   INTEGER NOT NULL,
            deleted_at  TEXT    NOT NULL,
            PRIMARY KEY (entity_type, entity_id)
        );",
    )?;

    for table in ["todos", "subtasks"] {
        for event in ["insert", "update", "delete"] {
            conn.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS trg_{table}_{event}_local_seq
                 AFTER {upper} ON {table}
                 BEGIN
                     UPDATE sync_meta SET value = value + 1 WHERE key = 'local_seq';
                 END;",
                upper = event.to_uppercase(),
            ))?;
        }
    }

    for key in ["webdav_remote_etag", "webdav_synced_settings_at"] {
        conn.execute(
            "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES (?1, '', datetime('now', 'localtime'))",
            [key],
        )?;
    }
    Ok(())
}

/// 把存量时间列规范化为 K1 格式（`T` → 空格、补秒、截断小数秒、带时区的换算为本地）。
/// 只改格式，不碰 `updated_at` 的取值语义；无法识别的值原样保留。
fn normalize_stored_datetimes(conn: &Connection) -> Result<()> {
    use crate::db::time::{normalize_datetime, DefaultTime};

    let columns: [(&str, &str, DefaultTime); 7] = [
        ("todos", "notify_at", DefaultTime::Notify),
        ("todos", "start_time", DefaultTime::StartOfDay),
        ("todos", "end_time", DefaultTime::EndOfDay),
        ("todos", "created_at", DefaultTime::StartOfDay),
        ("todos", "updated_at", DefaultTime::StartOfDay),
        ("subtasks", "created_at", DefaultTime::StartOfDay),
        ("subtasks", "updated_at", DefaultTime::StartOfDay),
    ];
    for (table, column, default) in columns {
        let rows: Vec<(i64, String)> = {
            let mut stmt = conn.prepare(&format!(
                "SELECT id, CAST({column} AS TEXT) FROM {table} WHERE {column} IS NOT NULL"
            ))?;
            let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            mapped.collect::<Result<_>>()?
        };
        for (id, value) in rows {
            if let Some(normalized) = normalize_datetime(&value, default) {
                if normalized != value {
                    conn.execute(
                        &format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"),
                        rusqlite::params![normalized, id],
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// 迁移 v27：新增 `fixed_embed_desktop` settings key。
///
/// "固定模式时，嵌入桌面中"开关（仅 Windows）：开启后进入固定模式即把主窗口以 Progman
/// 为 owner 并常驻 Z 序底部，嵌在桌面图标之上、所有应用窗口之下，Win+D / Win+M 不会
/// 最小化它。它是全局偏好而不是第三种窗口模式：当前是否固定仍由 `is_fixed` /
/// `screen_configs.is_fixed` 记录，`screen_configs` 不需要新列。
/// 默认 false：升级后的用户固定模式行为不变。
fn migration_v27(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('fixed_embed_desktop', 'false', datetime('now', 'localtime'))",
        [],
    )?;
    Ok(())
}

/// 迁移 v26：新增 `window_bg_color` / `window_bg_alpha` settings key。
///
/// 窗口底色与背景透明度（issue #9 第 4 点）。默认值取自 `models.rs` 的常量，
/// 等价于改为可配置之前深色主题多层半透明黑的合成观感，保证老用户升级后外观不变。
/// 仅深色主题下生效，浅色主题是不透明白底。
fn migration_v26(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('window_bg_color', ?1, datetime('now', 'localtime'))",
        [crate::db::models::DEFAULT_WINDOW_BG_COLOR],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('window_bg_alpha', ?1, datetime('now', 'localtime'))",
        [crate::db::models::DEFAULT_WINDOW_BG_ALPHA.to_string()],
    )?;
    Ok(())
}

/// 迁移 v25：新增 `top_on_wake` settings key。
///
/// 贴边自动隐藏唤起窗口时是否临时置顶。默认开启——不置顶时窗口只是移回锚点，
/// Z 序不变，会被最大化/无边框全屏窗口完全遮住（issue #9 第 5 点）。
/// 允许关闭是为了照顾全屏游戏等不希望被打断的场景。
fn migration_v25(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('top_on_wake', 'true', datetime('now', 'localtime'))",
        [],
    )?;
    Ok(())
}

/// 迁移 v24：新增 `webdav_last_modified` settings key。
///
/// 用于 PC 端 WebDAV 同步走条件 PUT（`If-Unmodified-Since`），避免覆盖
/// cloud 端 / 其它 PC 并发写入。值是 server 在 `Last-Modified` header 返回的
/// HTTP 日期字符串（例如 `Wed, 13 May 2026 12:34:56 GMT`），初始为空。
///
/// 使用 `INSERT OR IGNORE` 保护已存在的值不被覆盖（防止重复 migration 误擦数据）。
fn migration_v24(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('webdav_last_modified', '', datetime('now', 'localtime'))",
        [],
    )?;
    Ok(())
}

/// 迁移 v23：移除所有 AI Agent / 任务调度 / 工作流相关表和字段。
///
/// 删除的表：agent_configs / agent_executions / workflow_steps / task_dependencies / prompt_templates。
/// 从 todos 表移除：agent_id / agent_project_path / schedule_strategy / cron_expression /
///   schedule_enabled / last_scheduled_run / post_action / workflow_enabled / workflow_current_step。
/// 从 subtasks 表移除：schedule_status / priority_score / max_retries / retry_count /
///   timeout_secs / scheduled_at / last_scheduled_run / schedule_error。
///
/// 重复提醒字段（repeat_enabled / repeat_type / repeat_interval / repeat_weekdays /
/// repeat_month_day）保留，由 v22 引入。
fn migration_v23(conn: &Connection) -> Result<()> {
    // 删除 AI Agent 相关表
    conn.execute_batch(
        "DROP TABLE IF EXISTS agent_executions;
         DROP TABLE IF EXISTS workflow_steps;
         DROP TABLE IF EXISTS task_dependencies;
         DROP TABLE IF EXISTS prompt_templates;
         DROP TABLE IF EXISTS agent_configs;",
    )?;

    // 移除 todos 表的 Agent / 调度 / 工作流字段
    // SQLite 3.35+ 支持 ALTER TABLE DROP COLUMN（rusqlite 0.32 bundled SQLite >= 3.40 满足）
    conn.execute_batch(
        "ALTER TABLE todos DROP COLUMN agent_id;
         ALTER TABLE todos DROP COLUMN agent_project_path;
         ALTER TABLE todos DROP COLUMN schedule_strategy;
         ALTER TABLE todos DROP COLUMN cron_expression;
         ALTER TABLE todos DROP COLUMN schedule_enabled;
         ALTER TABLE todos DROP COLUMN last_scheduled_run;
         ALTER TABLE todos DROP COLUMN post_action;
         ALTER TABLE todos DROP COLUMN workflow_enabled;
         ALTER TABLE todos DROP COLUMN workflow_current_step;",
    )?;

    // 移除 subtasks 表的调度字段
    conn.execute_batch(
        "DROP INDEX IF EXISTS idx_subtasks_schedule_status;
         ALTER TABLE subtasks DROP COLUMN schedule_status;
         ALTER TABLE subtasks DROP COLUMN priority_score;
         ALTER TABLE subtasks DROP COLUMN max_retries;
         ALTER TABLE subtasks DROP COLUMN retry_count;
         ALTER TABLE subtasks DROP COLUMN timeout_secs;
         ALTER TABLE subtasks DROP COLUMN scheduled_at;
         ALTER TABLE subtasks DROP COLUMN last_scheduled_run;
         ALTER TABLE subtasks DROP COLUMN schedule_error;",
    )?;

    Ok(())
}

/// 迁移 v22：todos 表新增重复提醒字段
fn migration_v22(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE todos ADD COLUMN repeat_enabled INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE todos ADD COLUMN repeat_type TEXT;
         ALTER TABLE todos ADD COLUMN repeat_interval INTEGER NOT NULL DEFAULT 1;
         ALTER TABLE todos ADD COLUMN repeat_weekdays TEXT;
         ALTER TABLE todos ADD COLUMN repeat_month_day INTEGER;",
    )
}

/// 迁移 v21：移除内置提示词模板
fn migration_v21(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM prompt_templates WHERE is_builtin = 1", [])?;
    Ok(())
}

/// 迁移 v20：工作流上下文传递支持
/// - agent_executions 新增 session_id 字段，保存 Agent 会话 ID
/// - workflow_steps 新增 carry_context 字段，标记是否带入上一步结果
fn migration_v20(conn: &Connection) -> Result<()> {
    conn.execute(
        "ALTER TABLE agent_executions ADD COLUMN session_id TEXT",
        [],
    )?;
    conn.execute(
        "ALTER TABLE workflow_steps ADD COLUMN carry_context INTEGER NOT NULL DEFAULT 0",
        [],
    )?;
    Ok(())
}

/// 迁移 v11：创建 agent_executions 表，持久化 Agent 执行记录和日志。
fn migration_v11(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_executions (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id         TEXT    NOT NULL,
            subtask_id      INTEGER,
            agent_id        INTEGER,
            status          TEXT    NOT NULL DEFAULT 'running',
            logs            TEXT    NOT NULL DEFAULT '[]',
            result_text     TEXT    NOT NULL DEFAULT '',
            error           TEXT,
            input_tokens    INTEGER NOT NULL DEFAULT 0,
            output_tokens   INTEGER NOT NULL DEFAULT 0,
            start_time_ms   INTEGER NOT NULL DEFAULT 0,
            duration_ms     INTEGER NOT NULL DEFAULT 0,
            created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
            FOREIGN KEY (subtask_id) REFERENCES subtasks(id) ON DELETE SET NULL,
            FOREIGN KEY (agent_id) REFERENCES agent_configs(id) ON DELETE SET NULL
        );
        CREATE INDEX IF NOT EXISTS idx_agent_executions_subtask ON agent_executions(subtask_id);
        CREATE INDEX IF NOT EXISTS idx_agent_executions_task ON agent_executions(task_id);",
    )
}

/// 迁移 v12：agent_executions 表新增 agent_type 字段，
/// 支持前端按 Agent 类型分别处理日志显示。
fn migration_v12(conn: &Connection) -> Result<()> {
    conn.execute(
        "ALTER TABLE agent_executions ADD COLUMN agent_type TEXT NOT NULL DEFAULT ''",
        [],
    )?;
    Ok(())
}

/// 迁移 v13：扩展 subtasks 表增加调度相关字段。
fn migration_v13(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE subtasks ADD COLUMN schedule_status TEXT NOT NULL DEFAULT 'none';
         ALTER TABLE subtasks ADD COLUMN priority_score INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE subtasks ADD COLUMN max_retries INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE subtasks ADD COLUMN retry_count INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE subtasks ADD COLUMN timeout_secs INTEGER NOT NULL DEFAULT 600;
         ALTER TABLE subtasks ADD COLUMN scheduled_at TEXT;
         ALTER TABLE subtasks ADD COLUMN last_scheduled_run TEXT;
         ALTER TABLE subtasks ADD COLUMN schedule_error TEXT;
         CREATE INDEX IF NOT EXISTS idx_subtasks_schedule_status ON subtasks(schedule_status);",
    )
}

/// 迁移 v14：扩展 todos 表增加调度策略字段。
fn migration_v14(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE todos ADD COLUMN schedule_strategy TEXT NOT NULL DEFAULT 'manual';
         ALTER TABLE todos ADD COLUMN cron_expression TEXT;
         ALTER TABLE todos ADD COLUMN schedule_enabled INTEGER NOT NULL DEFAULT 0;",
    )
}

/// 迁移 v15：创建任务依赖关系表。
fn migration_v15(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS task_dependencies (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            subtask_id      INTEGER NOT NULL,
            depends_on_id   INTEGER NOT NULL,
            dependency_type TEXT    NOT NULL DEFAULT 'finish-to-start',
            created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
            FOREIGN KEY (subtask_id) REFERENCES subtasks(id) ON DELETE CASCADE,
            FOREIGN KEY (depends_on_id) REFERENCES subtasks(id) ON DELETE CASCADE,
            UNIQUE(subtask_id, depends_on_id)
        );
        CREATE INDEX IF NOT EXISTS idx_task_deps_subtask ON task_dependencies(subtask_id);
        CREATE INDEX IF NOT EXISTS idx_task_deps_depends ON task_dependencies(depends_on_id);",
    )
}

/// 迁移 v16：创建 Prompt 模板表（内置模板已在 v21 中移除）。
fn migration_v16(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS prompt_templates (
            id                  TEXT PRIMARY KEY,
            name                TEXT NOT NULL,
            category            TEXT,
            description         TEXT,
            template_content    TEXT NOT NULL,
            variables           TEXT NOT NULL DEFAULT '[]',
            recommended_agent   TEXT,
            is_builtin          INTEGER NOT NULL DEFAULT 0,
            created_at          TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
            updated_at          TEXT NOT NULL DEFAULT (datetime('now', 'localtime'))
        );",
    )
}

/// 迁移 v17：给 todos 表添加 last_scheduled_run 字段，用于 Cron 定时任务触发时间记录。
fn migration_v17(conn: &Connection) -> Result<()> {
    conn.execute("ALTER TABLE todos ADD COLUMN last_scheduled_run TEXT", [])?;
    Ok(())
}

/// 迁移 v18：给 todos 表添加 post_action 字段（已废弃，保留兼容）。
fn migration_v18(conn: &Connection) -> Result<()> {
    let has_column: bool = conn
        .prepare("SELECT post_action FROM todos LIMIT 0")
        .is_ok();
    if !has_column {
        conn.execute(
            "ALTER TABLE todos ADD COLUMN post_action TEXT NOT NULL DEFAULT 'none'",
            [],
        )?;
    }
    Ok(())
}

/// 迁移 v19：创建 workflow_steps 表 + todos 表新增工作流字段。
fn migration_v19(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_steps (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            todo_id     INTEGER NOT NULL,
            step_order  INTEGER NOT NULL,
            step_type   TEXT NOT NULL CHECK(step_type IN ('subtask', 'prompt')),
            subtask_id  INTEGER,
            prompt_text TEXT,
            status      TEXT NOT NULL DEFAULT 'pending',
            created_at  TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
            FOREIGN KEY (todo_id) REFERENCES todos(id) ON DELETE CASCADE,
            FOREIGN KEY (subtask_id) REFERENCES subtasks(id) ON DELETE SET NULL
        );
        CREATE INDEX IF NOT EXISTS idx_workflow_steps_todo ON workflow_steps(todo_id, step_order);",
    )?;

    let has_wf_enabled: bool = conn
        .prepare("SELECT workflow_enabled FROM todos LIMIT 0")
        .is_ok();
    if !has_wf_enabled {
        conn.execute_batch(
            "ALTER TABLE todos ADD COLUMN workflow_enabled INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE todos ADD COLUMN workflow_current_step INTEGER NOT NULL DEFAULT -1;",
        )?;
    }
    Ok(())
}

/// 迁移 v10：简化 agent_configs 表，移除不再需要的字段。
/// 自动检测模式下 API key、sandbox 等由 CLI 自行管理。
fn migration_v10(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE agent_configs_new (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            name            TEXT    NOT NULL,
            agent_type      TEXT    NOT NULL CHECK(agent_type IN ('claude_code', 'codex', 'custom')),
            cli_path        TEXT    NOT NULL DEFAULT '',
            enabled         INTEGER NOT NULL DEFAULT 1,
            created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
            updated_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime'))
        );
        INSERT INTO agent_configs_new (id, name, agent_type, cli_path, enabled, created_at, updated_at)
            SELECT id, name, agent_type, cli_path, enabled, created_at, updated_at FROM agent_configs;
        DROP TABLE agent_configs;
        ALTER TABLE agent_configs_new RENAME TO agent_configs;"
    )
}

/// 迁移 v9：todos 表新增 agent_id 和 agent_project_path 字段，
/// 用于在待办级别绑定 Agent 配置，子任务执行时使用。
fn migration_v9(conn: &Connection) -> Result<()> {
    conn.execute(
        "ALTER TABLE todos ADD COLUMN agent_id INTEGER REFERENCES agent_configs(id) ON DELETE SET NULL",
        [],
    )?;
    conn.execute("ALTER TABLE todos ADD COLUMN agent_project_path TEXT", [])?;
    Ok(())
}

/// 迁移 v8：创建 agent_configs 表，支持 AI Agent 集成
fn migration_v8(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_configs (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            name            TEXT    NOT NULL,
            agent_type      TEXT    NOT NULL CHECK(agent_type IN ('claude_code', 'codex', 'custom')),
            cli_path        TEXT    NOT NULL DEFAULT '',
            cli_version     TEXT    NOT NULL DEFAULT '',
            min_cli_version TEXT    NOT NULL DEFAULT '',
            api_key_encrypted TEXT  NOT NULL DEFAULT '',
            default_model   TEXT    NOT NULL DEFAULT '',
            max_concurrent  INTEGER NOT NULL DEFAULT 1,
            timeout_seconds INTEGER NOT NULL DEFAULT 300,
            capabilities    TEXT    NOT NULL DEFAULT '{}',
            env_vars        TEXT    NOT NULL DEFAULT '{}',
            sandbox_config  TEXT    NOT NULL DEFAULT '{}',
            enabled         INTEGER NOT NULL DEFAULT 1,
            created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
            updated_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime'))
        );"
    )
}

/// 迁移 v7：subtasks 表新增 content 列，支持 Markdown 内容
fn migration_v7(conn: &Connection) -> Result<()> {
    conn.execute("ALTER TABLE subtasks ADD COLUMN content TEXT", [])?;
    Ok(())
}

/// 迁移 v6：添加通知类型设置，支持系统通知和软件通知切换
fn migration_v6(conn: &Connection) -> Result<()> {
    // 初始化通知类型设置（默认系统通知）
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('notification_type', 'system', datetime('now', 'localtime'))",
        [],
    )?;

    Ok(())
}

/// 迁移 v5：添加 quadrant 字段，支持四象限视图
/// quadrant 值：1=重要紧急, 2=重要不紧急, 3=紧急不重要, 4=不紧急不重要
fn migration_v5(conn: &Connection) -> Result<()> {
    // 添加 quadrant 列，默认为 4（不紧急不重要）
    conn.execute(
        "ALTER TABLE todos ADD COLUMN quadrant INTEGER NOT NULL DEFAULT 4",
        [],
    )?;

    // 创建索引以优化四象限查询
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_todos_quadrant ON todos(quadrant)",
        [],
    )?;

    // 初始化视图模式设置（默认列表模式）
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('view_mode', 'list', datetime('now', 'localtime'))",
        [],
    )?;

    Ok(())
}

/// 迁移 v4：将 priority 字段改为 color 字段，支持自定义颜色
fn migration_v4(conn: &Connection) -> Result<()> {
    // 添加 color 列，默认橙色
    conn.execute(
        "ALTER TABLE todos ADD COLUMN color TEXT NOT NULL DEFAULT '#F59E0B'",
        [],
    )?;

    // 根据 priority 迁移颜色数据
    // high -> 红色 #EF4444
    conn.execute(
        "UPDATE todos SET color = '#EF4444' WHERE priority = 'high'",
        [],
    )?;
    // medium -> 橙色 #F59E0B (已是默认值)
    conn.execute(
        "UPDATE todos SET color = '#F59E0B' WHERE priority = 'medium'",
        [],
    )?;
    // low -> 绿色 #10B981
    conn.execute(
        "UPDATE todos SET color = '#10B981' WHERE priority = 'low'",
        [],
    )?;

    Ok(())
}

/// 迁移 v3：todos 表新增 start_time 和 end_time 字段，支持日历视图
fn migration_v3(conn: &Connection) -> Result<()> {
    // 新增 start_time 字段（开始时间，可为空）
    conn.execute("ALTER TABLE todos ADD COLUMN start_time TEXT", [])?;

    // 新增 end_time 字段（截止时间，可为空）
    conn.execute("ALTER TABLE todos ADD COLUMN end_time TEXT", [])?;

    // 创建索引以优化日历查询
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_todos_start_time ON todos(start_time)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_todos_end_time ON todos(end_time)",
        [],
    )?;

    // 初始化日历显示设置（默认关闭）
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES ('show_calendar', 'false', datetime('now', 'localtime'))",
        [],
    )?;

    Ok(())
}

/// 迁移 v2：新增屏幕配置表，支持多屏幕组合下保存不同的窗口位置
fn migration_v2(conn: &Connection) -> Result<()> {
    // 创建屏幕配置表
    conn.execute(
        "CREATE TABLE IF NOT EXISTS screen_configs (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            config_id       TEXT NOT NULL UNIQUE,
            display_name    TEXT,
            window_x        INTEGER NOT NULL,
            window_y        INTEGER NOT NULL,
            window_width    INTEGER NOT NULL,
            window_height   INTEGER NOT NULL,
            is_fixed        INTEGER NOT NULL DEFAULT 0,
            created_at      TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
            updated_at      TEXT NOT NULL DEFAULT (datetime('now', 'localtime'))
        )",
        [],
    )?;

    // 创建索引
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_screen_configs_config_id ON screen_configs(config_id)",
        [],
    )?;

    // 迁移旧的设置数据到新表（如果存在）
    // 读取旧的窗口位置和尺寸
    let old_position: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'window_position'",
            [],
            |row| row.get(0),
        )
        .ok();

    let old_size: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'window_size'",
            [],
            |row| row.get(0),
        )
        .ok();

    let old_is_fixed: bool = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'is_fixed'",
            [],
            |row| {
                let val: String = row.get(0)?;
                Ok(val == "true")
            },
        )
        .unwrap_or(false);

    // 如果有旧数据，创建一个默认的屏幕配置记录
    if let (Some(pos_json), Some(size_json)) = (old_position, old_size) {
        // 解析旧的位置和尺寸
        if let (Ok(pos), Ok(size)) = (
            serde_json::from_str::<serde_json::Value>(&pos_json),
            serde_json::from_str::<serde_json::Value>(&size_json),
        ) {
            let x = pos.get("x").and_then(|v| v.as_i64()).unwrap_or(100) as i32;
            let y = pos.get("y").and_then(|v| v.as_i64()).unwrap_or(100) as i32;
            let width = size.get("width").and_then(|v| v.as_i64()).unwrap_or(380) as i32;
            let height = size.get("height").and_then(|v| v.as_i64()).unwrap_or(600) as i32;

            // 使用 "legacy" 作为旧配置的标识，用户可以稍后删除
            conn.execute(
                "INSERT OR IGNORE INTO screen_configs 
                 (config_id, display_name, window_x, window_y, window_width, window_height, is_fixed) 
                 VALUES ('legacy', '旧版配置', ?1, ?2, ?3, ?4, ?5)",
                (x, y, width, height, if old_is_fixed { 1 } else { 0 }),
            )?;
        }
    }

    Ok(())
}

fn migration_v1(conn: &Connection) -> Result<()> {
    // 创建待办表
    conn.execute(
        "CREATE TABLE IF NOT EXISTS todos (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            title           TEXT NOT NULL,
            description     TEXT,
            priority        TEXT NOT NULL DEFAULT 'medium' CHECK(priority IN ('high', 'medium', 'low')),
            notify_at       TEXT,
            notify_before   INTEGER DEFAULT 0,
            notified        INTEGER DEFAULT 0,
            completed       INTEGER NOT NULL DEFAULT 0,
            sort_order      INTEGER NOT NULL DEFAULT 0,
            created_at      TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
            updated_at      TEXT NOT NULL DEFAULT (datetime('now', 'localtime'))
        )",
        [],
    )?;

    // 创建子任务表
    conn.execute(
        "CREATE TABLE IF NOT EXISTS subtasks (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            parent_id       INTEGER NOT NULL,
            title           TEXT NOT NULL,
            completed       INTEGER NOT NULL DEFAULT 0,
            sort_order      INTEGER NOT NULL DEFAULT 0,
            created_at      TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
            updated_at      TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
            FOREIGN KEY (parent_id) REFERENCES todos(id) ON DELETE CASCADE
        )",
        [],
    )?;

    // 创建设置表
    conn.execute(
        "CREATE TABLE IF NOT EXISTS settings (
            key             TEXT PRIMARY KEY,
            value           TEXT NOT NULL,
            updated_at      TEXT NOT NULL DEFAULT (datetime('now', 'localtime'))
        )",
        [],
    )?;

    // 创建索引
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_todos_completed ON todos(completed)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_todos_sort_order ON todos(sort_order)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_todos_notify_at ON todos(notify_at)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_subtasks_parent_id ON subtasks(parent_id)",
        [],
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("打开内存库失败");
        // 与 Database::new 保持一致，避免测试与真实启动路径行为分叉
        conn.execute("PRAGMA foreign_keys = ON", [])
            .expect("启用外键失败");
        conn
    }

    fn conn_with_migrations_table() -> Connection {
        let conn = fresh_conn();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS migrations (
                version INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL DEFAULT (datetime('now', 'localtime'))
            )",
            [],
        )
        .expect("创建 migrations 表失败");
        conn
    }

    fn max_version(conn: &Connection) -> i32 {
        conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM migrations",
            [],
            |row| row.get(0),
        )
        .expect("读取迁移版本失败")
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get::<_, i64>(0),
        )
        .expect("查询表是否存在失败")
            > 0
    }

    /// 迁移中途失败：已执行的 DDL 回滚、版本号不推进，下次启动可安全重跑。
    #[test]
    fn failed_migration_rolls_back_ddl_and_version() {
        let conn = conn_with_migrations_table();

        let result = apply_migration(&conn, 99, |c| {
            c.execute("CREATE TABLE probe (id INTEGER PRIMARY KEY)", [])?;
            // 模拟多语句迁移的后半截失败
            c.execute("INSERT INTO not_exists_table (id) VALUES (1)", [])?;
            Ok(())
        });

        assert!(result.is_err(), "迁移应当失败");
        assert!(!table_exists(&conn, "probe"), "失败迁移的 DDL 应当被回滚");
        assert_eq!(max_version(&conn), 0, "失败迁移不应写入版本号");

        // 重试：修好后重跑同一版本可以正常推进
        apply_migration(&conn, 99, |c| {
            c.execute("CREATE TABLE probe (id INTEGER PRIMARY KEY)", [])?;
            Ok(())
        })
        .expect("重试迁移应当成功");

        assert!(table_exists(&conn, "probe"));
        assert_eq!(max_version(&conn), 99);
    }

    /// 迁移新引入外键违规：报错并整体回滚，版本号不推进。
    #[test]
    fn migration_introducing_fk_violations_is_rolled_back() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");
        conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();

        let err = apply_migration(&conn, 99, |c| {
            c.execute("CREATE TABLE probe (id INTEGER PRIMARY KEY)", [])?;
            // 模拟重建表时漏拷父表数据：子任务指向不存在的待办
            c.execute(
                "INSERT INTO subtasks (id, parent_id, title) VALUES (1, 12345, '孤儿')",
                [],
            )?;
            Ok(())
        })
        .expect_err("应检测到外键违规");
        let message = err.to_string();
        assert!(
            message.contains("v99") && message.contains("subtasks"),
            "{message}"
        );
        assert!(!table_exists(&conn, "probe"), "整个迁移回滚");
        assert_eq!(max_version(&conn), LATEST_VERSION);
        let orphans: i64 = conn
            .query_row("SELECT COUNT(*) FROM subtasks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(orphans, 0);
    }

    /// 迁移前就存在的外键违规不阻止升级（只记日志），迁移后外键重新打开。
    #[test]
    fn preexisting_fk_violations_do_not_block_migrations() {
        let conn = fresh_conn();
        run_migrations_to(&conn, 27).expect("迁移到 v27 失败");
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO subtasks (id, parent_id, title) VALUES (5, 999, '外部工具留下的孤儿');",
        )
        .unwrap();

        migrate(&conn).expect("已有的孤儿记录不应阻止升级");
        assert_eq!(max_version(&conn), LATEST_VERSION);
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1, "迁移结束后外键重新打开");
        assert_eq!(foreign_key_violations(&conn).unwrap().len(), 1);
    }

    /// 从每一个历史版本（带数据，含已删除的 Agent / 工作流表里引用待办与子任务的行）
    /// 都能经启动路径升级到最新版本：外键关闭下的重建表（v10）与删表删列（v23）不丢待办 /
    /// 子任务、不留下外键违规，存量时间被规范化，结束后外键重新打开。
    #[test]
    fn every_historical_version_upgrades_with_its_data() {
        for from in 1..LATEST_VERSION {
            let conn = fresh_conn();
            run_migrations_to(&conn, from).expect("迁移到旧版本失败");
            assert_eq!(max_version(&conn), from);
            conn.execute_batch(
                "INSERT INTO todos (id, title, notify_at, created_at, updated_at)
                 VALUES (1, '老数据', '2026-05-01T09:30', '2026-04-01 10:00:00', '2026-04-02 11:00:00');
                 INSERT INTO subtasks (id, parent_id, title) VALUES (1, 1, '子任务');",
            )
            .unwrap();
            if (9..23).contains(&from) {
                conn.execute_batch(
                    "INSERT INTO agent_configs (id, name, agent_type) VALUES (1, 'a', 'custom');
                     UPDATE todos SET agent_id = 1 WHERE id = 1;",
                )
                .unwrap();
            }
            if (11..23).contains(&from) {
                conn.execute(
                    "INSERT INTO agent_executions (task_id, subtask_id, agent_id) VALUES ('t', 1, 1)",
                    [],
                )
                .unwrap();
            }
            if (15..23).contains(&from) {
                conn.execute_batch(
                    "INSERT INTO subtasks (id, parent_id, title) VALUES (2, 1, '依赖');
                     INSERT INTO task_dependencies (subtask_id, depends_on_id) VALUES (1, 2);",
                )
                .unwrap();
            }
            if (19..23).contains(&from) {
                conn.execute(
                    "INSERT INTO workflow_steps (todo_id, step_order, step_type, subtask_id)
                     VALUES (1, 0, 'subtask', 1)",
                    [],
                )
                .unwrap();
            }

            migrate(&conn).unwrap_or_else(|e| panic!("从 v{from} 升级失败: {e}"));
            assert_eq!(max_version(&conn), LATEST_VERSION, "from v{from}");
            let (title, notify_at): (String, String) = conn
                .query_row("SELECT title, notify_at FROM todos WHERE id = 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            assert_eq!(title, "老数据", "from v{from}");
            // 时间规范化是 v28 做的；已经是 v28 的库之后写入的值不会再被改写
            if from < 28 {
                assert_eq!(notify_at, "2026-05-01 09:30:00", "from v{from}");
            }
            let subtasks: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM subtasks WHERE parent_id = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(subtasks >= 1, "from v{from}: 子任务不能丢");
            let list_id: Option<i64> = conn
                .query_row("SELECT list_id FROM todos WHERE id = 1", [], |r| r.get(0))
                .unwrap();
            assert_eq!(list_id, None, "from v{from}: 存量待办的归属未知");
            assert!(
                foreign_key_violations(&conn).unwrap().is_empty(),
                "from v{from}"
            );
            let fk: i64 = conn
                .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
                .unwrap();
            assert_eq!(fk, 1, "from v{from}");
            assert!(!table_exists(&conn, "agent_configs"), "from v{from}");
        }
    }

    /// 启动路径（外键关闭下迁移）同样能把全新库迁到最新版本，并以外键开启的状态交付。
    #[test]
    fn migrate_entry_point_runs_with_foreign_keys_off_then_restores_them() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).expect("全新库迁移失败");
        assert_eq!(max_version(&conn), LATEST_VERSION);
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
        assert!(foreign_key_violations(&conn).unwrap().is_empty());
        // 二次调用是无操作
        migrate(&conn).unwrap();
        assert_eq!(max_version(&conn), LATEST_VERSION);
    }

    /// 全部迁移逐个包事务后，全新库仍能一次性迁到最新版本。
    #[test]
    fn fresh_database_migrates_to_latest_version() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("全新库迁移失败");

        assert_eq!(max_version(&conn), LATEST_VERSION);
        assert_eq!(LATEST_VERSION, 32);
        assert_eq!(
            MIGRATIONS.last().map(|(v, _)| *v),
            Some(LATEST_VERSION),
            "LATEST_VERSION 必须与迁移表末项一致"
        );
        assert!(table_exists(&conn, "todos"));
        assert!(table_exists(&conn, "subtasks"));
        assert!(table_exists(&conn, "settings"));
        assert!(table_exists(&conn, "screen_configs"));
        for table in [
            "todo_lists",
            "list_tombstones",
            "window_prefs",
            "window_layouts",
        ] {
            assert!(table_exists(&conn, table), "{table}");
        }
        // v23 已删除的 Agent 相关表不应残留
        assert!(!table_exists(&conn, "agent_configs"));
    }

    /// v27：settings 有 fixed_embed_desktop 键且默认 false；screen_configs 不加列。
    #[test]
    fn v27_adds_fixed_embed_desktop_key() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");

        let value: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'fixed_embed_desktop'",
                [],
                |row| row.get(0),
            )
            .expect("fixed_embed_desktop 键应存在");
        assert_eq!(value, "false");

        let has_is_desktop_column = conn
            .prepare("SELECT is_desktop FROM screen_configs")
            .is_ok();
        assert!(
            !has_is_desktop_column,
            "嵌入桌面是全局偏好，screen_configs 不应有 is_desktop 列"
        );
    }

    /// 迁移是幂等的：重复调用不重复执行、版本号不变。
    #[test]
    fn rerunning_migrations_is_noop() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("首次迁移失败");
        run_migrations(&conn).expect("二次迁移失败");

        assert_eq!(max_version(&conn), LATEST_VERSION);
    }

    fn meta(conn: &Connection, key: &str) -> i64 {
        conn.query_row("SELECT value FROM sync_meta WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .expect("读取 sync_meta 失败")
    }

    /// v28：sync_meta 种子、墓碑表、新 settings 键都在。
    #[test]
    fn v28_creates_sync_tables_and_seeds_counters() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");

        assert_eq!(meta(&conn, "local_seq"), 1);
        assert_eq!(meta(&conn, "synced_seq"), 0);
        assert!(table_exists(&conn, "tombstones"));
        conn.execute(
            "INSERT INTO tombstones (entity_type, entity_id, deleted_at) VALUES ('todo', 1, '2026-01-01 00:00:00')",
            [],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO tombstones (entity_type, entity_id, deleted_at) VALUES ('todo', 1, '2026-01-02 00:00:00')",
            [],
        );
        assert!(dup.is_err(), "(entity_type, entity_id) 应为主键");

        for key in [
            "webdav_remote_etag",
            "webdav_synced_settings_at",
            "webdav_last_modified",
        ] {
            let value: String = conn
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                    r.get(0)
                })
                .unwrap_or_else(|_| panic!("{key} 应存在"));
            assert_eq!(value, "");
        }
    }

    /// v28：todos / subtasks 的每一次增删改都让 local_seq + 1，未命中行的 UPDATE 不计数。
    #[test]
    fn v28_triggers_bump_local_seq_on_every_write() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");
        let base = meta(&conn, "local_seq");

        conn.execute("INSERT INTO todos (id, title) VALUES (1, 'a')", [])
            .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 1);
        conn.execute("UPDATE todos SET title = 'b' WHERE id = 1", [])
            .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 2);
        conn.execute("UPDATE todos SET title = 'c' WHERE id = 999", [])
            .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 2, "未命中行不计数");

        conn.execute(
            "INSERT INTO subtasks (id, parent_id, title) VALUES (11, 1, 's')",
            [],
        )
        .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 3);
        conn.execute("UPDATE subtasks SET completed = 1 WHERE id = 11", [])
            .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 4);
        conn.execute("DELETE FROM subtasks WHERE id = 11", [])
            .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 5);
        conn.execute("DELETE FROM todos WHERE id = 1", []).unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 6);
    }

    /// v28：升级时把存量时间规范为 K1 格式，不刷新 updated_at，也不计为本地变更。
    #[test]
    fn v28_normalizes_stored_datetimes_without_touching_updated_at() {
        let conn = fresh_conn();
        run_migrations_to(&conn, 27).expect("迁移到 v27 失败");
        assert_eq!(max_version(&conn), 27);

        conn.execute(
            "INSERT INTO todos (id, title, notify_at, start_time, end_time, created_at, updated_at)
             VALUES (1, 'a', '2026-05-01T09:30', '2026-05-01T08:00:00', '2026-05-02T18:00:00.000',
                     '2026-04-01 10:00:00', '2026-04-02 11:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO todos (id, title, notify_at, start_time, end_time)
             VALUES (2, 'b', '2026-05-01 09:30:00', 'not a time', NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO subtasks (id, parent_id, title, created_at, updated_at)
             VALUES (11, 1, 's', '2026-04-01T10:00', '2026-04-02 11:00:00')",
            [],
        )
        .unwrap();

        run_migrations(&conn).expect("迁移到 v28 失败");

        let row: (String, String, String, String) = conn
            .query_row(
                "SELECT notify_at, start_time, end_time, updated_at FROM todos WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(row.0, "2026-05-01 09:30:00");
        assert_eq!(row.1, "2026-05-01 08:00:00");
        assert_eq!(row.2, "2026-05-02 18:00:00");
        assert_eq!(row.3, "2026-04-02 11:00:00", "updated_at 不应被刷新");

        let (notify2, start2, end2): (String, String, Option<String>) = conn
            .query_row(
                "SELECT notify_at, start_time, end_time FROM todos WHERE id = 2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(notify2, "2026-05-01 09:30:00");
        assert_eq!(start2, "not a time", "无法识别的值原样保留");
        assert_eq!(end2, None);

        let sub_created: String = conn
            .query_row("SELECT created_at FROM subtasks WHERE id = 11", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(sub_created, "2026-04-01 10:00:00");

        // 规范化发生在建触发器之前：local_seq 仍是种子值
        assert_eq!(meta(&conn, "local_seq"), 1);
        assert_eq!(meta(&conn, "synced_seq"), 0);
    }

    fn insert_fence(conn: &Connection, id: i64, folder: &str) {
        conn.execute(
            "INSERT INTO fences (id, title, folder_name, x, y, width, height, created_at, updated_at)
             VALUES (?1, '收纳箱', ?2, 10, 20, 368, 334, datetime('now', 'localtime'), datetime('now', 'localtime'))",
            rusqlite::params![id, folder],
        )
        .unwrap();
    }

    /// v29：fences / fence_items / fence_layouts 三张表，列默认值与契约（spec/backend/desktop-fences.md）一致。
    #[test]
    fn v29_creates_fence_tables_with_contract_defaults() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");
        assert!(table_exists(&conn, "fences"));
        assert!(table_exists(&conn, "fence_items"));
        assert!(table_exists(&conn, "fence_layouts"));

        insert_fence(&conn, 1, "收纳箱");
        let row: (i64, i64, String, f64, i64, i64) = conn
            .query_row(
                "SELECT collapsed, locked, bg_color, bg_alpha, icon_size, sort_order FROM fences WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(row, (0, 0, "#000000".to_string(), 0.45, 48, 0));

        let dup = conn.execute(
            "INSERT INTO fences (title, folder_name, x, y, width, height, created_at, updated_at)
             VALUES ('另一个', '收纳箱', 0, 0, 1, 1, '', '')",
            [],
        );
        assert!(dup.is_err(), "folder_name 唯一");

        conn.execute(
            "INSERT INTO fence_items (fence_id, file_name, original_path) VALUES (1, 'a.lnk', 'C:\\Users\\x\\Desktop\\a.lnk')",
            [],
        )
        .unwrap();
        let dup_item = conn.execute(
            "INSERT INTO fence_items (fence_id, file_name) VALUES (1, 'a.lnk')",
            [],
        );
        assert!(dup_item.is_err(), "(fence_id, file_name) 唯一");
        let orphan = conn.execute(
            "INSERT INTO fence_items (fence_id, file_name) VALUES (999, 'b.lnk')",
            [],
        );
        assert!(orphan.is_err(), "fence_id 必须指向已有收纳箱");

        let notice: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'fence_onedrive_notice_shown'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(notice, "false");
        assert!(
            !crate::db::settings_kv::is_synced_setting("fence_onedrive_notice_shown"),
            "OneDrive 提示标记是设备本地状态，不参与同步"
        );
    }

    /// v29：删除收纳箱级联删除它的 fence_items 与 fence_layouts（启动路径 `migrate` 之后外键是开着的）。
    #[test]
    fn v29_deleting_a_fence_cascades_to_its_items_and_layouts() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).expect("迁移失败");
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1, "迁移完成后外键必须是开着的，级联删除才生效");
        insert_fence(&conn, 1, "a");
        insert_fence(&conn, 2, "b");
        conn.execute_batch(
            "INSERT INTO fence_items (fence_id, file_name) VALUES (1, 'x.lnk');
             INSERT INTO fence_items (fence_id, file_name) VALUES (1, 'y.lnk');
             INSERT INTO fence_items (fence_id, file_name) VALUES (2, 'x.lnk');
             INSERT INTO fence_layouts (fence_id, screen_config_id, x, y, width, height, updated_at)
                 VALUES (1, '1_1920x1080@100', 0, 0, 368, 334, '');
             INSERT INTO fence_layouts (fence_id, screen_config_id, x, y, width, height, updated_at)
                 VALUES (1, '2_3840x2160@150_2560x1600@125', 0, 0, 552, 504, '');
             INSERT INTO fence_layouts (fence_id, screen_config_id, x, y, width, height, updated_at)
                 VALUES (2, '1_1920x1080@100', 10, 10, 368, 334, '');
             DELETE FROM fences WHERE id = 1;",
        )
        .unwrap();
        let ids = |sql: &str| -> Vec<i64> {
            conn.prepare(sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_>>()
                .unwrap()
        };
        assert_eq!(ids("SELECT fence_id FROM fence_items"), vec![2]);
        assert_eq!(ids("SELECT fence_id FROM fence_layouts"), vec![2]);
        let dup = conn.execute(
            "INSERT INTO fence_layouts (fence_id, screen_config_id, x, y, width, height, updated_at)
             VALUES (2, '1_1920x1080@100', 0, 0, 1, 1, '')",
            [],
        );
        assert!(dup.is_err(), "(fence_id, screen_config_id) 唯一");
    }

    /// v29：收纳箱是设备相关数据，不接同步的变更计数（写它们不能触发"有本地变更"去上传）。
    #[test]
    fn v29_fence_writes_do_not_count_as_sync_changes() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");
        let base = meta(&conn, "local_seq");

        insert_fence(&conn, 1, "a");
        conn.execute(
            "UPDATE fences SET title = 'b', collapsed = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fence_items (fence_id, file_name) VALUES (1, 'x.lnk')",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM fences WHERE id = 1", []).unwrap();

        assert_eq!(meta(&conn, "local_seq"), base);
        let tombstones: i64 = conn
            .query_row("SELECT COUNT(*) FROM tombstones", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tombstones, 0);
    }

    fn fence_hidden_flags(conn: &Connection) -> (i64, Vec<(String, i64)>) {
        let show_hidden: i64 = conn
            .query_row("SELECT show_hidden FROM fences WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let items = conn
            .prepare("SELECT file_name, hidden FROM fence_items WHERE fence_id = 1 ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        (show_hidden, items)
    }

    /// v30：旧库（v29）升级后已有收纳箱 / 项目全部可见、「显示隐藏的图标」关闭；新行同样默认 0。
    #[test]
    fn v30_adds_hidden_columns_defaulting_to_visible() {
        let conn = fresh_conn();
        run_migrations_to(&conn, 29).expect("迁移到 v29 失败");
        insert_fence(&conn, 1, "收纳箱");
        conn.execute(
            "INSERT INTO fence_items (fence_id, file_name, original_path, sort_order) VALUES (1, 'a.lnk', NULL, 0)",
            [],
        )
        .unwrap();

        migrate(&conn).expect("升级到 v30 失败");
        assert_eq!(max_version(&conn), LATEST_VERSION);
        assert_eq!(
            fence_hidden_flags(&conn),
            (0, vec![("a.lnk".to_string(), 0)]),
            "已有数据升级后全部可见、开关关闭"
        );

        // 旧版本的显式列写法照常可用，新列取默认值
        conn.execute(
            "INSERT INTO fence_items (fence_id, file_name, original_path, sort_order) VALUES (1, '.env', NULL, 1)",
            [],
        )
        .unwrap();
        assert_eq!(fence_hidden_flags(&conn).1[1], (".env".to_string(), 0));
    }

    /// v30：新增的两列和收纳箱表一样是设备本地数据，写它们不计入同步的变更计数。
    #[test]
    fn v30_hidden_flags_do_not_count_as_sync_changes() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");
        insert_fence(&conn, 1, "a");
        conn.execute(
            "INSERT INTO fence_items (fence_id, file_name) VALUES (1, 'x.lnk')",
            [],
        )
        .unwrap();
        let base = meta(&conn, "local_seq");

        conn.execute("UPDATE fence_items SET hidden = 1 WHERE fence_id = 1", [])
            .unwrap();
        conn.execute("UPDATE fences SET show_hidden = 1 WHERE id = 1", [])
            .unwrap();

        assert_eq!(
            fence_hidden_flags(&conn),
            (1, vec![("x.lnk".to_string(), 1)])
        );
        assert_eq!(meta(&conn, "local_seq"), base);
    }

    // ---- v31：多待办清单 ----

    type ListRow = (i64, String, i64, String, String);

    fn lists(conn: &Connection) -> Vec<ListRow> {
        conn.prepare(
            "SELECT id, name, sort_order, created_at, updated_at FROM todo_lists ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<Result<_>>()
        .unwrap()
    }

    /// (window_key, hidden, dark, view_mode, expand_all, calendar_filter)
    type PrefsRow = (String, i64, i64, String, i64, Option<String>);

    fn window_prefs(conn: &Connection) -> Vec<PrefsRow> {
        conn.prepare(
            "SELECT window_key, hidden, dark, view_mode, expand_all, calendar_filter
             FROM window_prefs ORDER BY window_key",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .collect::<Result<_>>()
        .unwrap()
    }

    /// (window_key, screen_config_id, x, y, width, height, is_fixed)
    type LayoutRow = (String, String, i64, i64, i64, i64, i64);

    fn window_layouts(conn: &Connection) -> Vec<LayoutRow> {
        conn.prepare(
            "SELECT window_key, screen_config_id, x, y, width, height, is_fixed
             FROM window_layouts ORDER BY window_key, screen_config_id",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .collect::<Result<_>>()
        .unwrap()
    }

    fn put_setting(conn: &Connection, key: &str, value: &str) {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value, updated_at)
             VALUES (?1, ?2, '2026-01-01 00:00:00')",
            [key, value],
        )
        .unwrap();
    }

    fn put_screen_config(conn: &Connection, id: &str, rect: (i32, i32, i32, i32), fixed: bool) {
        conn.execute(
            "INSERT INTO screen_configs
                 (config_id, display_name, window_x, window_y, window_width, window_height, is_fixed)
             VALUES (?1, 'x', ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![id, rect.0, rect.1, rect.2, rect.3, fixed as i32],
        )
        .unwrap();
    }

    fn layout(key: &str, screen: &str, rect: (i64, i64, i64, i64), fixed: i64) -> LayoutRow {
        (
            key.to_string(),
            screen.to_string(),
            rect.0,
            rect.1,
            rect.2,
            rect.3,
            fixed,
        )
    }

    fn setting_of(conn: &Connection, key: &str) -> Option<String> {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()
        .unwrap()
    }

    /// v31：默认清单（id 1、固定的早时间）；存量待办的归属是**未知**（NULL，契约 §12），不是默认清单；
    /// 基准 ETag 作废（升级后第一次同步无条件 GET）；迁移本身不算本地变更
    #[test]
    fn v31_creates_the_default_list_and_leaves_existing_todos_unknown() {
        let conn = fresh_conn();
        run_migrations_to(&conn, 30).expect("迁移到 v30 失败");
        conn.execute_batch(
            "INSERT INTO todos (id, title) VALUES (1, 'a'), (2, 'b');
             INSERT INTO subtasks (id, parent_id, title) VALUES (11, 1, 's');
             UPDATE settings SET value = '\"v7\"' WHERE key = 'webdav_remote_etag';",
        )
        .unwrap();
        let base = meta(&conn, "local_seq");

        migrate(&conn).expect("升级到 v31 失败");
        assert_eq!(max_version(&conn), LATEST_VERSION);
        assert_eq!(
            lists(&conn),
            vec![(
                1,
                "待办清单".to_string(),
                0,
                "2000-01-01 00:00:00".to_string(),
                "2000-01-01 00:00:00".to_string()
            )]
        );
        let assignments: Vec<(Option<i64>, Option<String>)> = conn
            .prepare("SELECT list_id, list_updated_at FROM todos ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(
            assignments,
            vec![(None, None), (None, None)],
            "存量待办的归属未知，归属的版本（契约 §13）也是 NULL"
        );
        assert_eq!(
            setting_of(&conn, "webdav_remote_etag").as_deref(),
            Some(""),
            "基准 ETag 作废：升级后第一次同步无条件 GET"
        );
        assert_eq!(
            meta(&conn, "local_seq"),
            base,
            "建默认清单 / 加列不算本地变更"
        );

        // 旧版本的显式列写法照常可用：它写的待办同样是未知
        conn.execute("INSERT INTO todos (id, title) VALUES (3, 'c')", [])
            .unwrap();
        let list_id: Option<i64> = conn
            .query_row("SELECT list_id FROM todos WHERE id = 3", [], |r| r.get(0))
            .unwrap();
        assert_eq!(list_id, None);
    }

    /// v31：清单参与同步（增删改都计 local_seq，改待办的 list_id 也是）；清单墓碑与 tombstones 一样不计数
    #[test]
    fn v31_list_writes_count_as_sync_changes_but_list_tombstones_do_not() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");
        conn.execute("INSERT INTO todos (id, title) VALUES (1, 'a')", [])
            .unwrap();
        let base = meta(&conn, "local_seq");

        conn.execute(
            "INSERT INTO todo_lists (id, name, sort_order, created_at, updated_at)
             VALUES (1731000000000123, '工作', 1, '2026-01-01 00:00:00', '2026-01-01 00:00:00')",
            [],
        )
        .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 1);
        conn.execute(
            "UPDATE todo_lists SET name = '生活' WHERE id = 1731000000000123",
            [],
        )
        .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 2);
        conn.execute(
            "UPDATE todos SET list_id = 1731000000000123 WHERE id = 1",
            [],
        )
        .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 3);
        conn.execute("DELETE FROM todo_lists WHERE id = 1731000000000123", [])
            .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 4);

        conn.execute(
            "INSERT INTO list_tombstones (entity_id, deleted_at) VALUES (1731000000000123, '2026-01-02 00:00:00')",
            [],
        )
        .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base + 4, "清单墓碑不计数");
        let dup = conn.execute(
            "INSERT INTO list_tombstones (entity_id, deleted_at) VALUES (1731000000000123, '2026-01-03 00:00:00')",
            [],
        );
        assert!(dup.is_err(), "entity_id 为主键");
    }

    /// v31：没开日历的升级——默认清单窗口继承主窗口的深色 / 视图 / 各屏幕组合的位置与锁定；日历窗口隐藏、没有布局
    #[test]
    fn v31_seeds_the_default_list_window_from_the_main_window() {
        let conn = fresh_conn();
        run_migrations_to(&conn, 30).expect("迁移到 v30 失败");
        put_setting(&conn, "text_theme", "light");
        put_setting(&conn, "view_mode", "quadrant");
        put_setting(&conn, "show_calendar", "false");
        put_screen_config(&conn, "1_1920x1080@100", (100, 50, 380, 600), false);
        put_screen_config(
            &conn,
            "2_3840x2160@150_1920x1080@100",
            (-1900, 20, 570, 900),
            true,
        );
        let base = meta(&conn, "local_seq");

        migrate(&conn).expect("升级到 v31 失败");
        assert_eq!(
            window_prefs(&conn),
            vec![
                ("calendar".to_string(), 1, 1, "list".to_string(), 0, None),
                ("list:1".to_string(), 0, 1, "quadrant".to_string(), 0, None),
            ],
            "text_theme = light 即深色主题；日历没开 → 隐藏"
        );
        assert_eq!(
            window_layouts(&conn),
            vec![
                layout("list:1", "1_1920x1080@100", (100, 50, 380, 600), 0),
                layout(
                    "list:1",
                    "2_3840x2160@150_1920x1080@100",
                    (-1900, 20, 570, 900),
                    1
                ),
            ]
        );
        assert_eq!(meta(&conn, "local_seq"), base, "窗口属性是设备本地数据");
    }

    /// v31：开着日历的升级——把加宽的主窗口按左 40%（取整）/ 右 60% 切开，日历继承同样的锁定与深色
    #[test]
    fn v31_splits_the_widened_main_window_when_the_calendar_was_open() {
        let conn = fresh_conn();
        run_migrations_to(&conn, 30).expect("迁移到 v30 失败");
        put_setting(&conn, "text_theme", "dark");
        put_setting(&conn, "view_mode", "list");
        put_setting(&conn, "show_calendar", "true");
        put_screen_config(&conn, "1_1920x1080@100", (100, 50, 1000, 600), true);
        put_screen_config(&conn, "2_a", (-1920, 0, 905, 700), false);
        put_screen_config(&conn, "1_broken", (0, 0, 0, 0), true);

        migrate(&conn).expect("升级到 v31 失败");
        assert_eq!(
            window_prefs(&conn),
            vec![
                ("calendar".to_string(), 0, 0, "list".to_string(), 0, None),
                ("list:1".to_string(), 0, 0, "list".to_string(), 0, None),
            ]
        );
        assert_eq!(
            window_layouts(&conn),
            vec![
                layout("calendar", "1_1920x1080@100", (500, 50, 600, 600), 1),
                // 905 × 0.4 = 362
                layout("calendar", "2_a", (-1558, 0, 543, 700), 0),
                layout("list:1", "1_1920x1080@100", (100, 50, 400, 600), 1),
                // 尺寸不合法的记录不切，原样留给默认清单（只继承锁定）
                layout("list:1", "1_broken", (0, 0, 0, 0), 1),
                layout("list:1", "2_a", (-1920, 0, 362, 700), 0),
            ]
        );
    }

    /// v31 可以重跑：版本号被回退、表和列还在的库（e2e 用最新库逆向造旧库）不报"列已存在"，已有数据与窗口属性不被种子覆盖
    #[test]
    fn v31_reruns_cleanly_on_a_database_that_already_has_its_tables() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).expect("迁移失败");
        conn.execute_batch(
            "UPDATE todo_lists SET name = '收件箱' WHERE id = 1;
             UPDATE window_prefs SET dark = 1 WHERE window_key = 'list:1';
             DELETE FROM migrations WHERE version >= 31;",
        )
        .unwrap();
        assert_eq!(max_version(&conn), 30);

        migrate(&conn).expect("重跑 v31 不应失败");
        assert_eq!(max_version(&conn), LATEST_VERSION);
        let rows = lists(&conn);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "收件箱", "种子不覆盖已有的默认清单");
        assert_eq!(window_prefs(&conn)[1].2, 1, "种子不覆盖已有的窗口属性");
        let triggers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'trg_todo_lists_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 3);
    }

    /// v31：全新安装（没有屏幕配置、默认设置）也有两个窗口的属性记录
    #[test]
    fn v31_fresh_install_seeds_default_window_prefs() {
        let conn = fresh_conn();
        run_migrations(&conn).expect("迁移失败");
        assert_eq!(
            window_prefs(&conn),
            vec![
                ("calendar".to_string(), 1, 0, "list".to_string(), 0, None),
                ("list:1".to_string(), 0, 0, "list".to_string(), 0, None),
            ]
        );
        assert!(window_layouts(&conn).is_empty());
        assert_eq!(lists(&conn).len(), 1);
    }

    /// v31：窗口属性 / 布局是设备本地数据（不计 local_seq）；布局随窗口记录级联删除，(窗口, 屏幕组合) 唯一
    #[test]
    fn v31_window_tables_are_device_local_and_layouts_cascade() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).expect("迁移失败");
        let base = meta(&conn, "local_seq");

        conn.execute_batch(
            "INSERT INTO window_prefs (window_key, updated_at) VALUES ('list:7', '');
             UPDATE window_prefs SET dark = 1, view_mode = 'quadrant' WHERE window_key = 'list:1';
             INSERT INTO window_layouts (window_key, screen_config_id, x, y, width, height, updated_at)
                 VALUES ('list:7', '1_1920x1080@100', 0, 0, 380, 600, '');
             INSERT INTO window_layouts (window_key, screen_config_id, x, y, width, height, updated_at)
                 VALUES ('list:1', '1_1920x1080@100', 0, 0, 380, 600, '');",
        )
        .unwrap();
        assert_eq!(meta(&conn, "local_seq"), base);
        let dup = conn.execute(
            "INSERT INTO window_layouts (window_key, screen_config_id, x, y, width, height, updated_at)
             VALUES ('list:7', '1_1920x1080@100', 1, 1, 1, 1, '')",
            [],
        );
        assert!(dup.is_err(), "(window_key, screen_config_id) 唯一");
        let orphan = conn.execute(
            "INSERT INTO window_layouts (window_key, screen_config_id, x, y, width, height, updated_at)
             VALUES ('list:999', '1_1920x1080@100', 1, 1, 1, 1, '')",
            [],
        );
        assert!(orphan.is_err(), "布局必须属于已有的窗口记录");

        conn.execute("DELETE FROM window_prefs WHERE window_key = 'list:7'", [])
            .unwrap();
        let keys: Vec<String> = conn
            .prepare("SELECT window_key FROM window_layouts")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(keys, vec!["list:1".to_string()]);
        assert_eq!(meta(&conn, "local_seq"), base);
    }

    // ---- v32：排序与提醒各自的版本 ----

    /// 全部待办与子任务的 (排序版本, 提醒版本)，子任务没有提醒
    fn group_versions(conn: &Connection) -> Vec<(Option<String>, Option<String>)> {
        conn.prepare(
            "SELECT sort_updated_at, remind_updated_at FROM todos
             UNION ALL SELECT sort_updated_at, NULL FROM subtasks",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap()
    }

    /// v32：存量记录没有版本（不回填成 `updated_at`，那会把旧的排序 / 提醒说得比实际新），`updated_at` 不变；
    /// 基准 ETag 作废（升级后第一次同步无条件 GET）；迁移不算本地变更
    #[test]
    fn v32_leaves_existing_records_without_group_versions() {
        let conn = fresh_conn();
        run_migrations_to(&conn, 31).expect("迁移到 v31 失败");
        conn.execute_batch(
            "INSERT INTO todos (id, title, sort_order, updated_at) VALUES (1, 'a', 3, '2026-05-01 10:00:00');
             INSERT INTO subtasks (id, parent_id, title) VALUES (11, 1, 's');
             UPDATE settings SET value = '\"v7\"' WHERE key = 'webdav_remote_etag';",
        )
        .unwrap();
        let base = meta(&conn, "local_seq");

        migrate(&conn).expect("升级到 v32 失败");
        assert_eq!(max_version(&conn), LATEST_VERSION);
        assert_eq!(group_versions(&conn), vec![(None, None), (None, None)]);
        let row: (i64, String) = conn
            .query_row("SELECT sort_order, updated_at FROM todos", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(row, (3, "2026-05-01 10:00:00".to_string()));
        assert_eq!(setting_of(&conn, "webdav_remote_etag").as_deref(), Some(""));
        assert_eq!(meta(&conn, "local_seq"), base);

        // 旧版本打开新库：它按自己的显式列新建、修改，新列保持没有版本
        conn.execute_batch(
            "INSERT INTO todos (id, title) VALUES (2, 'b');
             UPDATE todos SET sort_order = 9, updated_at = '2026-05-02 10:00:00' WHERE id = 1;",
        )
        .unwrap();
        assert_eq!(group_versions(&conn), vec![(None, None); 3]);
    }

    /// v32 可以重跑（同 v31）：列已经在的库不报错，已有的版本不被清掉
    #[test]
    fn v32_reruns_cleanly_on_a_database_that_already_has_its_columns() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).expect("迁移失败");
        conn.execute_batch(
            "INSERT INTO todos (id, title, sort_updated_at, remind_updated_at)
                 VALUES (1, 'a', '2026-05-01 10:00:00', '2026-05-02 10:00:00');
             DELETE FROM migrations WHERE version = 32;",
        )
        .unwrap();
        assert_eq!(max_version(&conn), 31);

        migrate(&conn).expect("重跑 v32 不应失败");
        assert_eq!(max_version(&conn), 32);
        assert_eq!(
            group_versions(&conn),
            vec![(
                Some("2026-05-01 10:00:00".to_string()),
                Some("2026-05-02 10:00:00".to_string())
            )]
        );
    }
}
