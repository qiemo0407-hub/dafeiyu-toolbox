#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! 大肥鱼工具箱 · Tauri 2 主进程。
//!
//! 移植自 Electron 版 `main.js`：窗口 / 托盘 / 单实例 / 剪贴板监控 / 右键动作 /
//! 各队列 IPC 编排。业务细节都在 `core/`，这里只做装配。

mod commands;
mod jobs;
mod state;
mod sys_cmds;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dafeiyu_core::tools;
use dafeiyu_core::win32;
use dafeiyu_core::windows_integration::{
    apply_context_menus, parse_external_actions, parse_page_arg,
};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use state::AppState;

const ICON_PNG: &[u8] = include_bytes!("../../ui/assets/AppIcon.png");
const TRAY_TOOLTIP: &str = "大肥鱼工具箱 3.2.1";

/// 显示并聚焦主窗口（`showWindow`）。
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// `main.js` 的 `pump()`（供设置变更后立即生效）。
pub fn pump_downloads(app: &AppHandle) {
    jobs::pump_downloads(app);
}

/// WebView2 在进程启动早期读取缓存目录配置。若旧的默认 profile 被占用或
/// 残留锁，创建 WebView 会让应用直接 panic。因此未显式指定目录时，先用
/// 独立目录重启自身，再由子进程创建 GUI。父进程短暂观察子进程，启动失败
/// 时换一个新的缓存目录重试一次，避免一次异常退出后永久无法启动。
fn spawn_webview_child(exe: &Path, profile: &Path) -> bool {
    let Ok(mut child) = Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env("WEBVIEW2_USER_DATA_FOLDER", profile)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() >= deadline => return true,
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => return true,
        }
    }
}

fn relaunch_with_webview_profile() -> bool {
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let root = PathBuf::from(local_app_data).join("DafeiyuToolbox");
    let profile = root.join("WebView2");
    if spawn_webview_child(&exe, &profile) {
        return true;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or_default();
    let stale = root.join(format!("WebView2.stale-{stamp}"));
    let retry_profile = if std::fs::rename(&profile, &stale).is_ok() {
        profile
    } else {
        root.join(format!("WebView2-{stamp}"))
    };
    spawn_webview_child(&exe, &retry_profile)
}

fn main() {
    if relaunch_with_webview_profile() {
        return;
    }
    tauri::Builder::default()
        // 单实例锁（对齐 main.js 的 requestSingleInstanceLock）：
        // 第二实例不建窗口，唤起已有实例的主窗口后自行退出。须最先注册，
        // 让它在其他插件/窗口创建前就拿到互斥体。
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // Electron 版 second-instance：解析 argv 里的右键动作并入队，唤窗后处理。
            // process_external_actions 内部有 ready 判断（对齐 JS 的 rendererReady 守卫），
            // 前端未就绪时动作留 pending，等 frontend_ready 命令或兜底线程消费。
            {
                let st = app.state::<AppState>();
                let mut pending = st
                    .external_actions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                pending.extend(parse_external_actions(&args));
            }
            show_main_window(app);
            jobs::process_external_actions(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .setup(|app| {
            let handle = app.handle().clone();
            prepare_store(&handle);
            apply_window_icon(&handle);
            if let Err(error) = setup_tray(&handle) {
                eprintln!("托盘创建失败：{error}");
            }

            // 启动参数里的资源管理器右键动作先存着，等前端就绪再执行。
            let argv: Vec<String> = std::env::args().collect();
            {
                let st = handle.state::<AppState>();
                let mut pending = st
                    .external_actions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                pending.extend(parse_external_actions(&argv));
                // `--page=xxx` 直达指定功能页（对应 Electron 版 loadFile 的 ?page= 查询参数），
                // 等 ready 后 emit app:navigate（renderer.js 已监听该通道）。
                if let Some(page) = parse_page_arg(&argv) {
                    *st.pending_page.lock().unwrap_or_else(|e| e.into_inner()) = Some(page);
                }
            }

            start_background_tasks(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let st = window.state::<AppState>();
                if sys_cmds::setting_bool(&st, "minimizeToTray", false) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            // 设置 / 环境 / 对话框 / 外壳 / 外观 / 文档 / 快捷方式
            sys_cmds::settings_get,
            sys_cmds::settings_set,
            sys_cmds::env_info,
            sys_cmds::dialog_select_dir,
            sys_cmds::dialog_select_files,
            sys_cmds::shell_open_path,
            sys_cmds::shell_show_in_folder,
            sys_cmds::download_open_folder,
            sys_cmds::download_dir_stats,
            sys_cmds::appearance_get,
            sys_cmds::appearance_choose,
            sys_cmds::appearance_clear,
            sys_cmds::docs_tech,
            sys_cmds::desktop_create_shortcut,
            // 解析
            commands::probe,
            commands::probe_batch,
            // 下载
            commands::download_start,
            commands::download_batch,
            commands::download_cancel,
            commands::download_cancel_all,
            commands::download_retry,
            commands::download_remove,
            commands::download_clear_finished,
            commands::download_log,
            commands::download_recent,
            // 登录
            commands::login_start,
            commands::login_cancel,
            commands::login_logout,
            commands::login_status,
            // 提取
            commands::extract_add_files,
            commands::extract_start,
            commands::extract_cancel,
            commands::extract_retry,
            commands::extract_remove,
            commands::extract_clear_finished,
            // 转换
            commands::convert_matrix,
            commands::convert_start,
            commands::convert_cancel,
            commands::convert_remove,
            commands::convert_clear_finished,
            // 解锁
            commands::unlock_add_files,
            commands::unlock_start,
            commands::unlock_cancel,
            commands::unlock_retry,
            commands::unlock_remove,
            commands::unlock_clear_finished,
            // BPM
            commands::bpm_detect,
            // 前端就绪上报（替代右键动作的 1.5 秒盲等）
            commands::frontend_ready,
            // UP 主批量下载
            commands::uploader_saved,
            commands::uploader_detail,
            commands::uploader_list,
        ])
        .run(tauri::generate_context!())
        .expect("大肥鱼工具箱启动失败");
}

/// 首次启动写入默认目录（对应 main.js `whenReady` 里的两行 `store.set`）。
fn prepare_store(app: &AppHandle) {
    let st = app.state::<AppState>();
    let mut store = st.store.lock().unwrap_or_else(|e| e.into_inner());
    if empty_or_missing(store.get("downloadDir")) {
        store.set("downloadDir", json!(sys_cmds::default_download_dir()));
    }
    if empty_or_missing(store.get("extractOutputDir")) {
        let dir = store
            .get("downloadDir")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        store.set("extractOutputDir", json!(dir));
    }
}

fn empty_or_missing(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        _ => false,
    }
}

fn apply_window_icon(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if let Ok(image) = tauri::image::Image::from_bytes(ICON_PNG) {
            let _ = window.set_icon(image);
        }
    }
}

/// 托盘：显示主窗口 / 退出（对应 JS `ensureTray`）。
fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};

    let show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let icon = tauri::image::Image::from_bytes(ICON_PNG)?;

    tauri::tray::TrayIconBuilder::new()
        .icon(icon)
        .tooltip(TRAY_TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id: &str = event.id().as_ref();
            match id {
                "show" => show_main_window(app),
                "quit" => app.exit(0),
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::Click {
                button: tauri::tray::MouseButton::Left,
                button_state: tauri::tray::MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn start_background_tasks(app: &AppHandle) {
    // 1) yt-dlp 版本缓存（对应 `env:info` 里一次性执行的 `yt-dlp --version`）。
    {
        let handle = app.clone();
        thread::spawn(move || {
            let Some(path) = tools::locate("yt-dlp") else {
                return;
            };
            let Some(version) = dafeiyu_core::ytdlp::version(&path) else {
                return;
            };
            let st = handle.state::<AppState>();
            *st.ytdlp_version.lock().unwrap_or_else(|e| e.into_inner()) = Some(version);
        });
    }

    // 2) 便携版移动位置后，刷新右键菜单里记录的 exe 路径。
    {
        let handle = app.clone();
        thread::spawn(move || {
            let (extract, convert) = {
                let st = handle.state::<AppState>();
                (
                    sys_cmds::setting_bool(&st, "contextExtract", false),
                    sys_cmds::setting_bool(&st, "contextConvertMp4", false),
                )
            };
            if !extract && !convert {
                return;
            }
            let exe = std::env::current_exe()
                .map(|path| path.to_string_lossy().to_string())
                .unwrap_or_default();
            let _ = apply_context_menus(extract, convert, &exe);
        });
    }

    // 3) 右键动作 / --page 跳转：正常由前端 ready（frontend_ready 命令）触发；
    //    这里是 3 秒兜底（前端异常时不丢右键动作）。
    jobs::schedule_external_actions(app, 3000);

    // 4) 最小化到托盘：Tauri 没有 minimize 事件，用 600ms 心跳观察窗口状态。
    {
        let handle = app.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_millis(600));
            let Some(window) = handle.get_webview_window("main") else {
                continue;
            };
            let enabled = {
                let st = handle.state::<AppState>();
                sys_cmds::setting_bool(&st, "minimizeToTray", false)
            };
            if enabled && window.is_minimized().unwrap_or(false) {
                let _ = window.hide();
            }
        });
    }

    // 5) 剪贴板监控。
    start_clipboard_monitor(app.clone());
}

/// 剪贴板监控：Win32 API 直接读取（原版常驻 PowerShell，每 600ms 起一次输出）。
fn start_clipboard_monitor(app: AppHandle) {
    thread::spawn(move || loop {
        {
            let st = app.state::<AppState>();
            if !sys_cmds::setting_bool(&st, "clipboardMonitor", true) {
                thread::sleep(Duration::from_millis(600));
                continue;
            }
        }
        if let Some(text) = win32::clipboard_text() {
            // 原版 PowerShell 对超长文本截断到 200000 字符，保持一致。
            let text: String = text.chars().take(200_000).collect();
            let st = app.state::<AppState>();
            handle_clipboard_text(&st, &app, &text);
        }
        thread::sleep(Duration::from_millis(600));
    });
}

/// 对应 main.js 里每 600ms 的剪贴板回调。
fn handle_clipboard_text(st: &AppState, app: &AppHandle, raw: &str) {
    let text = raw.trim().to_string();
    {
        let mut last = st.clipboard_last.lock().unwrap_or_else(|e| e.into_inner());
        if *last == text {
            return;
        }
        *last = text.clone();
    }
    if text.chars().count() <= 6 {
        return;
    }
    let lower = text.to_lowercase();
    let is_bili = lower.contains("bilibili.com")
        || lower.contains("b23.tv")
        || starts_with_bv(&lower)
        || starts_with_av(&lower);
    if !is_bili {
        return;
    }
    let _ = app.emit(
        "clipboard:media",
        json!({ "text": text, "site": "bilibili" }),
    );
    if sys_cmds::setting_bool(st, "autoProbeClipboard", false) {
        show_main_window(app);
    }
}

fn starts_with_bv(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    bytes.len() > 2 && lower.starts_with("bv") && bytes[2].is_ascii_alphanumeric()
}

fn starts_with_av(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    bytes.len() > 2 && lower.starts_with("av") && bytes[2].is_ascii_digit()
}
