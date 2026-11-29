# P1 打通：Android 构建、冒烟、同步互通（记录）

> 2026-11-29。总体设计见 `prd.md`。本文件记录怎么构建 / 跑起来、验证结果、踩过的坑。正式界面在 `mobile/lib/`（另一位负责）。

## 1. 环境

| 项 | 值 |
|---|---|
| Flutter | 3.50.1 stable，`E:\SDK\FlutterSDK`（每个 shell 先把 `E:\SDK\FlutterSDK\bin` 放到 PATH 最前面） |
| Android SDK | **一律用 `E:\SDK\AndroidSdk`**（指向 `C:\Program Files (x86)\Android\android-sdk` 的 junction，避开空格和括号）；`flutter config --android-sdk E:\SDK\AndroidSdk`，`android/local.properties` 的 `sdk.dir` 同 |
| NDK | 28.2.13676358（= Flutter 3.50 的默认 `ndkVersion`） |
| JDK | 21（`JAVA_HOME=C:\Program Files\Android\openjdk\jdk-21.0.8`） |
| Rust | 1.98.1；目标 `aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`（另装了 `i686-linux-android`，见 §5-3，现在已经用不到） |
| frb | flutter_rust_bridge 2.13.0（`mobile/rust/Cargo.toml` 钉 `=2.13.0`，pubspec 同版本），codegen 2.13.0 |
| 设备 | MuMu 模拟器 `127.0.0.1:16416`（Android 15 / API 35，abi `x86_64,arm64-v8a,x86`），Flutter 按 `android-x64` 装。**不要往 T10（192.168.0.118:5555）上装东西** |

## 2. 构建与运行

```powershell
$env:PATH = "E:\SDK\FlutterSDK\bin;" + $env:PATH
cd D:\Git\mini-todo\mobile
flutter build apk --debug -t lib/main_smoke.dart          # → build\app\outputs\flutter-apk\app-debug.apk
flutter run -d 127.0.0.1:16416 -t lib/main_smoke.dart     # 冒烟入口
```

- `lib/main.dart` 由界面那边重写；在它写好之前，默认入口（不带 `-t`）编不过（模板里还引用着已经删掉的 `api/simple.dart`），所以这里都带
  `-t lib/main_smoke.dart`。
- Rust 部分由 cargokit 在 gradle 的 `merge*NativeLibs` 前编：`flutter build apk --debug` 编 armv7 / arm64 / x86_64 三个目标，
  `flutter run` / `flutter test -d <MuMu>` 只编 x86_64。cargo 的目标目录是 `mobile/build/mini_todo_mobile/build/`（在仓库里；
  杀毒的坑见 §5-6）。cargokit 不带 `--locked`，但 `mobile/rust/Cargo.lock` 已与 PC 的锁文件对齐，不会被改。
- 首次全量 `flutter build apk --debug`（当时还多编一个 i686，共四个 Rust 目标；gradle 已热）约 280 秒，去掉 x86 后的增量重编 29 秒；
  APK 约 200MB（debug：三个 ABI 的未 strip `libmini_todo_mobile.so` 8~16MB + `libflutter.so` + Vulkan 校验层）。

## 3. 冒烟（`lib/main_smoke.dart`，只供验证，不是正式界面）

`RustLib.init()` → `getApplicationSupportDirectory()` → `openDatabase` → `loadSnapshot` → `imagesDir` → `lunarDays` → `fetchHolidays(当年)`，
每步结果显示在屏幕上并 `debugPrint('SMOKE …')`。MuMu 上的结果（全新安装）：

```
SMOKE OK   数据目录（150ms）：/data/user/0/com.minitodo.mini_todo/files
SMOKE OK   openDatabase（293ms）：打开前的结构版本 0
SMOKE OK   loadSnapshot（199ms）：清单 1 个（待办清单），待办 0 项，changeSeq 1
SMOKE OK   imagesDir（5ms）：/data/user/0/com.minitodo.mini_todo/files/images
SMOKE OK   lunarDays（9ms）：2026-02-17 春节（二〇二六年正月初一）
SMOKE OK   fetchHolidays(2026)（704ms）：39 天（放假 33 天），第一条 2026-01-01 元旦
SMOKE DONE
```

- `fetchHolidays`：数据目录是新的、没有缓存，拿到 39 天就说明 **Android 上 reqwest + rustls + webpki-roots 走通了 https
  （raw.githubusercontent.com）**；logcat 里没有 `Network fetch failed`。注意宿主机代理是 TUN 模式（模拟器里 `raw.githubusercontent.com`
  解析到 198.18.0.x 的 fake-ip），模拟器的流量经宿主机出去；真机直连 GitHub raw 在国内可能不稳定，会退回本机缓存 / 报错（core 已有的行为）。
- logcat：Rust 日志 tag `mini-todo`（见 §5-4 的修正），没有 panic / FATAL。
- **release 也跑过**（`flutter run --release -d 127.0.0.1:16416 -t lib/main_smoke.dart`，先 `adb uninstall` 清掉数据与节假日缓存）：
  APK 24.9MB（只含 x86_64），七步全部 OK，`fetchHolidays(2026)` 938ms 拿到 39 天——说明 main 清单里的 INTERNET 权限生效
  （release 只合并 main 清单）、release 配置（thin LTO、strip）下 rustls 正常。

## 4. 同步互通（不碰真实数据）

### 4.1 搭建

- 测试 WebDAV：wsgidav 4.4.1 + cheroot（scratchpad 的 venv），根目录在 scratchpad 下的新临时目录，监听 `0.0.0.0:18765`，Basic 认证
  （测试账号，配置文件 `wsgidav.yaml` 里 `simple_dc.user_mapping`）。**没有**连过用户真实的 WebDAV，**没有**动 `%LOCALAPPDATA%\mini-todo`。
- 模拟器访问宿主机：`10.0.2.2` 与 `192.168.0.113` 都通（`adb shell` 里 `nc` 测过），测试用 `10.0.2.2`（不依赖局域网 IP 与防火墙）。
- Rust 的 reqwest 不受 Android「明文 HTTP」网络安全策略限制（那是 Java 网络栈的），`http://` 的 WebDAV 不需要 `usesCleartextTraffic`；
  core 会在日志里警告明文。
- "另一台设备"：`mobile/rust/examples/peer.rs`——在宿主机（Windows 目标）上直接用 core，与 PC 的同步 / 合并 / 墓碑 / DPAPI 代码完全相同；
  数据目录用 `set_app_data_dir` 指到临时目录（只接受空目录或带 `peer-marker.txt` 的目录，防止误开真实数据）；运行时设 `NO_PROXY`，
  访问本机 WebDAV 不走宿主机代理。没有用 PC 的 GUI（`pc-gpui/target/debug/mini-todo.exe`）：要在用户桌面上开窗口、点按钮，peer 走的是同一套 core。
- 手机侧：`mobile/integration_test/sync_interop_test.dart`，数据目录是 App 私有目录下的 `sync-e2e/`（不碰 App 自己的 `data.db`），
  `--dart-define` 传 `SYNC_PHASE` / `WEBDAV_URL` / `WEBDAV_USER` / `WEBDAV_PASSWORD`；两个 phase 之间用 `--no-uninstall` 保留数据。
- 编排：`mobile/integration_test/run_sync_interop.py`（清空测试远端与 peer 目录 → 手机 phase 1 → peer → 手机 phase 2 → peer），
  任何一步失败即停：

```powershell
$env:PATH = "E:\SDK\FlutterSDK\bin;" + $env:PATH
python mobile\integration_test\run_sync_interop.py --password <测试密码> `
  --dav-root <测试 WebDAV 根目录> --peer-dir <peer 临时数据目录>
```

### 4.2 结果（2026-11-29，全部通过）

| 步骤 | 结论 |
|---|---|
| 手机 phase 1：新库（结构版本 0）建「手机清单」、待办 A（手机清单，红色 / 象限 1，描述带 `minitodo-image://` 图片，子任务 A1 带 Markdown 内容、A2 已完成）、B（默认清单）、C（手机清单）；保存同步设置（`hasPassword=true`，读回的明文密码为空）；用已存密码测试连接 true；手动同步 | `pushed`，图片 ↑1；再同步 `noChanges` |
| peer：setup（连接测试 true）→ sync | `Merged`：待办 +3、子任务 +2、清单 +1、图片 ↓1 |
| peer verify-phone | 清单到了（id 不是 1）；A 的归属是手机清单（已知归属 `listId` / `listUpdatedAt` 传过来了）、颜色 / 象限对；图片文件已下载到 peer 的 images；A1 / A2 顺序与完成态、A1 的 Markdown 内容对；B 的归属是**具体的 1**（不是未知）；C 在手机清单 |
| peer mutate → sync | A 改标题、A1 改名；删除 B；新建「PC 清单」+「PC 待办」（带开始时间）+ 子任务；把 C 移到 PC 清单 → `Pushed` |
| 手机 phase 2：同一个库（结构版本 31）手动同步 | `pulled`：待办 +1 ~2 -1（B 的墓碑生效）、子任务 +1 ~1、清单 +1；`localChanged` / `listsChanged` 都是 true |
| 手机 phase 2 检查 | 「PC 清单」到了；B 没了；A 新标题、子任务 [A1 新名, A2]、仍在手机清单；「PC 待办」在 PC 清单、子任务与开始时间对；C 的有效清单变成 PC 清单（字段级归属 LWW） |
| 手机 phase 2 改动 → 上传 | 删除 C、删除子任务 A2、「手机清单」改名、完成「PC 待办」→ `pushed` |
| peer sync → verify-final | `Pulled`：待办 ~1 -1、子任务 -1、清单 ~1；清单改名到了；C 与 A2 被删（墓碑）；PC 待办已完成；B 没有被复活 |

远端 `sync-data.json.gz`：`version` 4.1、`todoLists` 3 条、`tombstones` 3 条（todo B / todo C / subtask A2）、`images` 1 个。

改了 `run_build_tool.cmd` 与 logger 之后整套又跑了一遍（清空远端与 peer 目录重来），结果相同、全部通过（增量构建，总共 45 秒）；
这一次 logcat 里是 `I/mini-todo` 与 core 的 `W/mini-todo: … 使用明文 http:// 连接 WebDAV` 警告，没有 reqwest 的 trace，没有 panic。

测试 WebDAV 用完已停掉；重开：`<scratchpad>\davenv\Scripts\wsgidav.exe -c <scratchpad>\davtest\wsgidav.yaml`（根目录、账号见该文件）。

## 5. 坑与解决

1. **Kotlin 增量编译关不掉缓存**（`:url_launcher_android:compileDebugKotlin` / `:image_picker_android:…`：
   `Could not close incremental caches in D:\…\build\…`）：pub 缓存在 C:、工程在 D:，Kotlin 增量编译跨盘出错。
   `android/gradle.properties` 加 `kotlin.incremental=false`。
2. **release 构建没有 INTERNET 权限**：Flutter 模板只在 debug / profile 清单里声明。已加进 `android/app/src/main/AndroidManifest.xml`
   （WebDAV、节假日都要）；App 名改成 `Mini Todo`。
3. **cargokit 在 debug 下多编一个 `i686-linux-android`**（照抄旧版 Flutter 的 `addFlutterDependencies`）：Flutter 3.50 已经没有 x86 引擎，
   APK 里也不收 x86 的 so，白编一遍 core。`rust_builder/cargokit/gradle/plugin.gradle` 改为 debug 只补 `android-x64`。
4. **Rust 日志 tag 不是 `mini-todo`**：`flutter_rust_bridge::setup_default_user_utils()` 先装了一个没有 tag（以模块路径当 tag）、
   **Trace 级**的 android_logger，之后我们的 `init_once` 成了空操作，logcat 里还刷 `V/reqwest::blocking::wait`。
   `mobile/rust/src/api/app.rs` 的 `init_app` 改为 Android 上先装自己的 logger（tag `mini-todo`、Info）再只调 `setup_backtrace()`，
   其它平台照旧 `setup_default_user_utils()`。修正后 logcat：`I/mini-todo: mini_todo_mobile::state: 数据库已打开：…`。
5. **cargokit 在 Windows 上吞掉 Rust 编译失败**：`rust_builder/cargokit/run_build_tool.cmd` 以 `If %ERRORLEVEL% equ 253 (…)` 结尾，
   build_tool `exit(1)` 后整个 .cmd 仍以 0 退出（单独写了个 .cmd 验证过），gradle 当作成功，打出**没有** `libmini_todo_mobile.so` 的 APK
   （运行时 `dlopen failed: library "libmini_todo_mobile.so" not found`）；增量构建时更糟——jniLibs 里留着上次的 so，悄悄跑旧代码。
   已改为记下退出码、结尾 `exit /b !BUILD_TOOL_EXIT!`；改后 cargo 失败时 gradle 报 `BUILD FAILED`（release 构建实测）。
   顺带：这个 .cmd 原来是 LF 换行，加了几行之后 cmd.exe 解析错位（`'ckage_info.cur' 不是内部或外部命令`）——cmd 对 LF 换行的批处理
   按读缓冲切行会出错。已转成 CRLF、注释保持纯 ASCII，并新增 `rust_builder/cargokit/.gitattributes`（`*.cmd` / `*.bat` `eol=crlf`），
   防止 `core.autocrlf=false` 的检出又变回 LF。
6. **杀毒（卡巴斯基）挡住了 release 构建**：debug 构建（`mobile/build/mini_todo_mobile/build/debug/`、`mobile/rust/target`）一直正常；
   但 release 构建（`flutter run --release` / `flutter build apk --release`）时 `num-traits 0.2.19` 与 `thiserror 2.0.18` 的
   **release** build script 每次都执行不了：`could not execute process …\release\build\num-traits-…\build-script-build (never executed)`，
   `拒绝访问 (os error 5)` / `另一个程序正在使用此文件 (os error 32)`；带哈希的那份 exe 被删掉、只剩硬链接，直接双击运行也是"另一个程序正在使用"。
   目标目录已经在仓库里；删掉这两个目录重编后照样 os error 5。按约定**没有**改杀毒设置。**用户随后在卡巴斯基里加了白名单**，删掉这两个
   目录（`mobile/build/mini_todo_mobile/build/release/build/{num-traits,thiserror}-*`）后 release 构建通过（见 §3）。以后再遇到同样的
   os error 5 / 32：先删对应的 build script 目录再编，仍不行就是杀毒又拦了。
   另：`pc-gpui/target/debug/examples/seed.exe` 只有 1 字节（11-29 13:14），像是同样被处理过，与本次无关，用到时重编。
7. `cargo clippy --target aarch64-linux-android` 在命令行直接跑会因为找不到 `clang.exe` 编不了 C 依赖（SQLite / ring）：要像 cargokit 一样设
   `CC_aarch64-linux-android` / `AR_aarch64-linux-android` / `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER` 指向
   `E:\SDK\AndroidSdk\ndk\28.2.13676358\toolchains\llvm\prebuilt\windows-x86_64\bin\aarch64-linux-android24-clang.cmd` 与 `llvm-ar.exe`。
8. 模拟器里 `flutter test` 默认测完卸载 App（数据清掉）；分阶段的测试要 `--no-uninstall`。

## 6. 门槛（实际输出摘要）

| 命令 | 结果 |
|---|---|
| `mobile/rust`：`cargo fmt --check` | 通过 |
| `mobile/rust`：`cargo clippy --all-targets -- -D warnings` | 通过（含 `examples/peer.rs`）；另 `--target aarch64-linux-android --lib` 也通过 |
| `mobile/rust`：`cargo test` | 6 passed（`form.rs`） |
| `mobile/`：`dart analyze lib/main_smoke.dart integration_test` | No issues found |
| `pc-gpui`：`cargo fmt --all -- --check` | 通过 |
| `pc-gpui`：`cargo clippy --workspace --all-targets --locked -- -D warnings` | 通过 |
| `pc-gpui`：`cargo test --workspace --locked` | app 281 passed、core 390 passed（doctest 全部 ignored），0 failed |

## 7. 本次改动的文件

- `mobile/android/local.properties`：`sdk.dir=E:\\SDK\\AndroidSdk`（本机文件，已被 gitignore）
- `mobile/android/app/src/main/AndroidManifest.xml`：INTERNET 权限；label `Mini Todo`
- `mobile/android/gradle.properties`：`kotlin.incremental=false`
- `mobile/android/.gitignore`：忽略 `/.kotlin/`（Kotlin 守护进程会话文件）
- `mobile/rust_builder/cargokit/gradle/plugin.gradle`：debug 不再编 x86
- `mobile/rust_builder/cargokit/run_build_tool.cmd`：带出 build_tool 的退出码（§5-5），转 CRLF；新增 `mobile/rust_builder/cargokit/.gitattributes`
- `mobile/rust/src/api/app.rs`：`init_app` 的 logger 顺序（只改函数体，接口不变）
- `mobile/rust/Cargo.toml`（+ `Cargo.lock`）：dev-dependency `serde_json = "1"`（与 core 同版本 1.0.149，锁文件只多了依赖关系，没有新版本）
- 新增 `mobile/rust/examples/peer.rs`、`mobile/lib/main_smoke.dart`、`mobile/integration_test/sync_interop_test.dart`、
  `mobile/integration_test/run_sync_interop.py`；删除模板的 `mobile/integration_test/simple_test.dart`（引用已经不存在的 `MyApp` /
  `greet`，界面重写 `main.dart` 后必然编不过）
- 桥接 API：**没有新增、没有改动**（不需要重新 `flutter_rust_bridge_codegen generate`）
- core / pc-gpui：没有改动（沿用已完成的两处）

## 8. 没做完 / 风险

- ~~**待办 / 子任务 id 是各设备自增的**~~ **已修复（同日）**：core 新建待办 / 子任务（含批量导入子任务）改用 `ids::new_id`
  （与 cloud、清单同一算法，撞主键换 id 重试；批量用 `ids::batch_id_generator` 保证同一事务里严格递增），见
  `.trellis/spec/pc-gpui/data-compat.md` §3.2。旧版本设备之间仍可能撞号（已知限制）。手机版做本地通知时注意：时间型 id 放不进 32 位，
  不能直接当 Android 通知 id。
  原记录：两台 PC / 手机在两次同步之间各建一条待办会拿到同一个自增 id，合并时按 LWW 只留一条；这次互通测试是串行的，没有触发。
- 默认入口 `lib/main.dart` 还是模板（等界面那边），`flutter build apk --debug` 不带 `-t` 暂时编不过。
- 只在 MuMu（x86_64）上运行过；arm64 / armv7 的 so 编出来了但没在真机上跑。release 构建见 §5-6。
- https 只验证了 GitHub raw（webpki-roots 内置根证书）；自签名 / 用户自装根证书的 WebDAV 在手机上不认（设计如此，见 prd §2）。
- peer 用的是 PC 的 core（Windows 目标），不是 PC 的 GUI 进程；GUI 层（`crates/app`）不参与同步数据格式，判断为等价。
