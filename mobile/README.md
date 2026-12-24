# Mini Todo 手机版（Android；iOS 预览）

Flutter 3.50 + flutter_rust_bridge 2.13.0。业务逻辑全部复用 PC 的 `pc-gpui/crates/core`（mini-todo-core），与 PC、cloud 共用同一个
WebDAV 同步文档和同一套合并规则。设计、范围与进度见 `.trellis/tasks/11-29-mobile-flutter/prd.md`，构建的坑见同目录 `notes-build.md`，
界面说明见 `notes-ui.md`，提醒通知见 `notes-reminders.md`，自动同步见 `notes-sync.md`。

## 目录

| 路径 | 内容 |
|---|---|
| `lib/` | 界面（`ui/`）、状态（`state/app_state.dart`）、`TodoRepository`（`data/`，界面与 Rust 绑定之间的一层）、纯 Dart 逻辑（`logic/`） |
| `lib/ui/editor/` | 待办详情 / 编辑页与子任务页。页面开着时这条在别处被改了：只读时跟着刷新，点「编辑」先重读，编辑中不动表单；保存只写与加载时不同的字段（规则在 core `todo_form`，与 PC 共用），什么都没改就不写库、直接关闭；编辑中点「完成任务」/「重新打开」时先存下没保存的修改再标，没存成就不标、留在页面里 |
| `lib/services/reminder_scheduler.dart` | 提醒通知：core 算触发时刻（`upcoming_reminders`）→ 系统排程（flutter_local_notifications / AlarmManager）；回到 App 时结算已到期的（`settle_due_reminders`，系统弹过的静默推进、没弹过的补弹）；启动后第一次重排把已经排过的也重新交给系统一遍（「强行停止」会清掉系统闹钟、插件的记录看不出来）；平台抽象 `notification_platform.dart`、本机记录 `reminder_store.dart` |
| `lib/services/auto_sync.dart` | 自动同步（前台）：启动、回到前台、本地修改去抖 3 秒、前台定时、离开前台时推送没同步的修改；失败段只提示一次 |
| `lib/services/background_sync.dart` | 后台周期同步（WorkManager，`max(15, 间隔)` 分钟、需联网）：任务入口 `backgroundSyncDispatcher`；界面在后台时转交界面，界面不在时自己打开数据库、同步、重排提醒 |
| `lib/services/isolate_bridge.dart` | 界面 isolate 与后台任务 isolate 的协调（`IsolateNameServer`）：同一时刻只有一方排提醒 |
| `lib/services/app_updater.dart` | 应用内更新：启动静默检查 / 设置页手动检查（列 GitHub `/releases`，取带 APK 的最新正式版）、按设备 ABI 匹配 APK、流式下载并核对 `SHA256SUMS.txt`、调起系统安装器（平台桥接 `update_installer.dart`、纯逻辑 `logic/update_logic.dart`、界面 `ui/settings/update_settings.dart`） |
| `lib/src/rust/` | flutter_rust_bridge 生成的绑定（不要手改） |
| `lib/main_smoke.dart` | 冒烟入口：打开数据库、读数据、拉节假日（验证 Android 上的 rustls / 网络权限） |
| `rust/` | 桥接 crate `mini_todo_mobile`（独立 Cargo 工程，path 依赖 core；`Cargo.lock` 与 pc-gpui 保持同版本，不要随手 `cargo update`） |
| `rust/examples/peer.rs` | 同步互通测试里宿主机上的"另一台设备"（同一套 core） |
| `rust_builder/` | cargokit：gradle 构建时按 ABI 编译 `rust/`（`run_build_tool.cmd` 已修成会把 Rust 编译失败的退出码带出来）；iOS 经 CocoaPods（`ios/mini_todo_mobile.podspec`） |
| `ios/` | iOS 工程（预览，见文末「iOS」）：`Podfile`、`Runner/AppDelegate.swift`（通知代理、后台刷新任务）、`Runner/Info.plist` |
| `integration_test/` | 设备上的同步互通测试，`run_sync_interop.py` 编排（只连测试用的 WebDAV）；`app_smoke_test.dart` 启动冒烟（CI 在 iOS 模拟器上跑） |
| `test/` | widget / 逻辑测试（假 Repository，不需要 Rust 动态库） |
| `scripts/build_release.py` | 发版构建（本机与 CI 共用）：版本号取自 `mobile/VERSION`、按 ABI 分包、核对正式证书；CI 的重新签名也是它；`--platform ios` 出不签名的 IPA |
| `VERSION` | 手机版版本号（唯一来源，与 PC 分开发布，tag `mobile-v<版本>`） |
| `scripts/gen_launcher_icons.py` | 从 PC 图标生成启动图标（自适应图标 + Android 13 单色层 + 旧版 PNG），改了 PC 图标后重跑 |

## 常用命令（在 `mobile/` 下）

```bash
flutter analyze
flutter test
flutter_rust_bridge_codegen generate          # 改了 rust/src/api/** 之后重新生成 lib/src/rust/
flutter build apk --debug --target-platform android-x64   # 模拟器（x86_64）
flutter run -d <设备>                          # 例如 MuMu 的 127.0.0.1:16416
flutter run -d <设备> -t lib/main_smoke.dart   # 冒烟入口

# rust/ 下
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked

# 仓库根目录
python mobile/scripts/build_release.py --require-release-key   # 发版包 → dist/mini-todo_<版本>_android-<abi>.apk
python mobile/scripts/build_release.py --abi x86_64            # 只打模拟器用的（有 key.properties 就是正式签名）
python mobile/scripts/gen_launcher_icons.py                    # 重新生成启动图标
```

`flutter` 不在 PATH 时给 `build_release.py` 设环境变量 `FLUTTER`（如 `E:/SDK/FlutterSDK/bin/flutter.bat`）。`rust/Cargo.lock` 与
pc-gpui 的锁文件保持同版本：core 的依赖变了要同步更新它（CI 一律 `--locked`）。

## 版本号与发布

手机版与 PC **分开发布**：版本号唯一来源是 `mobile/VERSION`（一行，如 `3.2.2`），tag 是 `mobile-v<版本>`，由
`.github/workflows/release-mobile.yml` 构建三个 APK 与一个不签名的 IPA（PC 与 cloud 不动）。**每个手机版都必须同时带 APK 与 IPA**。
3.2.1 及以前与 PC 同一个版本号、同一个 `v*` tag 发布过，所以**版本号只能从 3.2.1 往上走**（versionCode 变小的包装不上去）。只发手机版：

1. 改 `mobile/VERSION`，写发布说明 `.github/release-notes/mobile-v<版本>.md`（含 iOS 段落：IPA 不签名、要用 AltStore / Sideloadly 等自己签名安装、
   免费 Apple ID 7 天过期、未经真机验收），提交推 main（等 `Mobile CI` 绿，含 ios 作业）
2. `git tag mobile-v<版本> && git push origin mobile-v<版本>` → `Release (mobile)` 运行；release 一律**不标 Latest**
   （Latest 留给 PC：已装的 PC 只看 `/releases/latest`），版本号含 `-` 时标 pre-release
3. APK 构建 / 签名或 IPA 构建任一失败，release 都停在 draft：在该次运行上 Re-run failed jobs（连同 publish 重跑并转正）。
   `gh workflow run "Release (mobile)" -f tag=mobile-v<版本>` 只给已转正的 release 补建 / 覆盖资产，不会把 draft 转正

应用内更新列 GitHub 的 `/releases`，在带 APK 的正式版里取版本号最大的（`mobile-v*` 去掉前缀再比较，旧的 `v*` 同发 release 也算），
不看 Latest。⚠️ 3.2.1 的手机版还在查 `/releases/latest`，看不到 `mobile-v*` 的发布：这些用户要从 Release 页手动装一次新版，之后就能应用内升级。

`build_release.py` 传 `--build-name <版本> --build-number <主×10000 + 次×100 + 修订>`（次、修订都 < 100；预发布与正式版同号），
按 ABI 分包时 Flutter 再加 ABI 号 × 1000（armeabi-v7a 31102、arm64-v8a 32102、x86_64 34102 这样）。`pubspec.yaml` 的
`version: 0.0.0+1` 只用于开发构建；「设置 → 关于」显示的是构建时的版本（`appBuildName`），并支持检查更新、下载匹配本机 ABI 的 APK（校验 `SHA256SUMS.txt` 后经 `FileProvider` 调起系统安装器升级，使用 `REQUEST_INSTALL_PACKAGES` 权限；开发构建跳过启动自动检查，手动点「检查更新」仍可测试）。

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
- 打包：一律用 `scripts/build_release.py`（按 ABI 分包：arm64-v8a 约 27MB、armeabi-v7a 约 24MB、x86_64 约 29MB；
  真机主要是 arm64-v8a，老设备 armeabi-v7a，x86_64 只给模拟器）。直接 `flutter build apk --release` 是三个 ABI 的合包（约 78MB），
  版本号也是开发用的 0.0.0
- CI（`.github/workflows/release-mobile.yml`）：`build-android` 不碰任何 Secrets（构建期会执行几百个依赖的构建脚本），打出 debug 签名的包；
  `sign-android` 在另一台 runner 上只跑 `build_release.py --sign-only`（apksigner 重新签名 + 核对证书指纹）再上传到 Release。
  密钥放在仓库的**环境** `android-release` 里（`sign-android` 声明了 `environment: android-release`）：Settings → Environments →
  `android-release`，"Deployment branches and tags" 选 Selected branches and tags，只放行分支 `main`（手动补建用）与 tag `mobile-v*`
  （`v*` 是与 PC 同发时期留下的，可以保留），这样别的分支上的工作流拿不到正式密钥。没放行 `mobile-v*` 时 `sign-android` 直接被环境拒绝。
  环境里添加两个 Environment secret：
  - `ANDROID_KEYSTORE_BASE64`：密钥库文件的 base64（单行）。Windows PowerShell：
    `[Convert]::ToBase64String([IO.File]::ReadAllBytes('E:\keys\mini-todo-release.jks')) | Set-Clipboard`
  - `ANDROID_KEYSTORE_PASSWORD`：密钥库口令（= 密钥口令）

  没配或配错时 `sign-android` 失败、release 停在 draft，配好后在该次运行上 Re-run failed jobs，或 workflow_dispatch（`tag=mobile-v<版本>`）补建

flutter_local_notifications 钉在 22.3.3：23.0 起插件要求 compileSdk 37（Android SDK 需要装 platform 37）。通知相关的清单权限
（POST_NOTIFICATIONS / RECEIVE_BOOT_COMPLETED / SCHEDULE_EXACT_ALARM）、接收器与 core library desugaring 已配好；
**不要**加 `USE_EXACT_ALARM`（应用商店只允许闹钟 / 日历类应用）。模拟"从最近任务划掉"用 `adb shell am stack remove <任务 id>`，
不能用 `am force-stop`（会清掉闹钟，重新打开 App 才会排回来）。

workmanager 0.10.10（compileSdk 35）：插件清单自带 `FOREGROUND_SERVICE` / `FOREGROUND_SERVICE_SHORT_SERVICE`（加急任务用，本 App 不用；
都是普通权限，不弹框）。周期任务不能提前强制执行（`cmd jobscheduler run -f` 会被 WorkManager 以"执行早于计划"推迟），手测要等到
下一个周期（登记后第一次会立即执行一次）；WorkManager 的作业在命名空间 `androidx.work.systemjobscheduler` 里，强制执行要带
`-n androidx.work.systemjobscheduler`。构建时 Flutter 会警告 workmanager_android 还在用 Kotlin Gradle 插件（"Future versions of Flutter will
fail…"）：现在能编，升级 Flutter 前先看插件有没有迁到 Built-in Kotlin。

## iOS（预览：不签名的 IPA）

同一套 Flutter 工程，iOS 只出**不签名**的 `mini-todo_<版本>_ios-unsigned.ipa`：没有 Apple 开发者账号，不上 App Store / TestFlight，
用户用 AltStore、Sideloadly 等工具以自己的 Apple ID 签名安装（免费 Apple ID 签的包 7 天后要重签）。维护者没有 Mac / iPhone，
**只在 CI 的 macOS runner 上编译、并在 iOS 模拟器上跑启动冒烟**，真机上的通知、后台刷新、相册选图都没验证过。

- 构建（只能在 macOS 上，需要 **Xcode 26**（workmanager_apple 0.9.11 用到 iOS 26 SDK 的 `BGContinuedProcessingTask`，Xcode 16 编不过；
  CI 用 `macos-26` runner）、CocoaPods、Rust 的 `aarch64-apple-ios` 目标）：仓库根目录 `python3 mobile/scripts/build_release.py --platform ios`。
  脚本跑 `flutter build ios --release --no-codesign`，核对 Info.plist 的版本号（`CFBundleShortVersionString` = 版本号的数字部分，
  `CFBundleVersion` = 与 Android 相同的 versionCode）以及 `mini_todo_mobile.framework` 导出了 flutter_rust_bridge 的入口符号，再把
  `Payload/Runner.app` 打成 IPA
- Rust 集成：`rust/Cargo.toml` 的 crate-type 是 `cdylib`（Android 的 .so）+ `staticlib`（iOS）。`rust_builder/ios/mini_todo_mobile.podspec`
  只有 CocoaPods 形式：其它插件走 Swift Package Manager（Flutter 默认），这一个经 `ios/Podfile`（`use_frameworks!`）成为 `mini_todo_mobile.framework`，
  cargokit 编出的 `.a` 用 `-force_load` 链进去（staticlib 不带 Rust 依赖要的系统框架，podspec 手动加 `-framework CoreFoundation`，
  给 chrono 的 iana-time-zone 用；Rust 依赖新引入别的框架时链接会报 Undefined symbols，照样加），frb 运行时按 `mini_todo_mobile.framework/mini_todo_mobile` 打开。第一次在 Mac 上构建时
  CocoaPods 会改 `Runner.xcodeproj`（加 Pods 的构建阶段），这些改动可以提交
- 最低 iOS 15（`ios/Podfile`、Runner 工程、podspec 三处一致）；bundle id `com.minitodo.miniTodo`（自签工具通常会换成签名者自己的前缀，
  数据在 App 沙箱里，换 bundle id 等于新装）
- 与 Android 的差异：
  - 提醒：`UNUserNotificationCenter` 的日历触发器，App 不在也按时弹（最多挂 64 条，调度器只排 60 条）；没有"精确闹钟"，设置页不显示那一项和
    国产 ROM 的提示。前台显示与点击回调靠 `ios/Runner/AppDelegate.swift` 设的通知代理；授权框仍是第一次有带提醒的待办时才弹
  - 后台同步：workmanager 在 iOS 上是 `BGAppRefreshTask`，任务标识 `mini_todo.sync`（`Info.plist` 的 `BGTaskSchedulerPermittedIdentifiers`、
    `AppDelegate.swift`、`lib/services/background_sync.dart` 三处一致），间隔只是最早开始时间，何时执行全由 iOS 决定（可能很久一次；
    「后台 App 刷新」关掉就不执行）。模拟器上不执行
  - 没有应用内更新（`main.dart` 在非 Android 上不建 `AppUpdateController`，「关于」只显示版本号）
  - WebDAV 走 Rust 的 rustls（不经 NSURLSession），App Transport Security 管不到，`http://` 的 WebDAV 也能连
- CI：`mobile-ci.yml` 的 `ios` 作业打 IPA（产物 `mini-todo-ios-unsigned-ipa`），再挑最新 iOS 运行时的一台 iPhone 模拟器跑
  `flutter test integration_test/app_smoke_test.dart`（真实启动路径 → 经 Rust 建一条待办并等首页显示 → 通知插件的 iOS 初始化）；
  `release-mobile.yml` 的 `build-ios` 把 IPA 传到 Release，它失败时 release 停在 draft（每个手机版都必须带 IPA）
