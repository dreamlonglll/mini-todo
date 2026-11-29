# Mini Todo 手机版（Android 先行）

Flutter 3.50 + flutter_rust_bridge 2.13.0。业务逻辑全部复用 PC 的 `pc-gpui/crates/core`（mini-todo-core），与 PC、cloud 共用同一个
WebDAV 同步文档和同一套合并规则。设计、范围与进度见 `.trellis/tasks/11-29-mobile-flutter/prd.md`，构建的坑见同目录 `notes-build.md`，
界面说明见 `notes-ui.md`。

## 目录

| 路径 | 内容 |
|---|---|
| `lib/` | 界面（`ui/`）、状态（`state/app_state.dart`）、`TodoRepository`（`data/`，界面与 Rust 绑定之间的一层）、纯 Dart 逻辑（`logic/`） |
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
