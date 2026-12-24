# 数据契约与跨版本兼容（core ↔ cloud ↔ 已安装的旧版本）

> 2026-10-16（任务 `10-16-gpui-release-pipeline`）起，旧 Tauri 版（`pc/`）已删除，`pc-gpui/crates/core`（`mini-todo-core`）是 PC 端
> 数据逻辑的唯一实现。原来的"`pc/` 与 `pc-gpui/` 双改规则"（本文件的前身 `core-parity.md`）随之失效；仍然有效的是**数据契约**：
> 同一份数据还有别的读写方，改数据结构时必须把它们一起考虑进去。

---

## 1. Scope / Trigger

- 新增 / 修改数据库迁移、settings 键、`todos` / `subtasks` / `todo_lists` 字段、同步文档字段（含顶层键）、导出格式字段。
- 改合并 / 时间 / 墓碑 / WebDAV 请求规则（`crates/core/src/sync/`、`db/sync_store.rs`、`db/time.rs`、`services/webdav.rs`）。
- 改图片文件名规则（`db::paths::is_safe_image_name`）、数据目录或收纳根目录。

---

## 2. 同一份数据的读写方

| 读写方 | 接触的数据 | 说明 |
|---|---|---|
| PC：`pc-gpui/crates/core` | 本地 SQLite、`sync-data.json.gz`、导出文件 | 唯一维护中的 PC 实现 |
| cloud：`cloud/` | `sync-data.json.gz`（经 WebDAV）、REST 写入 | 独立 crate；合并规则见 `cloud/src/sync/merge.rs`，写入字段契约见 `cloud/src/model.rs`（清单字段 `LIST_FIELDS`）；清单与清单墓碑 cloud 也是写入方（`/lists` 增删改、删除时把待办移到默认清单） |
| 已安装的旧版本 PC | 本地 SQLite（同一数据目录）、`sync-data.json.gz` | 其它设备上可能还在跑旧 Tauri 版（≤ 2.5.0，Windows 与 macOS 都有）或更早的 3.x；同一台机器上 Windows 安装包原地升级旧版、共用 `%LOCALAPPDATA%\mini-todo`，mac 包拖进「应用程序」替换 2.5.0 mac 版、共用 `~/Library/Application Support/mini-todo`（§2.1），用户也可能装回旧版 |

旧 Tauri 版与当前 core 的 `db/`、`services/{webdav,secret,fence_fs}` 同源（core 由它复制而来），所以现有数据完全互通；
新改动之后旧版本不会跟着变，下表的"后果"列主要就是针对它们。

### 2.1 macOS：与 2.5.0 mac 版共用的身份与数据

3.0.2-pre 起重新提供 mac 包（GPUI 版），与 2.5.0 mac 版（Tauri，`mini-todo_2.5.0_universal.dmg`）是**同一个应用**：

| 项 | 事实 | 后果 / 注意 |
|---|---|---|
| 应用身份 | 同一个 bundle id `com.tauri-app.mini-todo`、同名 `mini-todo.app` / 可执行文件 `mini-todo`（`scripts/macos/bundle.sh`） | 拖进「应用程序」直接替换旧版；通知授权与显示设置挂在同一个 bundle id 上（2.5.0 用已弃用的 `NSUserNotificationCenter`，新版用 `UNUserNotificationCenter`，升级后第一次提醒是否还会请求授权未经验证）；LaunchServices 认为是同一个应用 |
| 数据目录 | 同一个 `~/Library/Application Support/mini-todo/`（core `db/paths.rs` 与 2.5.0 都是 `dirs::data_local_dir()/mini-todo`，`dirs` 5） | 升级即沿用全部数据；首次打开时执行 v29 及之后的迁移（2.5.0 是 v28）。v29 / v30 的收纳箱表在 3.0.2-pre 的 mac 版上建了但不用，之后的版本 mac 也有收纳箱、开始读写它们（见下一行）。装回 2.5.0 时它打开新版本的库只记警告、照常运行（规则同 §3 第一行；清单见 §3.1，排序与提醒的版本见 §3.3） |
| 桌面收纳箱（3.0.3-pre 起 mac 也有） | 收纳根目录 `~/MiniTodo收纳箱/<名称>/`（不在数据目录里，2.5.0 没有这个名字，不是"沿用"的名字）；`fences` / `fence_items` / `fence_layouts` 与 `fence_onedrive_notice_shown` 同 Windows，是设备本地数据、不导出不同步；几何同清单 / 日历窗口的物理像素口径（全局点 × 统一系数），屏幕组合 ID 同 `screen_configs` | 装回 3.0.2-pre（mac 上不恢复收纳箱、菜单栏图标没有入口）或 2.5.0（不认这些表）时收纳箱不显示，文件都还在 `~/MiniTodo收纳箱/` 里、可在访达里找回；再升级回来照常恢复。混用缩放下统一系数随显示器组合变化，没有当前组合记录时"最近一次位置"会按新系数解释（被夹回工作区，与清单窗口同性质） |
| 日志 | 同一个 `~/Library/Logs/com.tauri-app.mini-todo/mini-todo.log`（2.5.0 tauri-plugin-log `LogDir`） | 与 Windows / Linux 的 `<data_local_dir>/com.tauri-app.mini-todo/logs/` 口径不同（mac 没有 `logs` 子目录、不在数据目录旁边），`services/logging.rs` 按平台分支；开发隔离时三个平台都是 `<MINI_TODO_DATA_DIR>/logs` |
| 单实例 | 同一个 Unix socket `/tmp/com_tauri_app_mini_todo_si.sock`、同一消息格式（`<cwd>\0\0<args 以 \0 连接>`） | 新旧两版互相识别，不会同时打开同一个库；只删自己绑定的那个 socket 文件（按文件身份判断），不会误删另一个实例新建的 |
| 开机自启 | 同一个 LaunchAgent `~/Library/LaunchAgents/mini-todo.plist`（`Label = mini-todo`、`[<可执行文件绝对路径>, --autostart]`） | 旧 plist 在覆盖安装后照样拉起新版（路径不变）；已开启时每次启动刷新路径，从 App Translocation 临时位置运行时不刷新 |
| WebDAV 密码 | 两版都明文存在 settings（core `services/secret.rs` 非 Windows 分支与 2.5.0 逐字相同） | 互通。以后改成钥匙串时要考虑降级：2.5.0 会把钥匙串标记当成明文密码 |
| 屏幕组合 ID | 单屏按各屏自己的缩放算 `1_{W}x{H}@{scale%}`（W / H = 点尺寸 × 该屏 `backingScaleFactor`），与 2.5.0（tao `availableMonitors()`）逐字一致；多屏附加空间相对位置与主屏标记（`platform/mac_geometry.rs` 的 `screen_monitors`），旧无序多屏记录在布局落于当前屏幕内时自动迁移认领 | 2.5.0 记下的单屏 `screen_configs` 记录按 ID 照常匹配；多屏旧记录自动迁移到新 ID |
| 窗口几何（物理像素） | 全局点坐标（主屏左上原点）× **统一系数**（所有屏 `backingScaleFactor` 的最大值）；2.5.0 是"点 × 窗口 / 显示器各自所在屏的缩放" | 所有屏缩放相同（单屏、多块 Retina、多块 1x）时逐像素一致，2.5.0 记下的主窗口位置（迁移 v31 复制给默认清单窗口）照常恢复；混用缩放（Retina 笔记本 + 1x 外接屏）时口径不同，2.5.0 记下的位置可能恢复到别处或回退为居中。只影响设备本地、不同步的 `screen_configs` / `window_layouts`，最多丢一次位置。3.1 起窗口几何写 `window_layouts`，`screen_configs` 只在默认清单窗口保存时顺带更新——装回旧版时它读到的是默认清单窗口最近一次的几何 |
| 界面状态 | 2.5.0 的"展开全部子任务"存在 WKWebView 的 `localStorage`，3.0.x 存在数据目录的 `ui-state.json`（`subtaskExpandAll`）；3.1 起按窗口存在 `window_prefs.expand_all`，首次启动把 `ui-state.json` 的值迁给默认清单窗口后删掉这个键 | 2.5.0 的 `localStorage` 不迁移，升级后这个开关回到默认；装回 3.0.x 再改展开全部，它重新写这个键，升级回来按它最后的值再迁一次 |

改上表任何一项（尤其 bundle id、`.app` 名、socket 路径与格式、plist 名与参数、日志位置、物理像素口径）都会破坏与 2.5.0 的衔接，
按"兼容名字不要改"处理（`CLAUDE.md`「兼容旧版沿用的名字」的 macOS 表）。

---

## 3. 规则

| 改动 | 规则 | 不遵守的后果 |
|---|---|---|
| 数据库迁移 | 只追加新版本号（`db/migrations.rs` 的迁移表 + `LATEST_VERSION`），不改已发布的迁移；新结构对旧程序无害（加表 / 加有默认值的列，不删不改旧程序会读写的列） | 迁移器只跑"高于当前版本"的迁移、没有降级：旧程序打开新库只记一条警告、按现状继续运行（`db/connection.rs`），在它不认识的结构上读写 |
| settings 键 | `AppSettings`（`#[serde(default)]`）、`data::read_app_settings` / `write_app_settings`；需要跨设备同步的再加进 `db::settings_kv::SYNCED_SETTING_KEYS`；设备本地键按 `backend/sync-protocol.md` §3.6 登记 | 不认识新键的一方上传设置块时丢掉它，其它设备随后按 `settingsUpdatedAt` LWW 把它恢复成默认值 |
| `todos` / `subtasks` 字段 | `db/models.rs`（`#[serde(default)]`）、`sync_store` 行读写、`data.rs` 导入导出一起改；cloud `src/model.rs` 的 `TODO_FIELDS` / `SUBTASK_FIELDS` 同步加（`listId` 已加） | PC 用强类型模型反序列化，旧版本合并 / 上传时丢掉新字段；cloud 拒绝含新字段的写入（400） |
| 旧版本不认识的新记录字段 | 旧版本按自己的本地版本重新序列化**全部**记录、丢掉新字段（平局保留它自己的版本）。所以这类字段的"缺失"要当作**未知**而不是默认值：合并时未知不覆盖已知、远端已知时采纳，存储上要能表达未知（`listId` → `todos.list_id` 可空）；需要跨版本收敛的再给它自己的版本（`listUpdatedAt`，字段级 LWW；排序与提醒见 §3.3） | 缺失当默认值：先跑旧版本、后升级的设备永远学不到真实值，之后一上传又把文档里的值全改成默认值，各端分叉 |
| 新建同步记录（待办 / 子任务 / 清单）的 id | 一律 `ids::new_id`（毫秒 × 1000 + 随机），普通 INSERT + `ids::insert_with_fresh_id`（撞主键换 id 重试）；一个事务里连续新建多条用 `ids::batch_id_generator`；与 cloud 同一算法（共享 `mini_todo_protocol::ids`）。**不要**用 SQLite 自增 / `last_insert_rowid` 当新记录的 id。消费方按 i64 处理（≤ 2^53 − 1，**放不进** 32 位整数） | 两台设备在两次同步之间各建一条、拿到同一个 id：记录级 LWW 把它们当成同一条的两个版本，较旧的一条静默丢失（§3.2） |
| 同步文档新顶层键 | 显式声明成 `SyncData` 字段（`#[serde(default)]`，**不**放进 `extra`），每次上传都写出；旧版本经自己的 `extra` 原样带回；需要删除语义的新实体用独立墓碑键（`listTombstones`），不进共用 `tombstones` | 放进 `tombstones`：旧版本 `parse_tombstone` 丢弃未知 `entityType`、按本地表重建，旧设备同步一次就抹掉墓碑，被删的实体随后复活 |
| 同步 / 合并 / 时间 / 墓碑规则 | core 与 cloud 两处一致（`backend/sync-protocol.md` 的每条规则对两边都成立） | 两个写入方对同一文档得出不同结果，数据丢失或"复活" |
| 导出格式 | `data::EXPORT_VERSION`（现在 `4.1`，兼作同步文档的 `version`）与字段；导入继续兼容 3.0 / 4.0 / 4.1；旧版本不校验 version、忽略未知字段 | 旧备份导不进，或旧版本导不进新备份 |
| 图片 / 文件名 / 路径规则（`is_safe_image_name`、数据目录、收纳根目录） | core 与 cloud（`cloud/src/sync/images.rs`）一致；数据目录、日志目录、单实例 / 开机自启名字不改（见 `CLAUDE.md`「兼容旧版沿用的名字」） | 同步过来的图片裂图或被拒；升级后找不到数据、新旧版本同时运行 |

额外约定：

- 新增设备本地数据时，同时更新 `backend/sync-protocol.md` §3.6 与 `CLAUDE.md`「当前同步覆盖范围」。
- 改了上表任何一项，`CLAUDE.md`「维护检查清单」逐条走一遍。

### 3.1 多清单与旧版本（≤ 3.0.6 / 2.5.0）

任务 `11-09-multi-list-windows`（3.1，迁移 v31，契约见该任务的 `contract.md` §12 / §13）：

- **旧版本打开 v31 库**：只记警告照常运行。`todos.list_id` 可空、没有默认值，旧版本按显式列 INSERT 的待办是"未知"，新版本照常显示在
  默认清单、同步时学到真实归属；旧版本不认识清单表与窗口属性表，看不到清单
- **旧设备上传**会丢掉它重新序列化的**所有**待办的 `listId` / `listUpdatedAt`。新设备把缺失当作未知（最旧的归属）：它改过的待办内容取它的、
  **归属取各端看到的最新的**（字段级合并）；cloud 与还没同步过的设备先看到未知（显示在默认清单），新设备随后补传一次补回
  （`remote_assignments_stale`；两台新设备之间不会来回，旧设备只在自己有变更时才上传）。只有从没被新版本设备学到归属的待办（例如旧设备新建的）
  才一直显示在默认清单
- **降级到 3.0.x 再升级回来**：旧程序改记录时不碰 `list_id` / `list_updated_at`，留下陈旧的归属；升级后别处更新的归属（`listUpdatedAt` 更新）
  照样胜出，不会永久分叉（测试 `a_downgraded_device_learns_the_newer_list_after_upgrading`，`sync_store` 与 `sync/tests.rs` 各一个）
- **先跑旧版本、后升级的设备**：迁移后存量待办全是未知、`updatedAt` 与远端相同，迁移又清空了基准 ETag → 第一次同步无条件 GET，平局也采纳
  远端的 `listId`，学到真实归属且不触发上传（测试 `upgraded_old_device_learns_list_ids_without_uploading`）
- `todoLists` / `listTombstones` 经旧版本 `extra` 原样带回，清单不丢、已删清单不复活（测试 `old_devices_keep_list_keys_and_their_edits_keep_the_local_list`）；
  旧版本「用本地覆盖云端」也带回 `extra`，它上传的待办都没有 `listId`——其它设备把它当未知、沿用本地归属，**不会**全部落进默认清单。
  旧版本对**看不懂的远端**强制推送时 `extra` 为空、文档里没有清单信息：新设备不删本地清单，并因"远端缺本机清单"补传
- **旧版本 cloud**（不认识清单）：把 `todoLists` / `listTombstones` 当未知顶层键原样带回（信封），它写出的待办没有 `listId`（未知），
  已知归属的设备沿用本地值；它新建的待办在各端都是未知、显示在默认清单
- **≤ 2.4.x 的写入方**（没有 `extra`、没有 `tombstones`）上传一次就会抹掉 `todoLists` / `listTombstones` 与全部归属：**不支持**与多清单版本混用
- 同步键 `is_fixed` / `text_theme` / `view_mode` / `show_calendar` 保留在 `SYNCED_SETTING_KEYS`、旧设备照常读写，新版本只在迁移 v31 时读一次
  作为默认清单 / 日历窗口的初始值，之后不再读写；旧设备改它们不影响新设备的窗口，新设备改窗口也不影响旧设备
- 旧版本导入 4.1 备份：`ExportData` 不拒绝未知字段，`todoLists` 被忽略、待办的 `listId` 被丢弃（测试 `a_4_1_export_still_parses_with_the_4_0_shape`）

### 3.2 新建待办 / 子任务的 id 与旧版本（≤ 3.1.2 / 2.5.0）

3.1.2 之后（更新日志「未发布」段）core 新建待办（`todo::create`）、子任务（`todo::create_subtask`、`import_subtasks_from_paths`）不再用
SQLite 自增，改成与清单、cloud 相同的 `ids::new_id`（见 §3 表中"新建同步记录的 id"一行）：

- **修的是什么**：同步按 id 做记录级 LWW（`sync_store::merge_remote`）。以前两台设备在两次同步之间各建一条，自增出同一个 id（都是本机
  最大 id + 1），合并时被当成同一条记录的两个版本，`updatedAt` 较旧的那条连同内容静默消失；撞号的子任务同理，还可能挂到另一条待办下。
  手机版（`mobile/`，同一个 core）离线新建更多，更容易碰到。测试：`sync::tests::two_devices_creating_todos_offline_keep_both`
- **库结构不变、没有迁移**：`todos.id` / `subtasks.id` 仍是 `INTEGER PRIMARY KEY AUTOINCREMENT`，只是新建时显式写 id；显式写入的大 id 会把
  `sqlite_sequence` 推到最大值。旧版本打开这个库照常运行，它自增出的下一个 id = 最大 id + 1，不会与已有记录重叠（降级安装同理）
- **取值范围**：2026 年约 1.8e15，小于 2^53 − 1，旧 Tauri 版的 JS 前端按 double 解析也不丢精度；cloud Skill（Python）、手机版（Dart 的 64 位
  `int`）照常。不保证放得进 32 位：拿它当 Android 通知 id、`i32` 之类时要另行映射
- **旧版本收到大 id**：这不是新情况——cloud 从一开始就用 `new_id` 建待办 / 子任务，用过 cloud 的同步文档里早就有这种 id。旧版本合并时
  按原 id 落库，自增序列随之跳到见过的最大 id，之后每建一条 +1
  - **旧设备 vs 新版本 / cloud**：时间型 id 每毫秒前进 1000，旧设备每建一条才 +1，它的 id 停在"它见过的最大 id 所在的那一毫秒"附近；
    新设备要在恰好那一毫秒、恰好那个后缀上新建才会撞上，实际不会发生（与 cloud 的 `api/ids.rs` 注释是同一个论证）
  - **旧设备之间**：两台旧设备同步到同一个最大 id 后各自离线新建，都会拿到最大 id + 1，较旧的一条仍会丢——**已知限制**，与以前相同、
    不会变得更糟；把这两台都升级即可。没收到过大 id 的旧设备之间（只有小 id）同理
  - **新设备收到旧设备的 id**（小 id 或 最大 id + 1）：原样落库；新设备自己不会再生成这种 id，真撞上本机已有 id 时 `insert_with_fresh_id`
    换号重试，绝不覆盖
- **导入导出**：导入一直保留原 id，导出格式与 `EXPORT_VERSION` 不变（字段类型没变）
- **排序**：没有按 id 判断"谁更新"的地方；`id` 只作同值时的次序（`list_completed` 的 `updated_at DESC, id DESC`、子任务的 `sort_order, id`），
  时间型 id 大致按时间递增、比旧的小 id 大，次序含义不变
- 收纳箱（`fences` / `fence_items`）是设备本地数据、不同步，仍用自增，不受影响

### 3.3 排序与提醒的版本与旧版本（≤ 3.3.3 的 PC / ≤ 3.2.3 的手机 / 旧 cloud）

3.3.3 之后（迁移 v32）排序与提醒各有自己的版本，提醒到点、置顶、拖动排序、移动清单不再刷新整条记录的 `updatedAt`。规则、与旧版本一起同步时的
表现、已知限制都在 `backend/sync-protocol.md` §3.3.1，这里只记库与文件层面的事实：

- **迁移 v32**：`todos.sort_updated_at` / `todos.remind_updated_at`、`subtasks.sort_updated_at` 三个可空列，不回填（`NULL` = 没有版本，跟着
  `updated_at` 走），清空基准 ETag；不算本地变更，升级本身不触发上传（测试 `v32_leaves_existing_records_without_group_versions`、
  `the_first_sync_after_upgrading_learns_what_the_old_version_ignored`）
- **旧版本打开 v32 库**：只记警告照常运行；它按显式列读写，不碰这三列
- **降级后再升级回来**：旧程序改排序 / 提醒时三列还停在旧的版本上。这次修改同步过就没有影响；**还没同步就升级回来**的话，它可能输给远端原来的
  内容或别处期间的修改——已知限制，只影响降级期间改过、又没来得及同步的排序与提醒
- **章只在同步文档里**：`sortStamp` / `remindStamp` 由新版本上传时按当前字段现算；旧版 PC / 手机重新序列化时丢掉、旧 cloud 原样留着，两种都认得出来
- **导出格式不变**：备份里没有这些版本（`EXPORT_VERSION` 仍是 `4.1`，旧版本照常导入）；导入按"恢复备份"，三个版本都是导入时刻
  （测试 `importing_a_backup_wins_over_newer_groups`）

---

## 4. 自查命令

```bash
# 迁移版本：迁移表末项与 LATEST_VERSION 一致（单测也会断言）
grep -n "pub const LATEST_VERSION" pc-gpui/crates/core/src/db/migrations.rs
# cloud 允许的记录字段（与 core 的 Todo / SubTask 对照）
grep -n -A40 "^const TODO_FIELDS" cloud/src/model.rs
# 测试：core 的合并 / 迁移 / 导入导出 / WebDAV 互操作；cloud 的合并、mock_dav 场景、"云端写出的记录能被 PC 模型反序列化"（api/integration_tests.rs）
(cd pc-gpui && cargo test -p mini-todo-core --locked)
(cd cloud && cargo test --locked)
# 同步相关改动再跑 Linux e2e 的 S 组（Apache + nginx），见 verification.md §5
```

---

## 5. Wrong vs Correct

### Wrong — 只在 core 加字段

```rust
// pc-gpui/crates/core/src/db/models.rs
pub struct Todo { /* … */ pub estimate_minutes: Option<i64> }
// 忘了 cloud/src/model.rs 的 TODO_FIELDS：AI 经 cloud 写 estimateMinutes 一律 400；
// 也没给 #[serde(default)]：旧备份 / 旧设备上传的记录缺这个字段，反序列化失败被当成坏记录跳过
```

### Correct — 一个提交里走完整条链

```text
db/migrations.rs        (N, migration_vN) + LATEST_VERSION = N（ALTER TABLE todos ADD COLUMN … DEFAULT …）
db/models.rs            #[serde(default)] estimate_minutes
db/sync_store.rs        行读写；data.rs 导入导出
cloud/src/model.rs      TODO_FIELDS 加 ("estimateMinutes", 对应类型)
CLAUDE.md               「迁移版本」「维护检查清单」更新
```
