//! 设置、环境、对话框、外壳与外观等系统级命令（对应 main.js 的 settings/env/dialog/shell/appearance 段）。

use std::path::{Path, PathBuf};

use dafeiyu_core::download_options::{
    clamp_concurrent, clamp_height, translate_filename_template, DEFAULT_FILENAME_TEMPLATE,
};
use dafeiyu_core::tools;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::state::AppState;

pub const BOOL_SETTINGS: [&str; 18] = [
    "useCookies",
    "audioOnly",
    "wholePlaylist",
    "extractSameFolder",
    "stayAfterTask",
    "minimizeToTray",
    "clipboardMonitor",
    "autoProbeClipboard",
    "notifyOnComplete",
    "soundOnComplete",
    "playlistSingleFolder",
    "hidePromotions",
    "contextExtract",
    "contextConvertMp4",
    "unlockRenameByMeta",
    "unlockExportCover",
    "upSkip",
    "upOrganize",
];

/// 视频目录：%USERPROFILE%\Videos（等价 Electron 的 app.getPath("videos")）。
pub fn videos_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Videos")
}

pub fn default_download_dir() -> String {
    videos_dir()
        .join("大肥鱼工具箱")
        .to_string_lossy()
        .to_string()
}

/// 读取字符串设置。
pub fn setting_string(st: &AppState, key: &str, fallback: &str) -> String {
    let store = st.store.lock().unwrap();
    match store.get(key) {
        Some(Value::String(text)) => text.clone(),
        _ => fallback.to_string(),
    }
}

/// 读取布尔设置。
pub fn setting_bool(st: &AppState, key: &str, fallback: bool) -> bool {
    let store = st.store.lock().unwrap();
    match store.get(key) {
        Some(Value::Bool(v)) => *v,
        _ => fallback,
    }
}

/// 读取数字设置。
pub fn setting_i64(st: &AppState, key: &str, fallback: i64) -> i64 {
    let store = st.store.lock().unwrap();
    match store.get(key) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(fallback),
        _ => fallback,
    }
}

pub fn download_dir(st: &AppState) -> String {
    let fallback = default_download_dir();
    let dir = setting_string(st, "downloadDir", &fallback);
    if dir.is_empty() {
        fallback
    } else {
        dir
    }
}

fn get_raw(st: &AppState, key: &str) -> Value {
    st.store
        .lock()
        .unwrap()
        .get(key)
        .cloned()
        .unwrap_or(Value::Null)
}

/// 前端需要的完整设置快照。
pub fn settings_snapshot(st: &AppState) -> Value {
    let audio_format = {
        let primary = get_raw(st, "downloadAudioFormat");
        if primary.is_null() {
            let legacy = get_raw(st, "audioFormat");
            if legacy.is_null() {
                Value::String("m4a".into())
            } else {
                legacy
            }
        } else {
            primary
        }
    };
    let theme = match get_raw(st, "theme") {
        Value::String(text) if text == "dark" => "dark",
        _ => "light",
    };
    let download_audio_format = audio_format.clone();
    json!({
        "theme": theme,
        "upStrategy":match setting_string(st,"upStrategy","first").as_str(){"zh"=>"zh","all"=>"all","manual"=>"manual",_=>"first"},
        "upView":match setting_string(st,"upView","last").as_str(){"tiles"=>"tiles","rows"=>"rows",_=>"last"},
        "upSkip":setting_bool(st,"upSkip",true),"upOrganize":setting_bool(st,"upOrganize",false),
        "downloadDir": download_dir(st),
        "useCookies": setting_bool(st, "useCookies", false),
        "cookieBrowser": setting_string(st, "cookieBrowser", "chrome"),
        "maxConcurrent": clamp_concurrent(setting_i64(st, "maxConcurrent", 2)),
        "newTaskPosition": setting_string(st, "newTaskPosition", "last"),
        "downloadRateLimitKB": setting_i64(st, "downloadRateLimitKB", 0),
        "maxHeight": clamp_height(setting_i64(st, "maxHeight", 2160)),
        "audioOnly": setting_bool(st, "audioOnly", false),
        "wholePlaylist": setting_bool(st, "wholePlaylist", true),
        "audioFormat": audio_format,
        "downloadAudioFormat": download_audio_format,
        "filenameTemplate": setting_string(st, "filenameTemplate", DEFAULT_FILENAME_TEMPLATE),
        "playlistSingleFolder": setting_bool(st, "playlistSingleFolder", false),
        "selectedHeight": clamp_height(if setting_i64(st, "selectedHeight", 1080) == 0 { 1080 } else { setting_i64(st, "selectedHeight", 1080) }),
        "extractSameFolder": setting_bool(st, "extractSameFolder", true),
        "extractOutputDir": setting_string(st, "extractOutputDir", ""),
        "extractFormat": setting_string(st, "extractFormat", "m4a"),
        "stayAfterTask": setting_bool(st, "stayAfterTask", true),
        "minimizeToTray": setting_bool(st, "minimizeToTray", false),
        "clipboardMonitor": setting_bool(st, "clipboardMonitor", true),
        "autoProbeClipboard": setting_bool(st, "autoProbeClipboard", false),
        "notifyOnComplete": setting_bool(st, "notifyOnComplete", false),
        "soundOnComplete": setting_bool(st, "soundOnComplete", false),
        "hidePromotions": setting_bool(st, "hidePromotions", false),
        "contextExtract": setting_bool(st, "contextExtract", false),
        "contextConvertMp4": setting_bool(st, "contextConvertMp4", false),
        "unlockRenameByMeta": setting_bool(st, "unlockRenameByMeta", true),
        "unlockExportCover": setting_bool(st, "unlockExportCover", false),
        "unlockOutputDir": setting_string(st, "unlockOutputDir", ""),
        "backgroundOverlay": setting_i64(st, "backgroundOverlay", 20).clamp(0, 100),
        "cardBlur": setting_i64(st, "cardBlur", 10).clamp(0, 24),
        "backgroundImageName": get_raw(st, "backgroundImageName"),
    })
}

#[tauri::command]
pub fn settings_get(st: State<AppState>) -> Value {
    settings_snapshot(&st)
}

/// 应用设置补丁（字段白名单与裁剪规则照抄 JS）。
pub fn apply_settings_patch(st: &AppState, patch: &Value) -> Value {
    let map = match patch.as_object() {
        Some(map) => map.clone(),
        None => Map::new(),
    };
    let mut store = st.store.lock().unwrap();
    let mut changes = Map::new();
    for (key, value) in &map {
        let key_name = key.as_str();
        if key == "upView" || key == "upStrategy" {
            let valid = if key == "upView" {
                matches!(value.as_str(), Some("last" | "tiles" | "rows"))
            } else {
                matches!(value.as_str(), Some("first" | "zh" | "all" | "manual"))
            };
            if !valid {
                return json!({"ok":false,"error":"批量下载选项无效"});
            }
            changes.insert(key.clone(), value.clone());
        } else if BOOL_SETTINGS.contains(&key_name) {
            if !value.is_boolean() {
                return json!({"ok":false,"error":"开关值无效"});
            }
            changes.insert(key.clone(), Value::Bool(value.as_bool().unwrap_or(false)));
        } else if key == "theme" {
            let theme = if value.as_str() == Some("dark") {
                "dark"
            } else {
                "light"
            };
            changes.insert(key.clone(), Value::String(theme.into()));
        } else if key == "downloadDir"
            || key == "extractOutputDir"
            || key == "cookieBrowser"
            || key == "newTaskPosition"
            || key == "unlockOutputDir"
        {
            let text = value.as_str().unwrap_or("").to_string();
            changes.insert(key.clone(), Value::String(text));
        } else if key == "maxConcurrent" {
            changes.insert(
                key.clone(),
                json!(clamp_concurrent(value.as_i64().unwrap_or(2))),
            );
        } else if key == "maxHeight" {
            changes.insert(
                key.clone(),
                json!(clamp_height(value.as_i64().unwrap_or(2160))),
            );
        } else if key == "selectedHeight" {
            let h = value.as_i64().unwrap_or(1080);
            changes.insert(
                key.clone(),
                json!(clamp_height(if h == 0 { 1080 } else { h })),
            );
        } else if key == "downloadRateLimitKB" {
            let v = value.as_i64().unwrap_or(0).clamp(0, 1048576);
            changes.insert(key.clone(), json!(v));
        } else if key == "backgroundOverlay" {
            changes.insert(
                key.clone(),
                json!(value.as_i64().unwrap_or(0).clamp(0, 100)),
            );
        } else if key == "cardBlur" {
            changes.insert(key.clone(), json!(value.as_i64().unwrap_or(0).clamp(0, 24)));
        } else if key == "audioFormat" || key == "downloadAudioFormat" {
            let format = match value.as_str() {
                Some("original") => "original",
                Some("m4a") => "m4a",
                Some("mp3") => "mp3",
                Some("wav") => "wav",
                _ => "m4a",
            };
            changes.insert("audioFormat".into(), Value::String(format.into()));
            changes.insert("downloadAudioFormat".into(), Value::String(format.into()));
        } else if key == "extractFormat" {
            let format = match value.as_str() {
                Some("flac") => "flac",
                Some("m4a") => "m4a",
                Some("mp3") => "mp3",
                Some("wav") => "wav",
                _ => "m4a",
            };
            changes.insert(key.clone(), Value::String(format.into()));
        } else if key == "filenameTemplate" {
            let text = value.as_str().unwrap_or("").trim().to_string();
            let dir = store
                .get("downloadDir")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if text.is_empty() || translate_filename_template(&dir, &text).is_err() {
                return json!({"ok":false,"error":"文件名模板无效，请检查变量和路径分隔符"});
            }
            changes.insert(key.clone(), Value::String(text));
        } else {
            return json!({"ok":false,"error":format!("不支持的设置：{key}")});
        }
    }
    if let Some(position) = changes.get("newTaskPosition") {
        if !matches!(position.as_str(), Some("first" | "last")) {
            return json!({"ok":false,"error":"队列顺序无效"});
        }
    }
    if let Err(e) = store.try_update(changes) {
        return json!({"ok":false,"error":format!("无法保存设置：{e}")});
    }
    drop(store);
    settings_snapshot(st)
}

#[tauri::command]
pub fn settings_set(st: State<AppState>, app: AppHandle, patch: Value) -> Value {
    let previous_extract = setting_bool(&st, "contextExtract", false);
    let previous_convert = setting_bool(&st, "contextConvertMp4", false);
    let mut snapshot = apply_settings_patch(&st, &patch);
    if snapshot.get("error").is_some() {
        return snapshot;
    }

    if let Some(map) = patch.as_object() {
        if map.contains_key("contextExtract") || map.contains_key("contextConvertMp4") {
            let extract = setting_bool(&st, "contextExtract", false);
            let convert_mp4 = setting_bool(&st, "contextConvertMp4", false);
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Err(error) =
                dafeiyu_core::windows_integration::apply_context_menus(extract, convert_mp4, &exe)
            {
                {
                    let mut store = st.store.lock().unwrap();
                    if let Err(e)=store.try_update(json!({"contextExtract":previous_extract,"contextConvertMp4":previous_convert}).as_object().unwrap().clone()) {return json!({"ok":false,"error":format!("右键菜单未应用：{error}；偏好回滚失败：{e}")});}
                }
                return json!({
                    "ok":false,"error": format!("右键菜单设置失败：{error}"),
                    "settings": settings_snapshot(&st),
                });
            }
        }
        if map.contains_key("minimizeToTray") && !setting_bool(&st, "minimizeToTray", false) {
            crate::show_main_window(&app);
        }
        if map.contains_key("maxConcurrent") {
            crate::pump_downloads(&app);
        }
    }
    let copy = snapshot.clone();
    snapshot["settings"] = copy;
    snapshot["ok"] = json!(true);
    snapshot
}

#[tauri::command]
pub fn env_info(st: State<AppState>) -> Value {
    let ytdlp = tools::locate("yt-dlp").map(|p| p.to_string_lossy().to_string());
    let ffmpeg = tools::locate("ffmpeg").map(|p| p.to_string_lossy().to_string());
    let ready = ytdlp.is_some() && ffmpeg.is_some();
    let cached = st.ytdlp_version.lock().unwrap().clone();
    json!({
        "ytdlp": ytdlp,
        "ffmpeg": ffmpeg,
        "ready": ready,
        "ytdlpVersion": cached,
    })
}

#[tauri::command]
pub fn dialog_select_dir(app: AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .blocking_pick_folder()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

#[tauri::command]
pub fn dialog_select_files(app: AppHandle, filters: Option<Value>) -> Vec<String> {
    let mut dialog = app.dialog().file();
    if let Some(Value::Array(list)) = filters {
        for item in list {
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("文件");
            let exts: Vec<&str> = item
                .get("extensions")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|e| e.as_str()).collect())
                .unwrap_or_default();
            if !exts.is_empty() {
                dialog = dialog.add_filter(name, &exts);
            }
        }
    }
    dialog
        .blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

#[tauri::command]
pub fn shell_open_path(path: String) -> Value {
    match dafeiyu_core::win32::shell_open(&path) {
        true => json!({ "ok": true }),
        false => json!({ "error": format!("无法打开：{path}") }),
    }
}

#[tauri::command]
pub fn shell_show_in_folder(path: String) -> Value {
    let _ = dafeiyu_core::win32::shell_select(&path);
    json!({ "ok": true })
}

#[tauri::command]
pub fn download_open_folder(st: State<AppState>) -> Value {
    let dir = download_dir(&st);
    let _ = std::fs::create_dir_all(&dir);
    let _ = dafeiyu_core::win32::shell_open(&dir);
    json!({ "ok": true })
}

fn background_data(st: &AppState) -> Value {
    let path = setting_string(st, "backgroundImage", "");
    if path.is_empty() || !Path::new(&path).is_file() {
        return json!({ "dataUrl": null, "name": "" });
    }
    let mime = match Path::new(&path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => return json!({ "dataUrl": null, "name": "" }),
    };
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if size > 40 * 1024 * 1024 {
        return json!({ "dataUrl": null, "name": "" });
    }
    match std::fs::read(&path) {
        Ok(bytes) => {
            use base64::Engine;
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            let name = setting_string(st, "backgroundImageName", "");
            json!({ "dataUrl": format!("data:{mime};base64,{encoded}"), "name": name })
        }
        Err(_) => json!({ "dataUrl": null, "name": "" }),
    }
}

#[tauri::command]
pub fn appearance_get(st: State<AppState>) -> Value {
    background_data(&st)
}

#[tauri::command]
pub fn appearance_choose(st: State<AppState>, app: AppHandle) -> Value {
    let picked = app
        .dialog()
        .file()
        .add_filter("图片", &["png", "jpg", "jpeg", "webp"])
        .blocking_pick_file()
        .and_then(|p| p.into_path().ok());
    let source = match picked {
        Some(path) => path,
        None => return json!({ "canceled": true }),
    };
    let size = std::fs::metadata(&source).map(|m| m.len()).unwrap_or(0);
    if size > 40 * 1024 * 1024 {
        return json!({ "error": "背景图片不能超过 40 MB" });
    }
    let ext = source
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let user_data = dafeiyu_core::store::user_data_dir();
    let target = user_data.join(format!("background-image.{ext}"));
    let old = setting_string(&st, "backgroundImage", "");
    if std::fs::create_dir_all(&user_data).is_err() || std::fs::copy(&source, &target).is_err() {
        return json!({ "error": "背景图片保存失败" });
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    {
        let mut store = st.store.lock().unwrap();
        store.set(
            "backgroundImage",
            Value::String(target.to_string_lossy().to_string()),
        );
        store.set("backgroundImageName", Value::String(name));
    }
    if !old.is_empty() && old != target.to_string_lossy() {
        let _ = std::fs::remove_file(&old);
    }
    let mut value = background_data(&st);
    if let Value::Object(ref mut map) = value {
        map.insert("ok".into(), Value::Bool(true));
        map.insert("settings".into(), settings_snapshot(&st));
    }
    value
}

#[tauri::command]
pub fn appearance_clear(st: State<AppState>) -> Value {
    let old = setting_string(&st, "backgroundImage", "");
    {
        let mut store = st.store.lock().unwrap();
        store.set("backgroundImage", Value::String(String::new()));
        store.set("backgroundImageName", Value::String(String::new()));
    }
    if !old.is_empty() {
        let _ = std::fs::remove_file(&old);
    }
    json!({ "ok": true, "settings": settings_snapshot(&st) })
}

#[tauri::command]
pub fn docs_tech(app: AppHandle) -> Value {
    if let Some(window) = app.get_webview_window("tech-doc") {
        let _ = window.set_focus();
        return json!({ "ok": true });
    }
    let built = tauri::WebviewWindowBuilder::new(
        &app,
        "tech-doc",
        tauri::WebviewUrl::App("tech-doc.html".into()),
    )
    .title("技术方案 · 大肥鱼工具箱")
    .inner_size(1080.0, 780.0)
    .min_inner_size(720.0, 520.0)
    .build();
    match built {
        Ok(_) => json!({ "ok": true }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}

#[tauri::command]
pub fn desktop_create_shortcut() -> Value {
    let desktop = std::env::var("USERPROFILE")
        .map(|home| PathBuf::from(home).join("Desktop"))
        .unwrap_or_else(|_| PathBuf::from("."));
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let link = desktop.join("大肥鱼工具箱.lnk");
    let work_dir = Path::new(&exe)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    // COM IShellLinkW 原生创建（原版用 PowerShell 的 WScript.Shell COM）
    match dafeiyu_core::windows_integration::create_shortcut(
        &exe,
        &link.to_string_lossy(),
        &work_dir,
        "大肥鱼工具箱",
    ) {
        Ok(()) => json!({ "ok": true, "path": link.to_string_lossy() }),
        Err(message) => json!({ "error": format!("创建失败，请检查桌面目录权限（{message}）") }),
    }
}

/// 目录统计：文件数与总大小。
pub fn directory_stats(dir: &Path) -> Value {
    let mut size: u64 = 0;
    let mut files: u64 = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(entry.path()),
                Ok(kind) if kind.is_file() => {
                    if let Ok(meta) = entry.metadata() {
                        size += meta.len();
                        files += 1;
                    }
                }
                _ => {}
            }
        }
    }
    json!({ "size": size, "files": files })
}

#[tauri::command]
pub fn download_dir_stats(st: State<AppState>) -> Value {
    directory_stats(Path::new(&download_dir(&st)))
}

/// 下载目录中最近的 5 个成品文件。
pub fn recent_downloads(dir: &str) -> Value {
    let wanted = [
        "mp4", "mkv", "mov", "webm", "flv", "m4a", "mp3", "wav", "flac", "ogg", "opus", "aac",
    ];
    let mut found: Vec<(std::time::SystemTime, Value)> = Vec::new();
    let mut pending = vec![PathBuf::from(dir)];
    let mut visited = 0;
    while let Some(current) = pending.pop() {
        if visited >= 5000 {
            break;
        }
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            if let Ok(kind) = entry.file_type() {
                if kind.is_dir() {
                    pending.push(entry.path());
                    continue;
                }
                if !kind.is_file() {
                    continue;
                }
            }
            visited += 1;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !wanted.contains(&ext.as_str()) || name.contains(".part") || name.contains(".f1.") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                let millis = mtime
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                found.push((
                    mtime,
                    json!({ "name": name, "path": path.to_string_lossy(), "size": meta.len(), "mtime": millis }),
                ));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    Value::Array(found.into_iter().take(5).map(|(_, v)| v).collect())
}
