# 手机版（Flutter + flutter_rust_bridge，复用 mini-todo-core）

> 2026-11-29 立项。用户决定：Flutter；Flutter SDK 在 `E:\SDK\FlutterSDK`，Android SDK 沿用 `C:\Program Files (x86)\Android\android-sdk`；
> 测试设备 MuMu 模拟器（Android 15 / API 35，x86_64 + arm64 转译，adb `127.0.0.1:16416`）；第一版范围 = 核心功能；iOS 先不做。

## 1. 目标

在 Android 上做一个 mini-todo 客户端，作为同步网络里的又一台设备：同一个 WebDAV `sync-data.json.gz`、同一套合并规则、同一份数据库结构，
和 PC（3.1.x）、cloud 互相同步、互不破坏。

## 2. 架构

```
mobile/                         Flutter 工程（Android 先行；ios/ 目录保留，暂不维护）
├── lib/                        Dart 界面与状态
├── rust/                       桥接 crate mini_todo_mobile（不在 pc-gpui workspace 里，自己的 Cargo.lock，同 cloud/）
│   └── src/api/*.rs            暴露给 Dart 的函数与 DTO（flutter_rust_bridge 2.13.0 生成 lib/src/rust/）
└── rust_builder/               cargokit：gradle 构建时按 ABI 编译 rust/
```

- **业务逻辑全部在 `pc-gpui/crates/core`**（path 依赖）。桥接层只做：类型转换（core 模型 → DTO）、进程级 `Database` 单例、把阻塞调用
  交给 flutter_rust_bridge 的线程池（Dart 侧拿到 `Future`）。**不在桥接层或 Dart 里重写**合并、时间规范化、清单兜底、重复提醒推算。
- core 不加任何 flutter_rust_bridge 标注、不依赖 Flutter；PC 行为不变。为手机端做的 core 改动：
  1. `db::paths::set_app_data_dir`：宿主指定数据根目录（`dirs` 在 Android 上拿不到）——已完成
  2. `reqwest` 按平台分两份声明：PC 仍是系统 TLS；Android / iOS 用 rustls + webpki-roots（不认自签名 / 用户安装的根证书）——已完成
  3. `reminder::upcoming` / `Upcoming`（接下来的触发时刻，手机端交给系统排通知用）与 `Reminder.notify_before` / `Reminder::fire_time()`
     （结算时判断"系统是否弹过"）——已完成（P3，PC 不调用、行为不变）
- 桌面专属模块（收纳箱、窗口模式、屏幕组合）在手机上编译但不调用；数据库迁移照样建这些表（无害）。

## 3. 数据与兼容

- 数据目录：`getApplicationSupportDirectory()`（Android `/data/data/<包名>/files`），下有 `data.db`、`images/`、`backups/`、`holidays/`
- 手机端是一台普通设备：`device_id` 自己生成；`window_prefs` 可复用 `list:<id>` 的 `view_mode` 记每个清单的列表 / 四象限（设备本地、不同步）
- WebDAV 密码：core 在非 Windows 上明文存在本机库里；Android 的 App 私有目录有沙箱，第一版沿用，之后再评估 Keystore
- 新增字段 / 设置键一律按 CLAUDE.md「维护检查清单」与 `.trellis/spec/pc-gpui/data-compat.md`；第一版不改数据结构

## 4. 第一版范围（核心功能）

| 功能 | 说明 |
|---|---|
| 多清单 | 抽屉切换清单；新建 / 改名 / 删除（默认清单不可删）；待办「移动到」别的清单 |
| 列表 / 四象限 | 每个清单各自记视图；完成、置顶、拖动排序；已完成折叠在底部 |
| 待办编辑 | 标题、描述（Markdown 源码 + 预览，图片 `minitodo-image://`）、颜色 / 优先级、象限、开始 / 截止 / 提醒、提前量、重复提醒、所属清单 |
| 子任务 | 列表、增删改、完成、排序、Markdown 内容 |
| 日历 | 月视图，农历 / 节气 / 节日（core `lunar`）、法定节假日（core `holiday`），按清单筛选，点某天看当天待办 / 新建 |
| 提醒 | 系统本地通知（`flutter_local_notifications` 定时）；重复提醒；App 回到前台时推进已过点的提醒并重新排 |
| 同步 | WebDAV 配置、测试连接、手动同步、自动同步（回到前台 + 编辑后去抖 + WorkManager 周期任务）、加密口令（E2EE） |
| 设置 | 同步、通知、深色模式（跟随系统）、关于 |

不做：收纳箱、窗口模式 / 嵌入桌面 / 吸附、托盘、开机自启、导入导出、子任务从文件导入、iOS（之后用 CI 的 macOS runner 补）。

## 5. 分阶段

| 阶段 | 内容 | 验收 |
|---|---|---|
| P0 环境 | Flutter 3.50.1 stable、NDK、Rust Android 目标、flutter_rust_bridge_codegen 2.13.0 | `flutter doctor` 的 Android 项通过 |
| P1 打通 | core 两处改动；`mobile/` 脚手架 + 桥接 crate；清单 / 待办列表、新建、完成；WebDAV 设置 + 手动同步 | MuMu 上运行；与隔离数据目录的 PC debug 版经本地测试 WebDAV 互相同步（不碰真实数据） |
| P2 界面 | 列表 / 四象限、编辑页（Markdown + 图片）、子任务、清单管理 | MuMu 上逐项手测 |
| P3 日历 / 提醒 / 自动同步 | 日历、本地通知（含重复）、自动同步（前台 + WorkManager） | 通知在 App 被划掉后仍按时弹出；重复提醒推进正确；修改几秒内推上去、后台周期任务能把别的设备建的提醒排上 |
| P4 收尾 | E2EE 口令、深色、图标、release 签名、CI 构建 APK、文档（CLAUDE.md / README） | `flutter build apk --release` 产物可安装 |

## 5.1 进度（2026-11-29）

- P0 环境：完成（Flutter 3.50.1、NDK 28.2.13676358 装在现有 SDK，经 junction `E:\SDK\AndroidSdk` 访问；flutter_rust_bridge 2.13.0；
  Flutter 3.50 的 Material 在 `package:material_ui/material_ui.dart`）
- P1 打通：完成。debug / release 都在 MuMu 上跑通；手机 ↔ 宿主机（同一套 core 的 `mobile/rust/examples/peer.rs`）经本地 wsgidav 双向同步
  （增删改、清单、改名、移动清单、子任务、图片、墓碑）全部通过；PC 门槛全绿。细节与坑见 `notes-build.md`
- P2 界面 + 日历 + 同步设置页：完成（四象限没有象限内排序 / 按落点插入）。`flutter analyze` 零问题、`flutter test` 66 个通过；
  MuMu 上手点过首页 / 新建 / 详情 / 四象限 / 日历 / 设置。细节、与 PC 的差异见 `notes-ui.md`
- 日历筛选持久化：新增 `calendar_filter` / `set_calendar_filter`（复用 `window_prefs` 的 `calendar` 记录，设备本地）
- 已修：core 新建待办 / 子任务用 SQLite 自增 id，两台设备离线各建一条会撞号、同步后一条被覆盖（PC 之间早已存在，手机更易触发）。
  改用 `ids::new_id`（与清单、cloud 同一算法），提交 `ef07fd8`
- P3 提醒通知：完成。core 算接下来的触发时刻（`reminder::upcoming`，重复提醒按 PC 同一套推进规则逐次展开、每次扣提前量）→
  Dart `ReminderScheduler` 交给系统排（AlarmManager，30 天 / 60 条，差量重排）；启动 / 回到前台 / 数据变了 / 前台每分钟结算已到期的
  （core `run_due`：系统弹过的静默推进，没弹过的立即补弹）；点通知打开只读详情（运行中 / 冷启动，按通知 id 去重）；设置页「提醒」区
  （通知权限、精确闹钟权限、测试通知）。flutter_local_notifications 钉 22.3.3（23 要 compileSdk 37，本机 SDK 装不了）。
  MuMu 实测：后台非精确 / 精确到点弹出、从最近任务移除后照样准时弹（系统为闹钟广播拉起进程）、提前 5 分钟、每天重复弹出后回到 App
  推进到明天且不重复弹、点通知（后台 / 冷启动）打开对应待办、过点的立即补弹、覆盖安装后闹钟仍在。门槛：core 403 / app 281 通过（一次
  `logging::rotation_keeps_one_old_file` 偶发失败，单独重跑与整套重跑都通过，与本次改动无关）、fmt / clippy 通过；`mobile/rust` 11 个、
  `flutter test` 83 个通过、`flutter analyze` 零问题。细节、权限、坑与已知限制见 `notes-reminders.md`
- release 签名（P4 的一部分）：完成。正式密钥库在维护者本机（别名 `mini-todo`，证书 SHA-256 `FF:F5:A7:…:D0:0A`，全文见 `mobile/README.md`），
  gradle 读 `android/key.properties`（不提交；没有时退回 debug 签名并警告）。`flutter build apk --release` 用 `apksigner` 验证为正式证书（v2）；
  MuMu 上卸载 debug 包后装 release 包实测：R8 下排程正常、首次带提醒的待办弹出通知权限框、非精确闹钟在窗口内（15:33:15）弹出
- P3 自动同步：完成。前台（启动、回到前台、本地修改去抖 3 秒 / 最多 15 秒、按间隔定时、离开前台时推送没同步的修改，失败段只提示一次）+
  后台 WorkManager 周期任务（workmanager 0.10.10，`max(15, 间隔)` 分钟、需联网）；后台任务在 App 进程里另起 isolate，经 `IsolateNameServer`
  与界面协调（界面在前台 → 跳过；在后台 → 转交界面；不在 → 自己打开数据库、同步、重排提醒），同一时刻只有一方排提醒。设置页「自动同步」开关与
  「同步间隔」（本机设置，与 PC 同一组键）。`flutter test` 102 个通过、`flutter analyze` 零问题。MuMu 实测见 `notes-sync.md` 第 5 节；
  实测四种情形（前台、界面在后台转交、进程被回收后后台 isolate 自己同步并排提醒、之后同一进程再开 App）都通过；已知：App 被划掉后 MuMu（与国产 ROM 一样）不让后台任务拉起进程，要等用户再打开 App
- P4 其余：版本号与 PC 相同（`mobile/scripts/build_release.py` 从 `pc-gpui/Cargo.toml` 取，versionCode = 主×10000 + 次×100 + 修订，
  分包再加 ABI 号 × 1000；「关于」显示 `appBuildName`）；按 ABI 分包（arm64-v8a 27.4MB / armeabi-v7a 24.1MB / x86_64 29.3MB，原合包 78MB）；
  启动图标由 PC 图标生成（`mobile/scripts/gen_launcher_icons.py`：自适应图标 + Android 13 单色层 + 旧版 PNG）；`release.yml` 加
  `build-android`（不碰 Secrets）→ `sign-android`（另一台 runner 只跑签名脚本：Secrets 还原密钥库、apksigner 重新签名、核对证书指纹），
  失败不挡发布；新增 `mobile-ci.yml`；CLAUDE.md、README、`mobile/README.md`、`.trellis/spec/pc-gpui/{release,verification}.md` 补上手机版。
  本机实测：三个包都是正式证书、versionName 3.1.2、versionCode 32102 / 31102 / 34102；模拟 CI 的重新签名（debug → 正式）与"用错密钥直接失败"；
  MuMu 上 versionCode 1 → 34102 覆盖安装、数据保留，桌面图标与「关于 3.1.2」正确。**CI 两个工作流还没在 GitHub 上跑过**（要推分支），
  Secrets 要维护者在仓库设置里添加
- 下一步：推分支跑 `mobile-ci.yml`、配 Secrets → 发版（版本号、发布说明、更新日志）

## 6. 验证

- `pc-gpui/` 下 `cargo test --workspace --locked`、clippy 仍然全绿（core 改动不影响 PC）
- `mobile/rust` 下 `cargo test`；`mobile/` 下 `flutter analyze`、`flutter test`
- 同步互通：本机起测试 WebDAV（数据放在临时目录），PC debug 版用 `MINI_TODO_DATA_DIR` 隔离，双向增删改 + 清单 + 墓碑；**绝不连用户真实的 WebDAV / 数据目录**
