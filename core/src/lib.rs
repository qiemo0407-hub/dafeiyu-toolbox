//! 大肥鱼工具箱 · 业务核心（纯 Rust，无 GUI 依赖，可单测）。
//!
//! 模块划分对齐原 Electron 版的 `lib/*.js`，便于逐项比对行为。

pub mod bili;
pub mod bpm;
pub mod convert;
pub mod decode;
pub mod download_options;
pub mod download_task;
pub mod extract_job;
pub mod ncm;
pub mod store;
pub mod task;
pub mod tools;
pub mod unlock_job;
pub mod win32;
pub mod windows_integration;
pub mod ytdlp;
