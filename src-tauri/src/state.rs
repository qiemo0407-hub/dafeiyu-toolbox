//! Tauri 侧全局状态：设置库、登录态、四个任务队列与各类运行时标志。
//!
//! 对应 Electron 主进程里的 `store / login / tasks / extractJobs / convertJobs / unlockJobs`
//! 以及 `pumpingXxx`、`loginSession` 等模块级变量。

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use dafeiyu_core::bili::LoginState;
use dafeiyu_core::convert::ConvertJob;
use dafeiyu_core::download_task::DownloadTask;
use dafeiyu_core::extract_job::ExtractJob;
use dafeiyu_core::store::{user_data_dir, Store};
use dafeiyu_core::unlock_job::UnlockJob;
use dafeiyu_core::windows_integration::ExternalAction;

pub struct AppState {
    /// settings.json（键值即前端设置项）。
    pub store: Mutex<Store>,
    /// yt-dlp --version 的一次性缓存（对应 JS `cachedYtdlpVersion`）。
    pub ytdlp_version: Mutex<Option<String>>,
    /// B 站登录态。
    pub login: Mutex<LoginState>,

    // 队列里的任务用 `Arc` 包一层：pump 时需要「先把任务取出锁外，再 start」，
    // 否则 start 里的同步事件会在同一线程里重入队列锁造成死锁。
    pub downloads: Mutex<Vec<Arc<DownloadTask>>>,
    pub extracts: Mutex<Vec<ExtractJob>>,
    pub converts: Mutex<Vec<ConvertJob>>,
    pub unlocks: Mutex<Vec<Arc<UnlockJob>>>,

    /// 各队列的 pump 重入标志（对应 JS `pumping / pumpingExtract / ...`）。
    pub pumping_downloads: AtomicBool,
    pub pumping_extract: AtomicBool,
    pub pumping_convert: AtomicBool,
    pub pumping_unlock: AtomicBool,

    /// 扫码登录的会话号；每次 start / cancel 自增，旧轮询线程看到不一致就退出。
    pub login_session: AtomicU64,

    /// 启动参数里带的资源管理器右键动作，等前端就绪后消费。
    pub external_actions: Mutex<Vec<ExternalAction>>,
    /// 上一次读到的剪贴板文本（对应 JS `lastClipboardText`）。
    pub clipboard_last: Mutex<String>,
    /// 前端是否已完成初始化（对应 JS `rendererReady`，shim.js load 后 invoke frontend_ready）。
    pub frontend_ready: AtomicBool,
    /// `--page=` 启动参数指定的落地页，等前端 ready 后 emit `app:navigate`。
    pub pending_page: Mutex<Option<String>>,
}

impl AppState {
    pub fn new() -> Self {
        migrate_legacy_data();
        let store = Store::new(&user_data_dir());
        let login = LoginState::load(&store);
        AppState {
            store: Mutex::new(store),
            ytdlp_version: Mutex::new(None),
            login: Mutex::new(login),
            downloads: Mutex::new(Vec::new()),
            extracts: Mutex::new(Vec::new()),
            converts: Mutex::new(Vec::new()),
            unlocks: Mutex::new(Vec::new()),
            pumping_downloads: AtomicBool::new(false),
            pumping_extract: AtomicBool::new(false),
            pumping_convert: AtomicBool::new(false),
            pumping_unlock: AtomicBool::new(false),
            login_session: AtomicU64::new(0),
            external_actions: Mutex::new(Vec::new()),
            clipboard_last: Mutex::new(String::new()),
            frontend_ready: AtomicBool::new(false),
            pending_page: Mutex::new(None),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// 旧版数据目录迁移：MingSi工具箱 / 初莫工具箱 → 大肥鱼工具箱（失败不阻塞启动）。
fn migrate_legacy_data() {
    let base = match std::env::var("APPDATA") {
        Ok(value) => std::path::PathBuf::from(value),
        Err(_) => return,
    };
    let target = base.join("大肥鱼工具箱");
    if target.exists() {
        return;
    }
    for legacy in ["MingSi工具箱", "初莫工具箱"] {
        let dir = base.join(legacy);
        if dir.exists() {
            let _ = std::fs::rename(&dir, &target);
            return;
        }
    }
}
