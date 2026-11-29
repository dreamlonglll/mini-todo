//! 暴露给 Dart 的接口（flutter_rust_bridge 扫描本模块）。改了这里要重新生成绑定：
//! 在 `mobile/` 下执行 `flutter_rust_bridge_codegen generate`。
//!
//! 错误一律是面向用户的中文 `String`（来自 core，与 PC 的提示一致），Dart 侧收到的是异常。

pub mod app;
pub mod calendar;
pub mod lists;
pub mod models;
pub mod reminders;
pub mod sync;
pub mod todos;
