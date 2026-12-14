//! 任务通用上下文：取消标志 + 事件回传（对应 Electron 版的 `send(channel, payload)` 与取消标记）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::Value;

/// 事件发送器：由 Tauri 层注入，负责把 payload 通过 `app.emit(channel, payload)` 推给前端。
pub type Emitter = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// 单个任务运行时需要的上下文。
pub struct JobCtx {
    pub id: String,
    pub cancel: Arc<AtomicBool>,
    pub emit: Emitter,
}

impl JobCtx {
    pub fn new(id: String, emit: Emitter) -> Self {
        JobCtx {
            id,
            cancel: Arc::new(AtomicBool::new(false)),
            emit,
        }
    }

    /// 取消标记（子进程循环里要频繁检查）。
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// 置取消位。
    pub fn mark_cancelled(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// 向前端发事件。
    pub fn send(&self, channel: &str, payload: Value) {
        (self.emit)(channel, payload);
    }
}
