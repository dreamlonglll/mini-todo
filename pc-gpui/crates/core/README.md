# mini-todo-core

PC 端（`pc-gpui/`，GPUI 版，3.0 起是唯一的 PC 实现）的业务核心库：package `mini-todo-core`，lib `mini_todo_core`。
由旧 Tauri 版的 `src-tauri/src` 复制改写而来。旧版源码已在 3.0 删除，需要对照时从 git 历史取：
`git show 749405a:pc/src-tauri/src/<路径>`（`749405a` 是删除前的最后一个提交）。下文的"旧版 / 旧命令 / 旧前端"都指它。

- **不依赖 GPUI / Tauri / tokio**（`tokio` 只作为 `reqwest::blocking` 的内部实现间接出现）。
- 全部函数是**阻塞**的（数据库 / 文件 / 网络 / Shell）。app 层用 `cx.background_executor().spawn(...)`
  或独立线程调用，再把结果交回前台。`sync::run`、`holiday::fetch`、`sync::test_connection` 用的是
  `reqwest::blocking`，**不能**在 tokio runtime 上下文里调用。
- 错误类型沿用旧代码的 `String`（面向用户的中文提示），与旧版前端看到的文案一致。
- 数据完全兼容旧版：同一数据目录（`db::paths`）、同一迁移（v1~v29；v30 起为 GPUI 版新增：v30 只加带默认值的收纳箱列，v31 多待办清单——
  清单表、`todos.list_id` / `list_updated_at` 可空列、设备本地的窗口属性表，v32 排序与提醒各自的版本——三个可空列）、同一同步文档（sync-data.json.gz；3.1 起多两个顶层键
  `todoLists` / `listTombstones`，旧版本经 extra 原样带回）、同一导出格式（4.1，兼容导入 3.0 / 4.0）、同一 settings 键。

## 目录

```text
crates/core/
├── Cargo.toml                 # 依赖版本沿用旧版；feature test-util
├── README.md                  # 本文件
├── src/
│   ├── lib.rs
│   ├── db/                    # ← 原样复制（仅 Database::new_in_memory 的 cfg 改为 any(test, feature = "test-util")）
│   ├── services/
│   │   ├── mod.rs
│   │   ├── webdav.rs          # ← 原样复制
│   │   ├── secret.rs          # ← 原样复制（Windows DPAPI）
│   │   └── fence_fs/          # ← 原样复制（ops.rs 中 1 个测试的路径字面量改为按平台拼接）；mac.rs 为 macOS 后端（GPUI 版新增）
│   ├── todo.rs                # ← commands/todo.rs（+ 待办的清单归属：建到 / 移到清单）
│   ├── todo_form.rs           # 新增：编辑表单 → 写库请求（只提交改过的字段；PC 编辑窗口与手机编辑页共用）
│   ├── lists.rs               # 新增：待办清单 CRUD、名称校验、删除时待办移到默认清单、有效清单兜底
│   ├── window_prefs.rs        # 新增：清单 / 日历窗口的设备本地属性与按屏幕组合的布局
│   ├── ids.rs                 # 新增：新清单 id（毫秒 × 1000 + 随机，与 cloud api/ids.rs 同一算法）
│   ├── data.rs                # ← commands/data.rs
│   ├── sync/mod.rs            # ← commands/sync_cmd.rs（测试拆到 sync/tests.rs）
│   ├── settings.rs            # ← commands/settings_cmd.rs + window.rs 的设置 / screen_configs + fence.rs 的屏幕组合 ID
│   ├── holiday.rs             # ← commands/holiday.rs（async reqwest → blocking）
│   ├── reminder.rs            # ← services/notification.rs 的纯逻辑
│   ├── window_logic.rs        # ← commands/window.rs + lib.rs 的纯函数
│   ├── lunar.rs               # 新增：农历（tyme4rs），等价于旧前端 utils/lunar.ts
│   └── fence/
│       ├── mod.rs             # ← commands/fence.rs 中与窗口无关的部分
│       └── items.rs           # ← commands/fence_items.rs 中与窗口无关的部分
├── examples/
│   └── seed.rs                # 把导出格式 4.0 / 4.1 的 JSON 导入隔离数据目录（截图 / 冒烟测试用，见 pc-gpui/scripts/README.md）
└── tests/fixtures/
    ├── gen_lunar.cjs          # 用 lunar-javascript 生成农历对照数据
    └── lunar_fixture.json     # 2024-01-01 ~ 2027-12-31 逐日对照（提交）
```

## 构建与测试（在 `pc-gpui/` 下）

```bash
cargo fmt --all -- --check
cargo clippy -p mini-todo-core --all-targets -- -D warnings
cargo test -p mini-todo-core
# Windows 目标交叉检查（覆盖 cfg(windows) 的 COM / Shell / DPAPI / DirectWrite 代码）
cargo clippy -p mini-todo-core --all-targets --target x86_64-pc-windows-gnu -- -D warnings
# macOS：core 整体（bundled SQLite）只能在 Mac 上编译；收纳箱文件层的叶子模块 services/fence_fs/mac.rs 可在 Linux / Windows 上交叉检查
cargo clippy --manifest-path scripts/mac-check/Cargo.toml --target aarch64-apple-darwin -- -D warnings

# 重新生成农历对照数据（在仓库根目录执行；lunar-javascript 装在临时目录，版本与旧前端锁定的 1.7.7 相同）
mkdir -p /tmp/lunar-js && npm i --prefix /tmp/lunar-js lunar-javascript@1.7.7
NODE_PATH=/tmp/lunar-js/node_modules node pc-gpui/crates/core/tests/fixtures/gen_lunar.cjs
```

PowerShell 写法见 `tests/fixtures/gen_lunar.cjs` 文件头。

Windows 专属测试（`fence_fs` 的 shell / sta / 真实图标提取 / Windows 监听、`secret` 的 DPAPI 往返）只在 Windows 上编译运行；
macOS 专属测试（`fence_fs` 的真实 `renamex_np` 移动往返 / 撞名顺延 / 已锁定 / `UF_HIDDEN` 列举 / 真实图标提取 / iCloud 占位判定）
只在 macOS 上编译运行（CI `pc-gpui-e2e-macos.yml` 的 `checks` 作业）；
`fence_fs::location` 有 1 个测试只在 `--release` 下编译（与旧版相同）。

其它 crate 的测试要用内存库时打开 feature：`mini-todo-core = { path = "...", features = ["test-util"] }`，
然后 `Database::new_in_memory()`。

## 线程与调用约束（app 层必读）

| 约束 | 说明 |
|---|---|
| 阻塞函数放后台 | 数据库、文件、网络、Shell 调用都会阻塞；GPUI 前台只做状态更新 |
| 带 `owner_hwnd` 的收纳箱移动绝不在 UI 主线程调用 | `fence::delete`、`fence::items::{move_in, restore, move_to}`：Windows 上系统"需要管理员权限" / "文件正在使用"对话框以收纳箱窗口为父窗口，会同步给主线程发消息，主线程阻塞等待时死锁。HWND 在主线程取好（`isize`），移动派到后台。macOS 不用 `owner_hwnd`，但「文件与文件夹」隐私授权框、下载 iCloud 云端文件、跨卷复制同样会阻塞调用线程，也只能在后台调用 |
| 单同步互斥 | `sync::run` 同一时刻只允许一个（含强制拉取 / 推送），重入立即返回 `Err("同步正在进行中")` |
| 进程级静态量留在 core | 同步互斥 / 轮次计数、收纳箱 `FenceActivity`（删除中 / 移动中登记）、收纳箱临时几何 `SESSION_RECTS` 与屏幕组合检测起点、通知槽位池、通知窗口真实尺寸、托盘唤起代次 |
| 窗口状态留在 app | 固定 / 嵌入模式标志、Progman owner、`TOP_ON_WAKE` 缓存、`AutoHideState` 实例、收纳箱显示 / 隐藏、嵌入窗口登记；清单 / 日历窗口的属性与布局持久化在 core `window_prefs`（运行时状态仍在 app） |

## 旧事件 → 返回值

| 旧 Tauri 事件 / 调用 | 现在 |
|---|---|
| `sync-completed`（`SyncReport`，仅 `local_changed()`） | `sync::run` 返回 `SyncReport`；app 在 `report.local_changed()`（含清单）时通知各窗口刷新；`lists_changed()` 时重读清单、开 / 关清单窗口（同步删除的清单 core 已删掉窗口记录，app 只需关窗） |
| 同步后 `reload_runtime_prefs`（`sync_cmd.rs:605`） | app 在 `report.settings_applied` 时 `settings::runtime_prefs(db)` 并刷新自己的缓存 |
| 导入后 `reload_runtime_prefs`（`data.rs:245`）+ 前端 `data-imported` | `data::import_json` / `import_from_file` 成功后 app 刷新运行时偏好、重新加载待办与设置 |
| `save_settings` 里的 `reload_runtime_prefs` | `settings::save_window_settings` 后 app 刷新运行时偏好 |
| `fence-items-changed`（`emit_to("fence-{id}")`） | `fence::items::FenceRefresh`：`watch` 的回调、`move_in` / `move_to` 的返回值、`refresh(db, id)` |

## 公开 API

签名里的 `Result<_, String>` 省略为 `R<_>`。"旧命令"列是旧 Tauri 版里对应的 `#[tauri::command]`（历史对照，排查行为差异时用）。

### `db`（原样复制）

| 项 | 说明 |
|---|---|
| `Database::new() -> Result<Database, String>` | 打开 `paths::db_path()`；有待执行迁移时先 `VACUUM INTO` 备份；迁移 v1~v32 |
| `Database::open(path: &Path) -> Result<Database, String>` | 打开指定库（同上） |
| `Database::schema_version_at_open() -> i32` | （新增）本次打开时、迁移**之前**的库结构版本：`0` = 全新的库（文件刚建 / 空文件 / 内存库），`< 31` = 3.0.x 及更早留下的库，`31` = 3.1.0-pre；app 的更新日志弹窗据此区分"新装"与"从哪个版本升上来"（`services::changelog`） |
| `Database::with_connection(f)` / `with_transaction(f)` | 持锁执行；事务为 `BEGIN IMMEDIATE`，`Err` / panic 回滚 |
| `Database::new_in_memory()` | 测试用（`cfg(test)` 或 feature `test-util`） |
| `db::{Todo, SubTask, CreateTodoRequest, UpdateTodoRequest, CreateSubTaskRequest, UpdateSubTaskRequest, AppSettings, ExportData, WindowPosition, WindowSize, ScreenConfig, SaveScreenConfigRequest, Fence, FenceItem, UpdateFenceRequest, Tombstone, TodoList, ListTombstone}` | 模型（serde camelCase，与旧版 / cloud 一致）。`Todo.list_id: Option<i64>`（`None` = 归属未知，显示在默认清单，序列化时不写）与 `Todo.list_updated_at: Option<String>`（归属自己的版本，只给同步 / 导出用；归属未知时恒为 `None`）；`Todo.sort_updated_at` / `remind_updated_at`、`SubTask.sort_updated_at`（排序、提醒自己的版本，契约 `sync-protocol.md` §3.3.1；只给同步用、不序列化，`None` = 跟着 `updated_at` 走） |
| `db::{DEFAULT_WINDOW_BG_COLOR, DEFAULT_WINDOW_BG_ALPHA, DEFAULT_FENCE_BG_ALPHA}`、`DEFAULT_LIST_ID` / `DEFAULT_LIST_NAME` / `DEFAULT_LIST_CREATED_AT`（1 /「待办清单」/ `2000-01-01 00:00:00`）、`TODO_LIST_COLUMNS` / `todo_list_from_row` | 默认值 |
| `db::paths::{app_data_dir, db_path, images_dir, is_safe_image_name, dev_data_dir_override, DEV_DATA_DIR_ENV}` | 数据目录（debug 构建可用 `MINI_TODO_DATA_DIR` 隔离）；app 的日志目录 / 单实例 / 自启判断也看 `dev_data_dir_override()` |
| `db::time::{now_local, format_canonical, parse_local_datetime, parse_local_datetime_with, normalize_datetime, superseding, DefaultTime, CANONICAL_FORMAT, SQL_SET_UPDATED_AT, SQL_SET_LIST_UPDATED_AT, SQL_SET_SORT_UPDATED_AT}` | 统一时间格式 `YYYY-MM-DD HH:MM:SS`（界面解析 / 格式化也用它们，禁止手写） |
| `db::settings_kv`、`db::sync_store`、`db::backup`、`db::migrations::LATEST_VERSION` | 设置键值（只在值变化时刷新 `updated_at`）、同步存储（含清单合并 / 墓碑、待办归属的字段级合并 `ListAssignment`、排序与提醒按各自的版本合并 `sync_store/field_groups.rs`）、备份、迁移 |

### `todo`

| 函数 | 说明 | 旧命令 |
|---|---|---|
| `list(db) -> R<Vec<Todo>>` | 全部待办（含子任务）：未完成在前、手动排序、新建的在前 | `get_todos` |
| `get(db, id) -> R<Todo>` | 单条（含按 `sort_order, id` 排序的子任务）；不存在 `"待办不存在"` | `get_todo` |
| `change_seq(db) -> R<i64>` | 本地变更计数（触发器维护，含清单），app 的 5s 轮询（`block_windows`），变了才 `list` | `get_change_seq` |
| `create(db, &CreateTodoRequest) -> R<Todo>` | 时间规范化（仅日期：提醒 09:00 / 开始 00:00 / 截止 23:59），排在未完成最后；`list_id` 缺省写默认清单 1（新建总是已知，`list_updated_at` = 现在），指定的清单不存在报 `清单不存在`；id 由 `ids::new_id` 生成（不用 SQLite 自增，撞主键换 id 重试，绝不覆盖已有记录） | `create_todo` |
| `update(db, id, &UpdateTodoRequest) -> R<Todo>` | 只改给出字段；`clear_*` 清空；改提醒重置 `notified`；只改提前量（与库里不同、不是重复提醒）且新的触发时刻还没到时也重置（与 cloud `PATCH /todos/:id` 同一规则）；`clear_repeat` 时没给 `notify_before` 才归零；版本按**实际变化**刷新（契约 `sync-protocol.md` §3.3.1）：排序、提醒、清单真的变了才刷新各自的版本，此外还有变化时 `updated_at` 严格递增，给出的值都与库里相同时什么都不写；`list_id: Some` 移到另一个清单（必须存在），`None` 不动归属（未知保持未知——界面只有用户真的改了清单才传 `Some`） | `update_todo` |
| `move_to_list(db, id, list_id) -> R<Todo>` | 只改归属（行右键「移动到」）：只有 `list_updated_at` 严格递增，不动 `updated_at`；存储的已是该清单时不改；未知时显式移动总会写成已知；`sort_order` 不变 | （新增） |
| `delete(db, id) -> R<()>` | 连带子任务，写墓碑 | `delete_todo` |
| `reorder(db, &[i64]) -> R<()>` | 下标即 `sort_order`，只更新变化的行、只刷新它们的 `sort_updated_at`（不动 `updated_at`：否则本机还没同步的旧内容会盖掉别处刚改好的） | `reorder_todos` |
| `reorder_subtasks(db, &[i64]) -> R<()>` | 同上 | `reorder_subtasks` |
| `create_subtask(db, &CreateSubTaskRequest) -> R<SubTask>` | 排在最后；id 同 `create`（`ids::new_id`，撞主键换 id 重试） | `create_subtask` |
| `update_subtask(db, id, &UpdateSubTaskRequest) -> R<SubTask>` | 只改给出字段；版本规则同 `update` | `update_subtask` |
| `get_subtask(db, id) -> R<SubTask>` | | `get_subtask` |
| `delete_subtask(db, id) -> R<()>` | 写墓碑 | `delete_subtask` |
| `images_dir() -> R<PathBuf>` | 图片目录（创建后返回）；Markdown 里存 `minitodo-image://<文件名>` | `get_images_dir` |
| `save_image(bytes: &[u8], ext: &str) -> R<PathBuf>` | 粘贴 / 拖入图片：扩展名白名单 png/jpg/jpeg/webp/gif/bmp（大小写不敏感、可带点）、非空、≤20MB；文件名后端生成 `<毫秒>_<6位>.<ext>`；先写临时文件再改名；返回绝对路径 | `save_subtask_image` |
| `referenced_image_names(db) -> R<HashSet<String>>` | 所有待办描述与子任务内容引用的本机图片名（`minitodo-image://` 与父目录为 images 的旧 asset URL）；清理未引用图片与 WebDAV 同步下载图片共用这一口径 | |
| `cleanup_unused_images(db, min_age_secs) -> R<ImageCleanupReport>` | 删除 images 目录里没被引用、且早于宽限期的图片（设置 → 数据与同步「清理未引用图片」，宽限 3600 秒）；同步之后不会再下载回来（同步只下载被引用的） | |
| `import_subtasks_from_paths(db, parent_id, &[String]) -> R<Vec<SubTask>>` | .md/.txt 文件或文件夹（≤5 层、≤1000 个、单个 ≤10MB、不跟随符号链接目录）；UTF-8/BOM/UTF-16/GBK；任一失败整体取消；单事务插入，这一批的 id 取自 `ids::batch_id_generator`（严格递增、互不相同） | `import_subtasks_from_paths` |

### `todo_form`（新增，编辑表单 → 写库请求）

PC 编辑窗口与手机编辑页共用的保存规则。界面加载完就从表单里读出一份 `TodoForm` 作为「加载时的值」，保存时与当前表单比较，只提交用户真的
改过的字段：窗口开着时同步、提醒到点、别的窗口改了别的字段，不会被这里的旧值盖掉。

| 函数 | 说明 |
|---|---|
| `TodoForm` | 表单里的全部值（时间是规范格式，描述是存储形式）。「加载时的值」要从表单控件读，不要直接用记录里的值（表单装不下的内容填进去时就变了） |
| `changes(&loaded, &edited) -> Option<UpdateTodoRequest>` | 改过的字段；`None` = 没有要写的，界面不写库、直接关闭。提醒时间没改就不发（发了会复位 `notified`），刚开启重复时例外；没填的时间 / 关掉的重复走 `clear_*`；清单只在用户改了下拉时才发 |
| `create_request(&form) -> R<CreateTodoRequest>` | 新建请求（总是写具体的清单；标题空白 / 没有颜色时报错） |
| `as_created(&form) -> TodoForm` | 按 `form` 新建之后库里已经有的内容：`create` 不带重复设置，开了重复的接着按 `changes(&as_created(form), form)` 再更新一次；这次更新没成功时，它就是之后再保存用的「加载时的值」 |
| `empty_update() -> UpdateTodoRequest` | 什么都不改的更新请求（`UpdateTodoRequest { title: Some(..), ..empty_update() }`） |

### `lists`（新增，待办清单）

| 函数 | 说明 |
|---|---|
| `list(db) -> R<Vec<TodoList>>` | 全部清单，按 `(sortOrder, id)`；默认清单缺失时先补建 |
| `get(db, id) -> R<TodoList>` | 不存在报 `清单不存在`（`LIST_NOT_FOUND`） |
| `create(db, name) -> R<TodoList>` | 去首尾空白、1~50 字、不区分大小写不重名（`已有同名清单「<现有名称>」`）；排最后；id 由 `ids::insert_with_fresh_id` 生成 |
| `rename(db, id, name) -> R<TodoList>` | 默认清单也可；名称没变不写库；空名报 `清单名称不能为空`（界面"空名恢复原名"） |
| `delete(db, id) -> R<usize>` | 单事务：其下待办（含已完成）移到默认清单并刷新 `list_updated_at`（不动 `updated_at`）、写清单墓碑、删清单、删它的窗口记录并从日历筛选移出；返回移动的待办数。默认清单报 `默认清单不能删除`；归属未知的待办不动 |
| `todo_count(db, id) -> R<usize>` | 存储的 `list_id = id` 的待办数（含已完成，不含未知），删除确认框"N 项待办将移到「待办清单」"用 |
| `effective_list_id(Option<i64>, &[TodoList]) -> i64` | 读侧兜底：未知（`None`）或清单不存在 → 1。列表 / 四象限 / 已完成 / 日历筛选的归属都用它 |
| `normalize_name(&str) -> R<String>`、`names_conflict(a, b) -> bool`、`MAX_LIST_NAME_CHARS`、`LIST_NOT_FOUND` | 输入框预校验 / 常量 |

### `window_prefs`（新增，清单 / 日历窗口的设备本地属性；不同步、不导出、不接 `local_seq`）

| 项 | 说明 |
|---|---|
| `WindowKey::{List(i64), Calendar}`（`parse` / `as_key` / `list_id`、`Display`）、`CALENDAR_WINDOW_KEY` / `LIST_WINDOW_KEY_PREFIX` | key 字符串 `list:<id>` / `calendar` |
| `ViewMode::{List, Quadrant}`（`as_str` / `parse`） | 清单窗口视图 |
| `WindowPrefs { key, hidden, dark, view_mode, expand_all, calendar_filter: Option<Vec<i64>> }`、`WindowPrefs::new(key)` | 没有记录时的默认值：显示、浅色、列表、不展开、全部清单 |
| `get_prefs(db, key) -> R<Option<WindowPrefs>>` / `list_prefs(db)` | `None` = 本机没有窗口记录（同步来的新清单 → 自动开窗）；`list_prefs` 跳过看不懂的 key |
| `update_prefs(db, key, &UpdateWindowPrefs) -> R<Option<WindowPrefs>>` | 只改给出的字段，没有记录先按默认值补建；清单不存在 → `None`、不写 |
| `set_calendar_filter(db, Option<&[i64]>) -> R<Option<Vec<i64>>>` | `None` = 全部；去掉不存在的清单、去重升序；空 → 全部；返回实际保存值 |
| `WindowLayout { key, screen_config_id, x, y, width, height, is_fixed }`、`get_layout(db, key, screen_id)` / `layouts_for_screen(db, screen_id)` | 客户区物理像素 + 锁定，按屏幕组合 |
| `save_layout(db, &WindowLayout) -> R<bool>` / `save_layouts(db, &[WindowLayout]) -> R<usize>` | upsert（没有属性行时按默认值补建）；清单不存在的跳过；「重置位置」用批量版（一个事务） |
| `delete_window(db, key) -> R<()>` | 删属性 + 全部布局 |

迁移 v31 的种子：`list:1` 继承原主窗口（`text_theme` / `view_mode` / 各 `screen_configs`），`calendar` 隐藏 = `!show_calendar`，开着日历时
按左 40% / 右 60% 切开。"默认清单窗口启动时总是显示"由 app 忽略 `list:1` 的 `hidden`。

### `ids`（新增）

新建待办（`todo::create`）、子任务（`todo::create_subtask` / `import_subtasks_from_paths`）与清单（`lists::create`）的 id 都由这里生成，
**不用 SQLite 自增**：同步按 id 做记录级 LWW，两台设备在两次同步之间各建一条、自增出同一个 id 时，较旧的一条会被静默覆盖。

`compose_id(unix_millis, suffix) -> Option<i64>`、`new_id() -> i64`（毫秒 × 1000 + 随机 0..=999，越界退回 `[FALLBACK_MIN_ID, MAX_SAFE_ID]` 内的随机值；
随机数用标准库 `RandomState`）、`insert_with_fresh_id(..)`（撞主键换 id 重试，最多 `MAX_ID_ATTEMPTS = 8` 次）、`is_primary_key_conflict(&rusqlite::Error)`、
`batch_id_generator() -> impl FnMut() -> i64`（一个事务里连续新建多条用：每次取 `new_id`，不大于上一个时取上一个 + 1，这一批严格递增、
互不相同）；`new_id` 与常量 `MAX_SAFE_ID = 2^53 − 1`、`FALLBACK_MIN_ID = 1e15` 来自共享协议 crate `mini_todo_protocol::ids`，与 cloud `api/ids.rs` 是同一份。

### `data`

| 项 | 说明 | 旧命令 |
|---|---|---|
| `EXPORT_VERSION = "4.1"` | 导出 / 同步文档版本（旧 PC 与 cloud 都不校验） | |
| `export_json(db) -> R<String>` | pretty JSON（待办 + 子任务 + `AppSettings` + 顶层 `todoLists`（含默认清单））；归属未知的待办不写 `listId` / `listUpdatedAt`；清单墓碑与窗口属性不导出 | `export_data` |
| `import_json(db, &str) -> R<()>` | 恢复备份语义：导入前备份到 `backups/`、单事务整体替换、保留原 id、消失的记录写墓碑、`updated_at` 与排序 / 提醒的版本刷新为导入时刻；兼容 3.0 / 4.0 / 4.1。4.1：清单同样按恢复语义（备份里没有的清单写清单墓碑并删除，默认清单始终保留、只取备份里的名字），缺 `listId` 的待办恢复成未知；3.0 / 4.0（没有 `todoLists`）：现有清单不动，待办写成具体的默认清单 1；已知归属的 `list_updated_at` = `superseding(now, 本机原来的版本)`。**成功后 app 刷新运行时偏好并重新加载** | `import_data` |
| `export_to_file(db, &Path) -> R<()>` | ZIP（内含 `data.json`，Deflated）；默认文件名由 app 生成 `mini-todo-backup-YYYY-MM-DD.zip` | `export_data_to_file` |
| `import_from_file(db, &Path) -> R<()>` | `PK` 魔数区分 ZIP / JSON，再 `import_json` | `import_data_from_file`（以及旧前端"读 JSON 再 `import_data`"） |
| `read_app_settings(&Connection) -> AppSettings` / `write_app_settings(&Connection, &AppSettings)` | 设置块读写（唯一来源） | |
| `settings_version(&Connection)` | 同步设置版本（re-export） | |

### `sync`

| 项 | 说明 | 旧命令 |
|---|---|---|
| `SyncSettings { webdav_url, webdav_username, webdav_password, has_password, auto_sync, sync_interval, last_sync_at, device_id, clear_password }` | 读取时 `webdav_password` 恒空；保存时空 = 保留、`clear_password` = 清空 | |
| `get_settings(db) -> R<SyncSettings>` | 设备 id 不存在时生成 | `get_sync_settings` |
| `save_settings(db, &SyncSettings) -> R<()>` | 密码 Windows 上 DPAPI 加密；换服务器 / 账号清基准与 `synced_seq`、标记图片待核对（`webdav_images_pending`）；间隔至少 1 | `save_sync_settings` |
| `test_connection(db, url, username, password: Option<&str>) -> R<bool>` | 密码为空用已保存的 | `webdav_test_connection` |
| `enum SyncMode { Smart { full: bool }, ForcePull, ForcePush }` | `full: true` = 标题栏按钮 / 设置页"立即同步"（无条件 GET）；自动同步传 `false`（每第 10 轮自动无条件） | |
| `run(db, SyncMode) -> R<SyncReport>` | 单同步互斥（`"同步正在进行中"`）；未配置 `"未配置 WebDAV 服务器"`；返回后见"旧事件 → 返回值"；图片没传完只记日志、不算失败，标记 `webdav_images_pending`（设备本地；键不存在 = 还没核对过，升级后第一次智能同步核对一次），之后每次智能同步补传，补上后带着一次文档上传 | `webdav_sync` / `webdav_force_pull` / `webdav_force_push` |
| `SyncReport { status, last_sync_at, todos_*/subtasks_*/lists_* inserted/updated/deleted, records_skipped, images_uploaded/downloaded, settings_applied }`、`SyncReport::local_changed()`（含清单）/ `lists_changed()`、`SyncStatus { NoChanges, Pulled, Pushed, Merged }` | 结果（界面提示文案按旧 `utils/syncReport.ts`）；只采纳归属 / 排序 / 提醒也计入 `todos_updated` / `subtasks_updated`（升级后第一次同步会学到存量待办的归属）；内容相同、只有版本更新时存下来但不计 | |
| `FULL_GET_EVERY = 10`、`SyncData`（`todo_lists` / `list_tombstones` 是显式字段，不进 `extra`） | 常量 / 同步文档结构 | |

### `settings`

| 函数 | 说明 | 旧命令 |
|---|---|---|
| `get_setting(db, key) -> R<Option<String>>` / `set_setting(db, key, value) -> R<()>` | 白名单（只有 `view_mode`：`list` / `quadrant`），其它键报错 | `get_setting` / `set_setting` |
| `view_mode(db) -> String` / `set_view_mode(db, &str) -> R<()>` | 便捷版，默认 `"list"` | 同上 |
| `system_fonts() -> R<Vec<String>>` | DirectWrite 枚举（排序去重；非 Windows 空） | `get_system_fonts` |
| `font_family(db) -> R<String>` / `set_font_family(db, &str)` | 默认空串 | `get_todo_font_family` / `set_todo_font_family` |
| `font_size(db) -> R<i32>` / `set_font_size(db, i32)` | 默认 14，写入夹到 12~20 | `get_todo_font_size` / `set_todo_font_size` |
| `notification_type(db) -> R<String>` / `set_notification_type(db, &str)` | `system`（默认）/ `app`，其它值存 `system` | `get_notification_type` / `set_notification_type` |
| `struct RuntimePrefs { top_on_wake, auto_hide_enabled }`、`runtime_prefs(db) -> RuntimePrefs` | 轮询要用的缓存值（原 `reload_runtime_prefs` 读取的两个键，默认都 true） | （`reload_runtime_prefs`） |
| `save_window_settings(db, &AppSettings) -> R<()>` | 旧主窗口保存状态：一个事务写 9 个键，值不变不刷新 `updated_at`；调用方先读真值；**设置窗口里绝不调用**；之后刷新运行时偏好。3.1 起 app 不再调用（几何与锁定按窗口写 `window_prefs`） | `save_settings` |
| `text_theme(db) -> R<String>` / `set_text_theme(db, &str)` | 默认 `"dark"`；`"light"` = 深色主题开启（浅色文字） | `get_text_theme` / `set_text_theme` |
| `fixed_embed_desktop(db) -> bool` / `set_fixed_embed_desktop(db, bool)` | 只写键；app 随后按需切换（Windows：已经典固定且开 → 嵌入；已嵌入且关 → 经典固定） | `get_fixed_embed_desktop` / `set_fixed_embed_desktop` |
| `auto_hide_enabled(db) -> bool` / `set_auto_hide_enabled(db, bool)` | 只写键；状态见 `window_logic::AutoHideState::set_enabled` | `get_auto_hide_enabled` / `set_auto_hide_enabled` |
| `top_on_wake(db) -> bool` / `set_top_on_wake(db, bool)` | 只写键；关闭时 app 立即撤置顶 | `get_top_on_wake` / `set_top_on_wake` |
| `struct WindowBackground { color, alpha }`、`window_background(db)` / `set_window_background(db, color, alpha)` | 默认 `#000000` / 0.45；alpha 夹到 0~1 | `get_window_background` / `set_window_background` |
| `show_calendar(db) -> R<bool>` / `set_show_calendar(db, bool)` | 默认 false | `get_show_calendar` / `set_show_calendar` |
| `last_run_version(db) -> R<Option<String>>` / `set_last_run_version(db, &str)`、`LAST_RUN_VERSION_KEY` | 本机上次运行的程序版本（settings `last_run_version`，键不存在 / 空串 = `None`；没有迁移）。**设备本地**：不进 `AppSettings` / `SYNCED_SETTING_KEYS`、不导出不同步（同 `fence_onedrive_notice_shown`）；app 的更新日志弹窗用 | （新增） |

> `view_mode` / `text_theme` / `show_calendar`（以及 settings `is_fixed`）是同步键、旧设备照常读写，3.1 起只作迁移 v31 的初始值，app 不再读写
> 上面这几组函数——清单 / 日历窗口的视图、日 / 夜、显示日历、锁定在 `window_prefs`。
| `ScreenMonitor`、`screen_config_id_for_monitors(&[ScreenMonitor]) -> String`、`screen_config_id_from_layout(&[ScreenMonitor]) -> (String, bool)` | 带空间相对位置与主屏标记的屏幕组合 ID：单屏与旧格式一致（`1_{W}x{H}@{scale%}`），多屏为 `{n}_{W}x{H}@{scale%}@{col},{row}[p]_…`（按物理位置左→右、上→下排序，容忍微小对齐偏移，区分左右 / 上下 / 主副屏互换）；`from_layout` 同时返回是否命中 debug `MINI_TODO_SCREEN_ID_FILE` 覆盖 | （新增） |
| `screen_config_id_of(&[(w, h, scale)]) -> String` / `screen_config_id(&[(w, h, scale)]) -> String` | 旧版无位置顺序的屏幕组合 ID（面积降序、稳定排序；无显示器 `"unknown"`），用于单屏格式与旧多屏记录自动迁移认领 | （前端 `generateScreenConfigId`、`fence.rs::screen_config_id_of`） |
| `screen_config_display_name(&str) -> String` / `format_screen_config_info(&str) -> String` | 默认显示名与详情文字（兼容旧格式；新多屏按物理顺序展示并标出 `左→右` / `上→下` 与 `(主)`） | （前端 `generateScreenConfigDisplayName`） |
| `UNKNOWN_SCREEN_CONFIG`、`MAX_SCREEN_CONFIG_NAME_CHARS` | `"unknown"` / 自定义名称上限 50 字 | |
| `get_screen_config(db, id) -> R<Option<ScreenConfig>>` | | `get_screen_config` |
| `save_screen_config(db, &SaveScreenConfigRequest) -> R<ScreenConfig>` | 按 `config_id` upsert（已有非空 `display_name` 时保留用户名称，不覆盖） | `save_screen_config` |
| `ensure_screen_config(db, id) -> R<()>` | 不存在时登记空几何组合行（切屏后让设置页立即可见 / 可重命名，不覆盖已有行） | （新增） |
| `adopt_legacy_screen_config(db, legacy_id, new_id, monitor_rects) -> R<bool>` | 启动或切屏时把旧版无序多屏记录原子认领到新 ID（仅当 `new_id` 无记录且旧布局坐标落在当前显示器范围内时认领） | （新增） |
| `list_screen_configs(db) -> R<Vec<ScreenConfig>>` | `updated_at DESC` | `list_screen_configs` |
| `delete_screen_config(db, id) -> R<()>` | 连带删除该组合的 `fence_layouts` 与 `window_layouts`（清单 / 日历窗口布局） | `delete_screen_config` |
| `update_screen_config_name(db, id, name) -> R<()>` | 改显示名（留空恢复默认名，限 50 字，不刷新 `updated_at`） | `update_screen_config_name` |

### `holiday`

| 项 | 说明 | 旧命令 |
|---|---|---|
| `HolidayInfo { date, name, is_off_day }` | `is_off_day = false` 表示调休上班 | |
| `fetch(year) -> R<Vec<HolidayInfo>>` | 网络优先（`raw.githubusercontent.com/NateScarlet/holiday-cn/master/{year}.json`，超时 10s / 连接 5s），成功写缓存 `<数据目录>/holidays/{year}.json`；失败回退缓存 | `fetch_holidays` |

### `lunar`（新增）

| 项 | 说明 | 旧前端 |
|---|---|---|
| `LunarInfo { day_text, month_text, year_text, solar_term, festival, is_first_day, full_text }` | 农历日 / 月（闰月带"闰"，冬月 / 腊月）/ 干支年（正月初一换年）/ 当天交节的节气 / 传统节日（春节、元宵节、龙头节、端午节、七夕节、中秋节、重阳节、腊八节、除夕）/ 是否初一 / `二〇二四年正月初一` | `getLunarInfo` |
| `lunar_info(NaiveDate) -> LunarInfo` | 公历 1~9998 年；超出范围返回空 | `getLunarInfo` |
| `enum LunarTextKind { Festival, SolarTerm, Lunar }`、`lunar_display_text(NaiveDate) -> (String, LunarTextKind)` | 优先级：节日 > 节气 > 农历日（初一显示月份） | `getLunarDisplayText` |

### `reminder`

调度循环在 app：

```text
sleep(STARTUP_DELAY) → catch_up_missed_repeats(db, deliver)
loop { sleep(duration_until_next_minute(SystemTime::now())) → kind = notification_kind(db) → run_due(db, deliver) }
deliver(&Reminder) -> Result<(), String>：
  System → 系统通知（标题 reminder.title，正文 reminder.body()）
  App    → 应用内通知窗口：label = next_window_label()，slot = NOTIFICATION_SLOTS.acquire()，
           位置 = notification_position(工作区（逻辑像素）, last_actual_size().unwrap_or(REQUESTED_SIZE), slot)，
           建窗失败时 NOTIFICATION_SLOTS.release(slot) 并返回 Err；窗口关闭时 release(slot)；
           拿到真实尺寸后 fit_to_actual_size(...) 返回 Some(新位置) 就挪过去
```

手机端（`mobile/rust/src/api/reminders.rs`，进程随时会被杀，不跑循环）：`upcoming(db, now, now + 30 天, 60)` 交给系统排程；
回到 App 时 `run_due(db, deliver)` 结算，`deliver` 按 `(id, fire_time())` 判断系统是否已经弹过——弹过的返回 `Ok` 静默推进，
没弹过的记下来立即补弹（同一条一次结算只补一次）。

| 项 | 说明 | 旧代码 |
|---|---|---|
| `Reminder { id, title, description, color, list_id, repeat_* , notify_at, notify_before }`、`Reminder::body() -> &str` | 待发送的提醒；正文缺省 `DEFAULT_BODY = "待办事项提醒"`；`notify_before` 库里 NULL 按 0 | `PendingNotification` |
| `Reminder::fire_time() -> Option<NaiveDateTime>` | 这一次的触发时刻 = `notify_at` − 提前量（与 `run_due` 的"到点"口径相同）；无法解析 / 提前量为负（SQLite 算不出、`run_due` 永不选中）时 `None` | |
| `Upcoming { todo_id, title, body, fire_at }`、`upcoming(db, now, until, limit) -> R<Vec<Upcoming>>` | **手机端排程用，PC 不调用**。未完成、未通知、有 `notify_at` 的待办里 `now < 触发时刻 <= until` 的，按 (触发时刻, id) 排序取前 `limit` 个；非重复只有一次，重复从当前 `notify_at` 起按 `calc_next_occurrence` 逐步推进（与 PC 到点后推进出的是同一串时间，月重复缺锚点时以当前日为锚），每一次都扣提前量；重复类型未知时只有当前这一次。已到点的不在这里（归 `run_due`）。纯读取 | |
| `enum NotificationKind { System, App }`、`notification_kind(db)` | 每轮重新读（`app` → App，其它 / 读失败 → System） | `get_notification_type` |
| `run_due(db, &mut dyn FnMut(&Reminder) -> R<()>) -> R<()>` | 到期（扣除提前量）未完成未通知，按时间排序逐条投递；回调 `Ok` 才推进（重复 → 下一次，否则 `notified = 1`；投递期间提醒被改过、或已经标成已通知就跳过）；推进不刷新任何版本，只让 `local_seq` 加一；`Err` 只记日志、下一分钟重试；单条出错不影响其它 | `check_and_send_notifications` + `deliver` |
| `catch_up_missed_repeats(db, deliver) -> R<()>` | 启动补发已过点的重复提醒 | 同名 |
| `duration_until_next_minute(SystemTime) -> Duration` | 对齐整分钟 | `sleep_until_next_minute` |
| `STARTUP_DELAY = 5s` | 首次检查前的等待 | |
| `SlotPool { acquire, release }`、`NOTIFICATION_SLOTS` | 堆叠槽位（取最小空闲） | `acquire_slot` / `release_slot` |
| `WorkArea { x, y, width, height }`（逻辑像素）、`FALLBACK_WORK_AREA` | 主显示器工作区（GPUI `visible_bounds()` 即可） | `primary_work_area` |
| `NotificationSize { width, height }`、`::from_physical`、`::differs_from`、`REQUESTED_SIZE`（360×132） | | |
| `notification_position(area, size, slot) -> (f64, f64)` | 右下角起向上堆叠、满列向左换列、全满取模 | 同名 |
| `last_actual_size()` / `remember_actual_size()` / `fit_to_actual_size(area, slot, placed_for, actual) -> Option<(f64, f64)>` | 按真实尺寸校正 | `fit_to_actual_size` |
| `next_window_label() -> String` | `notification_{n}` | `NOTIFICATION_COUNTER` |
| `NOTIFICATION_WIDTH/HEIGHT/MARGIN/SPACING` | 360 / 132 / 16 / 10（逻辑像素） | |

### `window_logic`

app 持有 `AutoHideState` 与 `TOP_ON_WAKE: AtomicBool`，200ms 前台定时器里喂入 Win32 读到的值。

| 项 | 说明 | 旧代码 |
|---|---|---|
| `AutoHideState`（pub 字段）、`DockEdge`、`MonitorBounds`（整块显示器，物理像素）、`WindowRect`（外框，物理像素）、`AutoHideTransition { None, Hide {..}, Restore { anchor } }`、`WindowPersistState` | 贴边隐藏状态机（仅经典固定模式） | `AUTO_HIDE_STATE` 等 |
| `evaluate_auto_hide_transition(&mut state, rect, monitor, cursor: Option<(i32, i32)>, now) -> AutoHideTransition` | 每 tick 调用；`Hide` → 移到 `hidden` 并撤置顶（失败回滚状态）；`Restore` → 移回 `anchor`，`top_on_wake` 时置顶（失败把 `hidden` 设回 true） | `tick_auto_hide` 的判断部分 |
| `apply_runtime_prefs(&mut state, &AtomicBool, top_on_wake, auto_hide_active) -> bool` | 刷新偏好；返回 true = 有功能被关掉，下个 tick 先收尾（`take_disabled_hidden_anchor` 拉回 + 撤置顶） | `reload_runtime_prefs` |
| `take_disabled_hidden_anchor(&mut state) -> Option<WindowPosition>` | 关掉后仍藏着的窗口拉回锚点（只一次） | `release_auto_hide` |
| `AutoHideState::enter_fixed_mode(auto_hide_enabled) -> Option<WindowPosition>` | 进入 / 重复进入经典固定；返回要拉回的锚点 | `set_window_fixed_mode(true)` |
| `AutoHideState::leave_fixed_mode() -> Option<WindowPosition>` | 退出经典固定（回普通或切到嵌入）；先撤置顶再调 | `set_window_fixed_mode(false)` / `set_window_desktop_mode(true)` |
| `AutoHideState::set_enabled(active) -> Option<WindowPosition>` | 设置页开关（`active` = 开且经典固定）；关闭时返回锚点，app 拉回并撤置顶 | `set_auto_hide_enabled` |
| `AutoHideState::wake_from_tray(now) -> Option<WindowPosition>` | 托盘唤起：3s 免隐藏宽限，藏起时返回锚点 | `bring_main_window_to_front` |
| `AutoHideState::persist_state(position, size) -> WindowPersistState` | 隐藏中返回锚点几何 | `get_window_persist_state` |
| `AutoHideState::should_stay_on_top(top_on_wake) -> bool` / `clear_runtime()` | | `should_stay_on_top` / `clear_auto_hide_runtime_state` |
| `begin_tray_wake() -> u64` / `is_latest_tray_wake(u64) -> bool`、`TRAY_WAKE_TOPMOST_DURATION`（600ms） | 唤起置顶 600ms 后只由最新一次撤销（且 `!should_stay_on_top`） | 同名 |
| `accept_tray_click(&Mutex<Option<Instant>>, now) -> bool`、`TRAY_CLICK_DEBOUNCE`（300ms） | 托盘左键去抖 | `lib.rs` 同名 |
| `needs_reattach(cached_owner, owner_alive, shell_now, current_owner) -> bool` | 嵌入桌面（清单 / 日历窗口 / 收纳箱）Explorer 重启后是否重挂 owner | 同名 |
| `lacks_tool_window_style(ex_style: u32) -> bool`、`EX_TOOLWINDOW_BIT` / `EX_APPWINDOW_BIT` | 样式自愈（GPUI 下为防御） | 同名 |
| `is_desktop_host_class(&str) -> bool` | `GetShellWindow()` 类名是否 `Progman`（不是只记日志） | 同名 |
| `reset_window_position(monitor, scale) -> WindowPosition`、`RESET_WINDOW_WIDTH/HEIGHT`（380×600 逻辑） | 托盘「重置位置」：主显示器左上起 10% 边距 | `reset_window_impl` |
| `EDGE_SNAP_THRESHOLD_PX` 等常量 | 10px / 420ms / 3s / 600ms / 4px / 2px / 40px | |

不在 core（app 的 Win32 平台层 `crates/app/src/platform/` 与 `services/window_mode.rs`；括号里是旧版 `src-tauri/src/commands/window.rs`
删除前的行号）：`apply_fixed_ex_style_hwnd`（L829）、
`desktop_host` / `desktop_attach_hwnd` / `desktop_detach`（L1013-1106）、`win32_set_topmost`（L861）、`win32_show`（L894）、
`set_window_bounds_physical`（L1293）、`tick_embedded_windows`（L1336）、`restore_if_minimized`（L618）、
DWM 圆角（`lib.rs` L55）、`MessageBoxW` 致命错误（`lib.rs` L139）；以及 tao `always_on_bottom` 的替代（`WM_WINDOWPOSCHANGING` 子类化）。

### `fence`（收纳箱元数据与几何）

几何一律**物理像素**。显示器信息（工作区、缩放、屏幕组合 ID）由 app 用 Win32 取（`EnumDisplayMonitors` + `GetMonitorInfoW` + `GetDpiForMonitor`），
主显示器排第一，工作区取不到时用整块显示器。

| 项 | 说明 | 旧命令 / 函数 |
|---|---|---|
| `PxRect { x, y, width, height }`、`MonitorArea { work, scale }`、`stored_rect(&Fence)` | | |
| `fence_view(stored, expanded, &[MonitorArea]) -> (PxRect, f64)` | 窗口应占矩形与目标显示器缩放：折叠 = 标题栏高 `round(32 × 缩放)`；展开下方不够时整体上移；夹回标题栏所在工作区 | `fence_view`（`apply_fence_view` / `set_fence_view` / 建窗用它） |
| `title_bar_px(scale)`、`default_fence_size(scale)`、`view_rect`、`pick_work_area`、`clamp_into`、`title_scale`、`default_fence_rect`、`reset_layout`、`layout_after_switch`、`committed_rect`、`effective_rect`、`next_default_title`、`normalize_title`、`normalize_color` | 纯几何 / 命名 | 同名 |
| `fence_label(id)` / `is_fence_label(&str)`、`FENCE_LABEL_PREFIX` | `fence-{id}` | 同名 |
| `FENCE_TITLE_BAR_DIP`（32）、`MIN_WIDTH_DIP` / `MIN_EXPANDED_HEIGHT_DIP`（160）、`CELL_*`、`MIN_ICON_SIZE` / `MAX_ICON_SIZE`（24~128）、`MAX_TITLE_CHARS`（40）、`FALLBACK_WORK_AREA` 等 | 常量 | |
| `Placement::for_screen(db, screen_id)`、`.rect(&Fence)`、`.screen_id` | 该组合下的存储几何：组合记录 → 本次运行临时几何 → 最近一次位置 | `Placement` |
| `list(db) -> R<Vec<Fence>>` / `get(db, id) -> R<Fence>` | | `list_fences` / `get_fence` |
| `update(db, id, &UpdateFenceRequest) -> R<Fence>` | 折叠 / 锁定 / 背景色（`#RRGGBB` 大写）/ 透明度（0~1）/ 图标大小（24~128）/「显示隐藏的图标」（`show_hidden`，v30）；只写库 | `update_fence` |
| `rename(db, id, title) -> R<RenameFenceResult { fence, folder_error }>` | 改标题 + 改收纳文件夹（失败保留旧名并给原因）；app 随后改窗口标题 | `rename_fence` |
| `create(db, work, scale, screen_id) -> R<Fence>` | 光标所在显示器工作区内右上角起找空位、默认标题、先建文件夹再插库、记组合位置；`Fence` 的 x/y/w/h 即存储几何。app：隐藏中先全部显示 → 建窗 → 失败 `rollback_create(db, &fence)` → 成功后确保监听 | `create_fence` / 托盘「新增收纳箱」（`create_fence_at_cursor`） |
| `rollback_create(db, &Fence)` | 删记录 + 删空文件夹 | |
| `prepare_restore(db, screen_id) -> R<Vec<(Fence, PxRect)>>` | 启动恢复：确保文件夹存在、给出各自的存储几何、记屏幕组合检测起点。app：逐个建窗 → 有收纳箱则 `items::watch` → `items::spawn_startup_reconcile` | `restore_fences` |
| `commit_geometry(db, id, screen_id, window_outer: PxRect, expanded_view) -> R<Fence>` | 拖动 / 缩放结束落库（折叠视图保留展开高度），写组合记录 + 最近位置 | `commit_fence_geometry` |
| `reset_positions(db, primary_work, scale, screen_id) -> R<Vec<(Fence, PxRect)>>` | 托盘「重置收纳箱位置」：排开并落库；app 摆窗并全部显示 | `reset_fence_positions` / `reset_all_fence_positions` |
| `observe_screen_config(screen_id) -> Option<String>` / `forget_screen_config()` | 每 ~2s：有收纳箱窗口时传当前 ID，组合变化时返回上一次的 ID；没有窗口时 `forget` | `tick_fence_screen_layouts` |
| `screen_switch(db, previous, current, &[(id, Option<PxRect>, scale)]) -> Vec<(Fence, PxRect)>` | 组合变化后的新存储几何（有记录用记录，否则沿用窗口当前位置、只记内存）；app 再按 `fence_view(.., !fence.collapsed, ..)` 摆窗 | `apply_screen_switch` |
| `delete(db, id, owner_hwnd: Option<isize>) -> R<DeleteFenceResult { deleted, restored, remaining, failures }>` | 先全部移回原位置；文件夹清空并删除才删记录（`deleted = true` → app 销毁窗口）；否则整个保留、删掉已移回项的行，app 用 `items::refresh` 刷新窗口。**后台线程** | `delete_fence` |

app 层负责（`crates/app/src/services/fences.rs`、`windows/fence/`；行号指旧版 `src-tauri/src/commands/fence.rs`）：建窗参数（L833-898：无边框透明、不可缩放 / 最小化、`show:false` → 嵌入 → 显示
（macOS：`PopUp` 面板 → 桌面图标层之上一层 → 显示）、关闭拦截）、`set_fence_bounds`（缩放手柄逐帧 `SetWindowPos`，不落库）、`set_fence_view`（`Placement::for_screen(..).rect(..)` → `fence_view` → 摆窗）、
显示 / 隐藏全部（`FENCES_HIDDEN` 运行时状态，不持久化）、嵌入窗口登记与 200ms 守护（Windows）。

### `fence::items`（收纳箱内容）

| 项 | 说明 | 旧命令 |
|---|---|---|
| `FenceEntry`、`ItemOpResult`、`ItemOpStatus`、`is_auto_hidden_name`（re-export 自 `services::fence_fs`） | 项目 / 逐项结果；`FenceEntry.hidden`（用户隐藏，来自 `fence_items.hidden`）/ `auto_hidden`（以 `.` 开头）/ `is_hidden()` | |
| `FenceRefresh { fence_id, items }` | 对账后的完整列表（含隐藏项，app 按 `Fence.show_hidden` 过滤显示），交给对应窗口 | `fence-items-changed` |
| `get_items(db, id) -> R<Vec<FenceEntry>>` | 按文件夹对账后返回；不存在或删除中报错 | `get_fence_items` |
| `reconcile(db, id) -> R<Option<Vec<FenceEntry>>>` / `refresh(db, id) -> Option<FenceRefresh>` | 对账（数据库锁内列举文件夹；删除中返回 `None`） | `reconcile_fence` / `reconcile_and_notify` |
| `move_in(db, id, &[String], owner_hwnd) -> R<(FenceMoveInResult { results, onedrive_notice }, Vec<FenceRefresh>)>` | 拖入（文件 / 快捷方式 / 文件夹）；跨箱来源搬运原始路径并返回来源箱刷新；`onedrive_notice`（云同步提示：Windows 是从被 OneDrive 重定向的桌面移入，macOS 是移动前由 iCloud / File Provider 管理的项目）只会为 true 一次。**后台线程** | `fence_move_in` |
| `restore(db, id, file_name, owner_hwnd) -> R<ItemOpResult>` | 移回原目录（不存在则桌面），重名改名。**后台线程** | `fence_restore_item` |
| `move_to(db, id, file_name, target_id, owner_hwnd) -> R<(ItemOpResult, Option<FenceRefresh>)>` | 跨箱移动（搬运原始路径、不搬运隐藏标记），返回目标箱刷新。**后台线程** | `fence_move_item` |
| `open(db, id, file_name) -> R<()>` / `reveal(db, id, file_name) -> R<()>` | Windows：`ShellExecuteExW` / 资源管理器定位；macOS：`NSWorkspace` 打开 / 在访达中显示（其他平台报"仅支持 Windows 与 macOS"） | `fence_open_item` / `fence_reveal_item` |
| `icon(db, id, file_name, size_px) -> R<PathBuf>` | 图标 PNG 缓存路径（档位向上取整，`fence-icons/`），GPUI 用 `img(path)` | `fence_item_icon` |
| `reorder(db, id, &[String]) -> R<()>` | 箱内排序（完整顺序，含隐藏项） | `reorder_fence_items` |
| `set_hidden(db, id, file_name, hidden) -> R<FenceRefresh>` | 右键「隐藏」/「取消隐藏」（v30）：数据库锁内先对账再写 `fence_items.hidden`（文件名不区分大小写），返回最新完整列表；不改文件属性；删除中 / 不存在 / 找不到该项报错 | （GPUI 版新增） |
| `watch(Arc<Database>, impl Fn(FenceRefresh) + Send + 'static) -> R<FenceWatcher>` | 监听收纳根目录（300ms 去抖），回调在 `fence-watch` 线程，经 channel 回前台；app 持有句柄（drop 即停）；首个收纳箱出现后再开 | `ensure_fence_watcher` / `on_fence_change` |
| `spawn_startup_reconcile(Arc<Database>)` | 启动对账 + 20s 后清理图标缓存（独立线程） | 同名 |
| `ONEDRIVE_NOTICE_KEY` | 设备本地 settings 键（不同步、不导出） | |

### `services`（原样复制）

| 模块 | 主要项 |
|---|---|
| `services::webdav` | `WebDavClient`（blocking；条件 GET/PUT、PROPFIND、MKCOL）——同步引擎内部使用 |
| `services::secret` | `protect` / `reveal` / `is_protected`（Windows DPAPI，`dpapi:<base64>`；其它平台明文） |
| `services::fence_fs` | 收纳箱文件层：`fence_root_dir`、`icon_cache_dir`、`user_desktop_dir`、`create_fence_folder`、`ensure_fence_folder`、`rename_fence_folder`、`remove_fence_folder_if_empty`、`fence_folder_path`、`list_fence_items`（点文件照常列出、`auto_hidden`；带隐藏 / 系统属性（Windows 属性、macOS `UF_HIDDEN`）的与 `desktop.ini` / `.DS_Store` 等系统元数据文件跳过）、`is_auto_hidden_name`、`list_fence_folders`、`move_into_fence`、`restore_item`、`move_between_fences`、`restore_all`、`launch_item`、`reveal_in_explorer`、`icon_png`、`prune_icon_cache`、`watch_fence_root`、`FenceWatcher`、`FenceChange`、`is_ubiquitous_item`（macOS iCloud 判定）等。移动 / 打开 / 定位 / 图标：Windows 走 Shell（`shell.rs` / `sta.rs`），macOS 走 `mac.rs`（`renamex_np(RENAME_EXCL)` 撞名顺延 + 跨卷 `NSFileManager`、`NSWorkspace`；规划时不列举收纳根目录以外的目标目录，避免隐私授权框），其他平台报错。debug 下 `MINI_TODO_FENCES_ROOT` 覆盖收纳根目录、`MINI_TODO_DESKTOP_DIR` 覆盖用户桌面 |

## 不在 core 的旧命令

`sync_auto_start_state`、`set_window_desktop_mode`、`set_window_fixed_mode`、`set_auto_hide_cursor_inside`、`get_window_persist_state`（几何由 app 读，
锚点替换用 `AutoHideState::persist_state`）、`reset_window`、`close_notification_window`、`close_all_notification_windows`、`set_fence_view`、
`set_fence_bounds`、`toggle_fences_visibility`：都是纯窗口 / 平台操作，由 app 实现（core 提供其中的判断与几何）。
