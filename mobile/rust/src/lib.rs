//! Mini Todo 手机版的 Rust 桥接层。
//!
//! 业务逻辑全部在 `mini-todo-core`（`pc-gpui/crates/core`，path 依赖）；这里只做两件事：
//! - [`api`]：暴露给 Dart 的函数与类型（flutter_rust_bridge 扫描它生成 `mobile/lib/src/rust/`）
//! - [`state`]：进程级数据库单例
//!
//! 除标了 `#[frb(sync)]` 的纯计算函数外，api 函数都是阻塞的，由 flutter_rust_bridge 的线程池执行（不是 tokio），
//! Dart 侧拿到 `Future`；core 的 `reqwest::blocking` 因此可以直接用。

pub mod api;
mod frb_generated;
mod state;
