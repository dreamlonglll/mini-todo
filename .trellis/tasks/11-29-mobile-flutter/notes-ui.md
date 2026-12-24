# 手机版 Flutter 界面（P2 + 日历 + 同步设置页）笔记

> 2026-11-29。范围：`mobile/lib/**`（不含 `lib/src/rust/**`、`lib/main_smoke.dart`）、`mobile/test/**`、`mobile/assets/**`、`mobile/pubspec.yaml`。
> 验证只靠 `flutter analyze` + `flutter test`，没有在设备 / 模拟器上运行过，也没有 `flutter build apk`。

## 1. 文件结构

```
mobile/lib/
├── main.dart                     启动：RustLib.init → getApplicationSupportDirectory → openDatabase → MiniTodoApp；任一步失败 → StartupErrorApp
├── app.dart                      MiniTodoApp（主题跟随系统、zh_CN 本地化、注入 AppState / PlatformServices）、StartupErrorApp（错误页）
├── data/
│   ├── repository.dart           TodoRepository 接口（UI 与生成绑定之间的一层；数据类直接用生成的 DTO 并 re-export）
│   ├── rust_repository.dart      真实实现：薄转发到 lib/src/rust/api/*（不加任何业务规则）
│   └── model_ext.dart            DTO 的 copyWith（Todo / SubTask / SyncSettings）、稳定排序
├── logic/                        纯 Dart、可单测（规则移植自 PC，注释里写了出处）
│   ├── datetime.dart             时间解析（同 core db::time：空格/T、秒、小数秒、Z/±偏移、仅日期默认时刻）与显示格式、选择器值 ↔ 规范字符串
│   ├── markdown_refs.dart        minitodo-image:// 与旧 asset URL（同 PC image_ref.rs 的正则）、alt 尺寸后缀 |W / |WxH、插图 Markdown、链接白名单
│   ├── todo_logic.dart           象限 / 颜色跟随、重复与提醒文案、清单名规则 / 删除确认文字、日历筛选、错误与同步结果文案
│   └── calendar_logic.dart       月网格（周一开头 42 格）、开始 / 截止日期、跨天条（按行拆段 + 泳道）
├── state/app_state.dart          AppState（ChangeNotifier）：本地副本、单飞 reload、5 秒轮询 changeSeq、写操作（乐观更新 + 失败回滚）、同步、日历筛选
├── services/platform_services.dart  选图（image_picker）/ 打开链接（url_launcher）/ 读图片尺寸（dart:ui）的接口与默认实现
└── ui/
    ├── theme.dart                颜色 token（AppColors，浅 / 深）与 ThemeData；主色 #409EFF
    ├── ep_icon.dart              Element Plus SVG 图标（flutter_svg，currentColor 着色）
    ├── feedback.dart             SnackBar 提示、`前缀：详情` 错误、确认框
    ├── markdown/                 markdown_view.dart（自写渲染器）、markdown_field.dart（源码 / 预览 + 插图）、markdown_actions.dart（链接、图片预览页）
    ├── home/                     home_page / list_drawer / todo_list_view / quadrant_view / todo_row / todo_actions / sync_action
    ├── editor/                   editor_page（详情 / 编辑 / 新建 + 子任务区）、editor_widgets（表单控件）、subtask_page
    ├── calendar/calendar_page.dart
    └── settings/settings_page.dart
mobile/assets/icons/{ep,app}/     从 pc-gpui/crates/app/assets/icons 拷的 38 + 1 个 SVG
mobile/test/                      logic_test / app_state_test / home_test / editor_test / pages_test + support/（FakeRepository、FakeServices、pump 助手）
```

## 2. 功能清单（对照任务 1~9）

| # | 项 | 状态 | 说明 |
|---|---|---|---|
| 1 | 启动 / 错误页 / AppState / Repository 层 | 完成 | widget 测试全部用 FakeRepository，不加载 Rust 动态库 |
| 2 | 抽屉、清单增删改、AppBar | 完成 | 默认清单排第一、其余 (sortOrder, id)；新建预填"清单 / 清单 2…"；改名 / 新建先按 core 规则在框下拦空名 / 超长 / 重名，写库错误也显示在框下；删除确认 `确定删除清单「X」吗？N 项待办将移到「<默认清单现在的名字>」。`（N 来自 `listTodoCount`，0 项时只问第一句，同 PC）；默认清单的删除置灰。AppBar：清单名、列表 / 四象限（`setListViewMode`，按清单记住）、同步（转圈）、日历、设置 |
| 3 | 列表视图 | 完成 | 未完成按 sortOrder（同序保持 core 顺序）；完成圈；已完成折叠在底部；长按拖动排序（`reorderTodos`，只传本清单未完成）；长按后原地松手 = 菜单（置顶 / 移动到 ▸ / 完成 / 删除），只有默认清单时「移动到」置灰并显示"没有其它清单"；左滑删除（确认）；行：颜色条、标题、子任务进度、重复、提醒时间、截止时间（过期红色）；FAB 建到当前清单 |
| 4 | 四象限 | 完成（部分简化） | 2×2；长按拖到别的象限 → `setTodoQuadrant(id, q, resolveQuadrantColor(...))`（同 PC 总是带颜色）；长按原地松手 = 菜单；头部「+」或双击象限空白新建并预选象限。**没做**象限内排序 / 按落点插入（见 §5） |
| 5 | 编辑页 | 完成 | View/Edit 同 PC；表单默认值（象限 4、颜色 #10B981、提前 15 分钟）、文案、校验照搬；描述 Markdown 源码 / 预览、相册插图（`saveImage` → `![名](minitodo-image://名)`，原图宽于 240 带 `|240`）、保存时 `toStorageMarkdown`；颜色 8 预设（显示优先级高/中/低）、象限、清单（底部表单）、开始 / 截止 / 提醒（日期 + 时间选择器，时间留空按字段默认时刻）、提前提醒（准时 / 5 / 15 / 30 / 1 小时 / 自定义 1~1440）、重复（每天 / 每周（周几）/ 每月（几号）+ 间隔 1~99）；子任务（增删改、完成、拖动排序、内容 Markdown）；新建时子任务暂存、待办建好后逐个建（失败即停、原地转成编辑该待办）；`repeatError` 非空时提示「待办已创建，但重复提醒未保存，请点击「保存」重试」并转成编辑已有待办；有未保存修改返回时确认（放弃修改 / 继续编辑） |
| 6 | 日历 | 完成 | 周一开头月网格；农历文字（`lunarDays`，节日红 / 节气绿）；休 / 班角标（`fetchHolidays`，失败静默）；跨天条（同 PC 算法，每格最多 2 条，多的显示 +N）；按清单筛选（规则同 PC filter.rs）；点某天在下方列出当天待办（显示所属清单），「+」或长按某天新建（开始 = 那天 00:00，清单 = 筛选恰好一个时是它否则默认清单）；左右滑动切月、「今天」 |
| 7 | 设置 | 完成 | WebDAV 地址 / 用户名 / 密码（已保存时占位「已保存（留空则不修改）」、留空保留、可清除）、http:// 明文风险提示、测试连接、保存配置、立即同步、上次同步时间 + 上次结果摘要；高级：加密口令（占位 / 留空保留 / 清除，说明文字同 PC）、「用云端覆盖本地」「用本地覆盖云端」（二次确认，文案同 PC）；关于：版本、设备 ID。（P2 时自动同步与通知按要求没做；之后补上：「提醒」区见 `notes-reminders.md`，「自动同步」开关与「同步间隔」见 `notes-sync.md`） |
| 8 | 视觉 | 完成 | 无卡片边框的极简列表；主色 #409EFF；优先级色；跟随系统深浅色；无 emoji；图标全部 Element Plus SVG，唯一例外见 §3 |
| 9 | analyze / test | 完成 | 见 §4 |

## 3. 依赖

| 包 | 版本 | 理由 |
|---|---|---|
| provider | 6.1.5+1 | 官方推荐的状态注入（ChangeNotifierProvider），只依赖 widgets |
| flutter_svg | 2.5.1 | 渲染 Element Plus SVG（currentColor 用 ColorFilter 着色） |
| url_launcher | 6.3.3 | 白名单放行的 http / https / mailto 交给系统程序 |
| image_picker | 1.2.4 | 从相册选图（Android 13+ 走系统 Photo Picker，不需要存储权限） |
| markdown | 7.3.1 | dart-lang 官方的 Markdown 解析（GFM 扩展集），渲染自己写 |

**为什么不用 flutter_markdown_plus / markdown_widget**：它们仍依赖 `package:flutter/material.dart`。Flutter 3.50 起这个库已废弃、并且与 `material_ui` 是**两份独立的代码**——它们里面的 `Theme.of` / `MaterialLocalizations` 找不到 `material_ui` 的 MaterialApp 提供的主题与本地化（深色、中文都对不上，`SelectableText` 之类还会断言失败），而且引入后 analyze 会报 deprecated；另外图片引用（minitodo-image://）、alt 尺寸后缀、链接白名单本来就要自定义。自写渲染器约 600 行，支持标题、段落、粗体 / 斜体 / 删除线 / 行内代码、链接、图片（本机 / 网络 / alt 兜底）、有序 / 无序 / 任务清单（嵌套）、引用、代码块、分隔线、表格（对齐）。

Material 图标只用了一个：`Icons.image_outlined`（「插入图片」按钮；EP 的 Picture 图标不在 PC 的图标集里）。

## 4. 检查结果

- `flutter analyze`：`No issues found!`
- `flutter test`：65 个测试全部通过（`All tests passed!`）
  - logic_test：时间解析 / 拼接、图片引用（含旧 Windows / mac asset URL）、尺寸后缀、插图、链接白名单、象限颜色、重复 / 提醒文案、清单名、日历筛选、跨天条（期望值照抄 PC 单测）
  - app_state_test：加载与按有效清单分组、乐观更新失败回滚（完成 / 移动 / 删除 / 视图）、置顶只传本清单、删除当前清单回到默认清单、单飞刷新、加载失败只提示一次、同步后重新读取、忙时不算失败、日历筛选、子任务
  - home_test：列表 / 已完成折叠、抽屉切换、新建清单（含重名）、删除清单确认文字与默认清单置灰、四象限（含长按拖到别的象限改象限 + 颜色跟随）、完成、左滑删除、长按菜单与「移动到」、深色、同步提示
  - editor_test：新建（预设清单 / 象限、暂存子任务保存后再建）、空标题、repeatError 转编辑、详情 → 编辑 → 保存（连同加载时的整张表单传回）、归属未知的待办没改清单时保持未知、页面开着时别处改了（详情跟着刷新、保存不盖掉、子任务同理）、未保存确认、勾选子任务、插图
  - pages_test：Markdown（GFM、图片 alt、链接放行 / 拦截）、设置（占位 / 留空保留 / http 提示 / 覆盖确认）、日历（农历、休 / 班、当天待办、新建预填 00:00、筛选恰好一个时建到它）

## 5. 与 PC 的差异、自行决定的地方

1. **已完成**：PC 是独立的「已完成」窗口；手机在列表底部折叠显示（任务要求）。四象限只显示未完成（同 PC）
2. **长按**：同时承担拖动与菜单——长按后移动 = 拖动排序 / 拖到别的象限，原地松手 = 菜单。菜单比 PC 的右键菜单多「置顶 / 完成 / 删除」（PC 在悬停操作条上）
3. **双击空白新建**：只在列表下方的空白（含空状态）与象限里行以外的空白生效（整块列表挂双击会让行的单击延迟 300ms）
4. **四象限拖动**只改象限，不按落点插入、不支持象限内排序（PC 有）；位置按原来的全局顺序
5. **颜色**只有 8 个预设色（没有自定义取色器）；已有的自定义颜色显示为额外一格保持选中
6. **空标题**：PC 静默忽略，手机在输入框下提示「请输入待办标题」
7. **只读详情**多显示一个「开始 / 截止」徽章，底部有「完成任务 / 重新打开」（成功后关闭页面，同 PC 编辑窗口的行为；编辑中有未保存的修改时按「保存」的同一条路径先存下来再标，不弹确认，没存成就不标、留在页面里），右上角「更多 → 删除待办」
8. **描述编辑**：「源码 / 预览」两个切换 + 点预览进入源码；没有放大编辑弹窗、拖手柄改图片大小、粘贴 / 拖入图片（手机只有相册插图）。尺寸后缀照常渲染
9. **子任务**改名在子任务页里改（PC 是双击行内改名）；没有从文件导入（PRD 不做）
10. **日历**：待办条不可点（格子太小，点格子 = 选中这天，在下方列表里打开待办）；长按某天新建（PC 双击）；每格最多 2 条 + "+N"；节假日成功的结果在页面里按年缓存，失败静默、切换月份或重新进入日历时再试（PC 自动重试 3 次）；**清单筛选只在本次运行内记住**（见 §6）
11. **链接**：`file:///` 在手机上一律拦截；被拦截时提示「已拦截不支持的链接」（PC 只记日志）；Markdown 里的 http(s) 图片按网络图片加载
12. **当前清单**启动时总是默认清单（没有持久化上次打开的清单）
13. **版本号**是 Dart 常量 `kAppVersion = '1.0.0'`（与 pubspec 一致，改版本要两处一起改；之后可换 package_info_plus）
14. 设置页说明「密码与加密口令保存在本机应用的私有数据里（未加密）」（PRD §3：Android 第一版明文存在 App 私有目录）
15. 本地副本在写操作后先用返回值乐观更新，新建待办的归属先按"选中的清单还在就用它"占位，随后立刻 `reload` 拿 core 算好的 `effectiveListId`（界面其它地方一律用 Rust 给的有效清单）

## 6. 需要的新 Rust 接口（请协调）

| 函数 | 参数 / 返回 | 语义 | 为什么 |
|---|---|---|---|
| `calendar_filter()` | `-> Result<Option<Vec<i64>>, String>` | 读 `window_prefs` 里 key `calendar` 的 `calendar_filter`（`None` = 全部），按现有清单过滤（同 PC `effective_calendar_filter`） | 日历的清单筛选现在只在内存里，重启就回到"全部"；PC 是设备本地持久化的 |
| `set_calendar_filter(filter: Option<Vec<i64>>)` | `-> Result<(), String>` | 写 `window_prefs(calendar).calendar_filter` | 同上 |
| （可选）`last_list_id()` / `set_last_list_id(id)` | settings 设备本地键或 window_prefs | 记住上次打开的清单 | 现在启动总回到默认清单；也可以 Dart 侧用 shared_preferences，不一定要 Rust |

下一阶段（通知）PRD 里已经提到的"重复提醒接下来几次的触发时间"接口这次没用到。

## 7. 已知问题 / 给 Rust & Android 那边的提示

- `flutter pub add` 后工具重新生成了 `android/app/src/main/java/io/flutter/plugins/GeneratedPluginRegistrant.java`（多了 image_picker、url_launcher；这是生成文件，没手改）
- url_launcher：只用 `launchUrl(externalApplication)`，没用 `canLaunchUrl`，一般不需要 `<queries>`；如果真机上点链接没反应，需要在 AndroidManifest 里加 `https` / `mailto` 的 `<queries>`
- 节假日与 Markdown 里的网络图片需要 INTERNET 权限（P1 冒烟已验证有）
- image_picker 在 Android 13 以下走 `ACTION_GET_CONTENT`，不需要额外权限；超过 20MB 或扩展名不在白名单的图片在 Dart 侧先拦下（Rust 同样校验）
- 没在真机上验证：长按拖动 / 菜单的手感、四象限拖放、键盘遮挡、深色观感、选图流程、链接跳转、`lunarDays` 同步调用的耗时（42 天一次）
- 编辑页的子任务区在 `CustomScrollView` 里用 `SliverReorderableList`；标题输入框有焦点时滚动表单，键盘弹着是正常的
- `AppState` 在编辑页打开期间也会照常轮询刷新（PC 在有模态子窗口时列表不重拉，只通知开着的详情窗口）。只读详情跟着 `loadedChangeSeq` 换成新内容，点「编辑」先重读；编辑中只刷新清单下拉、子任务与完成状态，不重建表单，所以不会冲掉正在编辑的内容；保存时把加载时的整张表单一起传给 Rust，只写改过的字段（core `todo_form::changes`，与 PC 共用），所以也不会用打开时的旧内容盖掉别处刚改的
