# Mini Todo 手机版（Android 先行）

Flutter 3.50 + flutter_rust_bridge 2.13.0。业务逻辑全部复用 PC 的 `pc-gpui/crates/core`（mini-todo-core），与 PC、cloud 共用同一个
WebDAV 同步文档和同一套合并规则。设计、范围与进度见 `.trellis/tasks/11-29-mobile-flutter/prd.md`，构建的坑见同目录 `notes-build.md`，
界面说明见 `notes-ui.md`，提醒通知见 `notes-reminders.md`，自动同步见 `notes-sync.md`。

## 目录

| 路径 | 内容 |
|---|---|
| `lib/` | 界面（`ui/`）、状态（`state/app_state.dart`）、`TodoRepository`（`data/`，界面与 Rust 绑定之间的一层）、纯 Dart 逻辑（`logic/`） |
| `lib/services/reminder_scheduler.dart` | 提醒通知：core 算触发时刻（`upcoming_reminders`）→ 系统排程（flutter_local_notifications / AlarmManager）；回到 App 时结算已到期的（`settle_due_reminders`，系统弹过的静默推进、没弹过的补弹）；平台抽象 `notification_platform.dart`、本机记录 `reminder_store.dart` |
| `lib/services/auto_sync.dart` | 自动同步（前台）：启动、回到前台、本地修改去抖 3 秒、前台定时、离开前台时推送没同步的修改；失败段只提示一次 |
| `lib/services/background_sync.dart` | 后台周期同步（WorkManager，`max(15, 间隔)` 分钟、需联网）：任务入口 `backgroundSyncDispatcher`；界面在后台时转交界面，界面不在时自己打开数据库、同步、重排提醒 |
| `lib/services/isolate_bridge.dart` | 界面 isolate 与后台任务 isolate 的协调（`IsolateNameServer`）：同一时刻只有一方排提醒 |
| `lib/src/rust/` | flutter_rust_bridge 生成的绑定（不要手改） |
| `lib/main_smoke.dart` | 冒烟入口：打开数据库、读数据、拉节假日（验证 Android 上的 rustls / 网络权限） |
| `rust/` | 桥接 crate `mini_todo_mobile`（独立 Cargo 工程，path 依赖 core；`Cargo.lock` 与 pc-gpui 保持同版本，不要随手 `cargo update`） |
| `rust/examples/peer.rs` | 同步互通测试里宿主机上的"另一台设备"（同一套 core） |
| `rust_builder/` | cargokit：gradle 构建时按 ABI 编译 `rust/`（`run_build_tool.cmd` 已修成会把 Rust 编译失败的退出码带出来） |
| `integration_test/` | 设备上的同步互通测试，`run_sync_interop.py` 编排（只连测试用的 WebDAV） |
| `test/` | widget / 逻辑测试（假 Repository，不需要 Rust 动态库） |

## 常用命令（在 `mobile/` 下）

```bash
flutter analyze
flutter test
flutter_rust_bridge_codegen generate          # 改了 rust/src/api/** 之后重新生成 lib/src/rust/
flutter build apk --debug --target-platform android-x64   # 模拟器（x86_64）
flutter run -d <设备>                          # 例如 MuMu 的 127.0.0.1:16416
flutter run -d <设备> -t lib/main_smoke.dart   # 冒烟入口

# rust/ 下
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

Windows 上需要：Flutter SDK、Android SDK + NDK（版本 = Flutter 的默认 `ndkVersion`，SDK 路径不要带空格）、Rust 的
`x86_64/aarch64/armv7-linux-android(eabi)` 目标、`flutter_rust_bridge_codegen 2.13.0`（与 pubspec 里的版本一致）。
`android/local.properties` 是本机生成的，不提交。

## release 签名

- `android/app/build.gradle.kts` 读 `android/key.properties`（**不提交**，模板 `android/key.properties.example`）：有就用正式密钥签 release，
  没有就退回 debug 签名并在构建输出里警告（只能自测，不能对外发布）
- 正式密钥库在维护者本机（不在仓库里），别名 `mini-todo`，PKCS12（密钥口令 = 密钥库口令）。证书 SHA-256 指纹：
  `FF:F5:A7:1A:C7:28:71:20:9D:B9:21:77:2D:4B:7D:F1:F8:E4:55:CB:F7:79:EE:29:23:28:03:13:D2:3F:D0:0A`
  （核对：`apksigner verify --print-certs <apk>`）。**密钥库与口令丢了，已安装的用户就无法再升级**，务必多处备份
- 同一包名换签名的包装不上去（只能卸载重装、丢本机数据）：从 debug 签名的测试包换成正式包时要先卸载
- 打包：`flutter build apk --release` 是三个 ABI 合在一起的大包（约 78MB）；对外发布用 `--split-per-abi` 按 ABI 分包
  （真机主要是 arm64-v8a，老设备 armeabi-v7a，x86_64 只给模拟器）
- CI（待做）：把 `.jks` 的 base64 与口令存成 GitHub Secrets，作业里还原出密钥库和 `key.properties` 再构建

flutter_local_notifications 钉在 22.3.3：23.0 起插件要求 compileSdk 37（Android SDK 需要装 platform 37）。通知相关的清单权限
（POST_NOTIFICATIONS / RECEIVE_BOOT_COMPLETED / SCHEDULE_EXACT_ALARM）、接收器与 core library desugaring 已配好；
**不要**加 `USE_EXACT_ALARM`（应用商店只允许闹钟 / 日历类应用）。模拟"从最近任务划掉"用 `adb shell am stack remove <任务 id>`，
不能用 `am force-stop`（会清掉闹钟）。

workmanager 0.10.10（compileSdk 35）：插件清单自带 `FOREGROUND_SERVICE` / `FOREGROUND_SERVICE_SHORT_SERVICE`（加急任务用，本 App 不用；
都是普通权限，不弹框）。周期任务不能提前强制执行（`cmd jobscheduler run -f` 会被 WorkManager 以"执行早于计划"推迟），手测要等到
下一个周期（登记后第一次会立即执行一次）；WorkManager 的作业在命名空间 `androidx.work.systemjobscheduler` 里，强制执行要带
`-n androidx.work.systemjobscheduler`。
