//! IPC 命令：解析 / 下载 / 登录 / 提取 / 转换 / 解锁 / BPM。
//!
//! 命令名与 `ui/shim.js` 的 `COMMANDS`、参数名与 `ARG_NAMES` 一一对应；
//! 返回的 JSON 形状照抄 `main.js` 里对应的 handler。
//! 设置、环境、对话框、外壳、外观、文档、快捷方式等命令在 `sys_cmds.rs`。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use dafeiyu_core::bili::{self, LoginFlow};
use dafeiyu_core::convert;
use dafeiyu_core::download_options::{clamp_height, normalized_media_url};
use dafeiyu_core::tools;
use dafeiyu_core::windows_integration::EXTRACT_EXTS;
use dafeiyu_core::ytdlp;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::jobs;
use crate::state::AppState;
use crate::sys_cmds::{download_dir, setting_bool, setting_i64, setting_string};

// ---------------------------------------------------------------- B 站解析

// 注：Tauri 规定 async 命令带引用参数（State）必须返回 Result，
// 这里全部用 Ok 包住原返回值，resolved 值形状与 Electron 版一致。
#[tauri::command]
pub async fn probe(
    _app: AppHandle,
    st: State<'_, AppState>,
    input: String,
) -> Result<Value, String> {
    let target = normalized_media_url(&input);
    if target.is_empty() {
        return Ok(json!({ "error": "先粘贴一个 B 站链接，或者 BV 号也行" }));
    }
    let Some(ytdlp_path) = tools::locate("yt-dlp") else {
        return Ok(json!({ "error": "没找到 yt-dlp 引擎。请确认 vendor/bin/yt-dlp.exe 存在。" }));
    };
    let cookie_file = login_cookie_file(&st);
    let cookies_browser = cookie_browser(&st, cookie_file.is_none());
    Ok(
        match ytdlp::probe(
            &target,
            &ytdlp_path,
            cookies_browser.as_deref(),
            cookie_file.as_deref(),
        ) {
            Ok(result) => build_probe_info(&st, &result, &target),
            Err(message) => json!({ "error": message }),
        },
    )
}

#[tauri::command]
pub async fn probe_batch(
    _app: AppHandle,
    st: State<'_, AppState>,
    list: Option<Vec<String>>,
) -> Result<Value, String> {
    let items = list.unwrap_or_default();
    let cookie_file = login_cookie_file(&st);
    let cookies_browser = cookie_browser(&st, cookie_file.is_none());
    let Some(ytdlp_path) = tools::locate("yt-dlp") else {
        return Ok(json!({ "error": "没找到 yt-dlp 引擎。" }));
    };

    // 并行探测，等价 JS 的 Promise.all（逐条返回，不互相阻塞）。
    let mut results: Vec<(usize, Value)> = thread::scope(|scope| {
        let mut handles = Vec::with_capacity(items.len());
        for (index, raw) in items.iter().enumerate() {
            let raw = raw.clone();
            let ytdlp_path = ytdlp_path.clone();
            let cookie_file = cookie_file.clone();
            let cookies_browser = cookies_browser.clone();
            let state: &AppState = &st;
            handles.push(scope.spawn(move || {
                let target = normalized_media_url(&raw);
                if target.is_empty() {
                    return (
                        index,
                        json!({ "input": raw, "error": "链接为空或无法识别" }),
                    );
                }
                match ytdlp::probe(
                    &target,
                    &ytdlp_path,
                    cookies_browser.as_deref(),
                    cookie_file.as_deref(),
                ) {
                    Ok(result) => {
                        let mut built = build_probe_info(state, &result, &target);
                        if let Value::Object(ref mut map) = built {
                            map.insert("input".into(), json!(raw));
                        }
                        (index, built)
                    }
                    Err(message) => (index, json!({ "input": raw, "error": message })),
                }
            }));
        }
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    });
    results.sort_by_key(|(index, _)| *index);
    Ok(json!({
        "ok": true,
        "results": results.into_iter().map(|(_, value)| value).collect::<Vec<_>>(),
    }))
}

/// 对应 main.js `buildProbeInfo`。
fn build_probe_info(st: &AppState, result: &Value, target: &str) -> Value {
    let all_heights = ytdlp::heights_of(result);
    let max_height = clamp_height(setting_i64(st, "maxHeight", 2160)) as i64;
    let capped: Vec<i64> = all_heights
        .iter()
        .copied()
        .filter(|height| *height <= max_height)
        .collect();
    let heights = if !capped.is_empty() || all_heights.is_empty() {
        capped
    } else {
        vec![*all_heights.last().unwrap_or(&max_height)]
    };

    let entries = result
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let is_playlist =
        result.get("_type").and_then(Value::as_str) == Some("playlist") && !entries.is_empty();
    let is_multi_page = is_playlist && entries.len() > 1 && entries.iter().all(entry_is_page);

    let (logged_in, cookie_header) = {
        let login = st.login.lock().unwrap_or_else(|e| e.into_inner());
        (login.is_logged_in(), login.cookie_header())
    };
    let collection = if result.get("_type").and_then(Value::as_str) != Some("playlist") {
        bili::detect_collection(target, cookie_header.as_deref())
    } else {
        None
    };

    let title = match result.get("title").and_then(Value::as_str) {
        Some(text) if !text.is_empty() => text.to_string(),
        _ => "未命名".to_string(),
    };
    let uploader = ["uploader", "creator"]
        .iter()
        .filter_map(|key| result.get(*key).and_then(Value::as_str))
        .find(|text| !text.is_empty());
    let duration = result
        .get("duration")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let webpage_url = match result.get("webpage_url").and_then(Value::as_str) {
        Some(text) if !text.is_empty() => text.to_string(),
        _ => target.to_string(),
    };
    let collection_title = {
        let from_playlist = result
            .get("playlist_title")
            .and_then(Value::as_str)
            .unwrap_or("");
        let from_entries = if entries.is_empty() {
            ""
        } else {
            title.as_str()
        };
        if !from_playlist.is_empty() {
            from_playlist.to_string()
        } else {
            from_entries.to_string()
        }
    };
    let message = if !logged_in && !heights.is_empty() && heights[0] < 1080 {
        json!(format!(
            "这条只解析到 {}P。未登录时 B 站会限制清晰度，点侧栏「扫码登录」后重新解析。",
            heights[0]
        ))
    } else {
        Value::Null
    };

    json!({
        "ok": true,
        "info": {
            "id": text_or_null(result.get("id")),
            "title": title,
            "uploader": match uploader { Some(text) => json!(text), None => Value::Null },
            "duration": duration,
            "durationText": ytdlp::duration_text(duration),
            "webpage_url": webpage_url,
            "playlistCount": entries.len(),
            "isPlaylist": is_playlist,
            "isMultiPage": is_multi_page,
            "collectionTitle": collection_title,
            "heights": heights,
            "topSizeText": ytdlp::top_size_text(result),
            "thumbnail": text_or_null(result.get("thumbnail")),
            "site": "bilibili",
            "collection": match collection { Some(info) => serde_json::to_value(info).unwrap_or(Value::Null), None => Value::Null },
        },
        "message": message,
    })
}

/// `e.id` 形如 `BV1xx_p1` 或 `e.url` 形如 `...?p=2` 都算分P。
fn entry_is_page(entry: &Value) -> bool {
    if let Some(id) = entry.get("id").and_then(Value::as_str) {
        let lower = id.to_lowercase();
        if let Some(index) = lower.rfind("_p") {
            let rest = &lower[index + 2..];
            if !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()) {
                return true;
            }
        }
    }
    if let Some(url) = entry.get("url").and_then(Value::as_str) {
        let chars: Vec<char> = url.chars().collect();
        let mut index = 0;
        while index + 2 < chars.len() {
            if (chars[index] == '?' || chars[index] == '&')
                && (chars[index + 1] == 'p' || chars[index + 1] == 'P')
                && chars[index + 2] == '='
            {
                let mut cursor = index + 3;
                let start = cursor;
                while cursor < chars.len() && chars[cursor].is_ascii_digit() {
                    cursor += 1;
                }
                if cursor > start {
                    return true;
                }
            }
            index += 1;
        }
    }
    false
}

fn text_or_null(value: Option<&Value>) -> Value {
    match value.and_then(Value::as_str) {
        Some(text) if !text.is_empty() => json!(text),
        _ => Value::Null,
    }
}

fn login_cookie_file(st: &AppState) -> Option<PathBuf> {
    let login = st.login.lock().unwrap_or_else(|e| e.into_inner());
    login.cookie_file_path()
}

fn cookie_browser(st: &AppState, allow: bool) -> Option<String> {
    if !allow || !setting_bool(st, "useCookies", false) {
        return None;
    }
    Some(setting_string(st, "cookieBrowser", "chrome"))
}

// ---------------------------------------------------------------- B 站登录

#[tauri::command]
pub async fn login_start(app: AppHandle, st: State<'_, AppState>) -> Result<Value, String> {
    // 等价 JS `stopLoginTimers()`：旧的轮询线程看到会话号变化就会自行退出。
    let session = st.login_session.fetch_add(1, Ordering::SeqCst) + 1;
    let emit = jobs::app_emitter(&app);
    let mut flow = LoginFlow::new();
    let mut login = st.login.lock().unwrap_or_else(|e| e.into_inner());
    let result = flow.start(&mut login, &|channel: &str, payload: Value| {
        // 前端读的是 `e.qrData`，core 里叫 `qrDataUrl`，这里补一个别名。
        let mut payload = payload;
        if let Value::Object(ref mut map) = payload {
            if let Some(qr) = map.get("qrDataUrl").cloned() {
                if !qr.is_null() {
                    map.insert("qrData".into(), qr);
                }
            }
        }
        emit(channel, payload);
    });
    drop(login);

    Ok(match result {
        Ok(value) => {
            let key = value
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let handle = app.clone();
            thread::spawn(move || login_poll_loop(handle, session, key, flow));
            value
        }
        Err(message) => json!({ "error": message }),
    })
}

/// 每 2 秒轮询一次扫码状态（对应 JS 里的 `setInterval(..., 2000)`）。
fn login_poll_loop(app: AppHandle, session: u64, key: String, mut flow: LoginFlow) {
    loop {
        thread::sleep(Duration::from_millis(bili::POLL_INTERVAL_MS));
        let st = app.state::<AppState>();
        if st.login_session.load(Ordering::SeqCst) != session {
            return;
        }
        let emit = |channel: &str, payload: Value| {
            let _ = app.emit(channel, payload);
        };
        let mut login = st.login.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = st.store.lock().unwrap_or_else(|e| e.into_inner());
        let done = flow.poll(&mut login, &mut store, &key, &emit);
        drop(store);
        drop(login);
        if done {
            return;
        }
    }
}

#[tauri::command]
pub fn login_cancel(st: State<AppState>) -> Value {
    st.login_session.fetch_add(1, Ordering::SeqCst);
    json!({ "ok": true })
}

#[tauri::command]
pub fn login_logout(st: State<AppState>) -> Value {
    st.login_session.fetch_add(1, Ordering::SeqCst);
    let mut login = st.login.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = st.store.lock().unwrap_or_else(|e| e.into_inner());
    bili::logout(&mut login, &mut store)
}

#[tauri::command]
pub async fn login_status(st: State<'_, AppState>) -> Result<Value, String> {
    let mut login = st.login.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = st.store.lock().unwrap_or_else(|e| e.into_inner());
    Ok(bili::login_status(&mut login, &mut store))
}

// ---------------------------------------------------------------- 下载队列

#[tauri::command]
pub fn download_start(app: AppHandle, payload: Value) -> Value {
    jobs::enqueue_download(&app, &payload)
}

#[tauri::command]
pub fn download_batch(app: AppHandle, payloads: Value) -> Value {
    jobs::enqueue_batch(&app, &payloads)
}

#[tauri::command]
pub fn download_cancel(app: AppHandle, id: String) -> Value {
    jobs::download_cancel(&app, &id)
}

#[tauri::command]
pub fn download_cancel_all(app: AppHandle) -> Value {
    jobs::download_cancel_all(&app)
}

#[tauri::command]
pub fn download_retry(app: AppHandle, id: String) -> Value {
    jobs::download_retry(&app, &id)
}

#[tauri::command]
pub fn download_remove(app: AppHandle, id: String) -> Value {
    jobs::download_remove(&app, &id)
}

#[tauri::command]
pub fn download_clear_finished(app: AppHandle) -> Value {
    jobs::download_clear_finished(&app)
}

#[tauri::command]
pub fn download_log(st: State<AppState>, id: String) -> Value {
    let list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
    match list.iter().find(|task| task.id() == id) {
        Some(task) => json!(task.log_text()),
        None => json!(""),
    }
}

#[tauri::command]
pub fn download_recent(st: State<AppState>) -> Value {
    crate::sys_cmds::recent_downloads(&download_dir(&st))
}

// ---------------------------------------------------------------- 音频提取

#[tauri::command]
pub fn extract_add_files(paths: Option<Vec<String>>) -> Value {
    let mut added: Vec<String> = Vec::new();
    let mut rejected = 0usize;
    for file in paths.unwrap_or_default() {
        let path = Path::new(&file);
        if !path.is_file() || !EXTRACT_EXTS.contains(&extension_lower(path).as_str()) {
            rejected += 1;
            continue;
        }
        added.push(file);
    }
    json!({ "added": added, "rejected": rejected })
}

#[tauri::command]
pub fn extract_start(app: AppHandle, payload: Value) -> Value {
    jobs::start_extract(&app, &payload)
}

#[tauri::command]
pub fn extract_cancel(app: AppHandle, id: String) -> Value {
    jobs::extract_cancel(&app, &id)
}

#[tauri::command]
pub fn extract_retry(app: AppHandle, id: String) -> Value {
    jobs::extract_retry(&app, &id)
}

#[tauri::command]
pub fn extract_remove(app: AppHandle, id: String) -> Value {
    jobs::extract_remove(&app, &id)
}

#[tauri::command]
pub fn extract_clear_finished(app: AppHandle) -> Value {
    jobs::extract_clear_finished(&app)
}

// ---------------------------------------------------------------- 格式转换

#[tauri::command]
pub fn convert_matrix() -> Value {
    json!({
        "AUDIO_IN": convert::AUDIO_IN,
        "AUDIO_OUT": convert::AUDIO_OUT,
        "IMAGE_IN": convert::IMAGE_IN,
        "IMAGE_OUT": convert::IMAGE_OUT,
        "VIDEO_IN": convert::VIDEO_IN,
        "VIDEO_OUT": convert::VIDEO_OUT,
    })
}

#[tauri::command]
pub fn convert_start(app: AppHandle, payload: Value) -> Value {
    jobs::start_convert(&app, &payload)
}

#[tauri::command]
pub fn convert_cancel(app: AppHandle, id: String) -> Value {
    jobs::convert_cancel(&app, &id)
}

#[tauri::command]
pub fn convert_remove(app: AppHandle, id: String) -> Value {
    jobs::convert_remove(&app, &id)
}

#[tauri::command]
pub fn convert_clear_finished(app: AppHandle) -> Value {
    jobs::convert_clear_finished(&app)
}

// ---------------------------------------------------------------- 音频解锁

#[tauri::command]
pub fn unlock_add_files(paths: Option<Vec<String>>) -> Value {
    let mut added: Vec<String> = Vec::new();
    let mut rejected = 0usize;
    for file in paths.unwrap_or_default() {
        let path = Path::new(&file);
        if !path.is_file() || extension_lower(path) != "ncm" {
            rejected += 1;
            continue;
        }
        added.push(file);
    }
    json!({ "added": added, "rejected": rejected })
}

#[tauri::command]
pub fn unlock_start(app: AppHandle, payload: Value) -> Value {
    jobs::start_unlock(&app, &payload)
}

#[tauri::command]
pub fn unlock_cancel(app: AppHandle, id: String) -> Value {
    jobs::unlock_cancel(&app, &id)
}

#[tauri::command]
pub fn unlock_retry(app: AppHandle, id: String) -> Value {
    jobs::unlock_retry(&app, &id)
}

#[tauri::command]
pub fn unlock_remove(app: AppHandle, id: String) -> Value {
    jobs::unlock_remove(&app, &id)
}

#[tauri::command]
pub fn unlock_clear_finished(app: AppHandle) -> Value {
    jobs::unlock_clear_finished(&app)
}

// ---------------------------------------------------------------- BPM 测速

#[tauri::command]
pub async fn bpm_detect(path: String) -> Value {
    if tools::locate("ffmpeg").is_none() {
        return json!({ "error": "没找到 ffmpeg。" });
    }
    match dafeiyu_core::bpm::detect(&path) {
        Ok(value) => value,
        Err(message) => json!({ "error": message }),
    }
}

// ---------------------------------------------------------------- 前端就绪

/// shim.js load 后调用（对应 Electron 的 did-finish-load → rendererReady）：
/// 置位并立即消费 pending 的右键动作与 `--page=` 跳转，替代写死的 1.5 秒盲等。
/// 返回形状保持 `{ ok: true }`，与其它命令一致。
#[tauri::command]
pub async fn frontend_ready(app: AppHandle, _st: State<'_, AppState>) -> Result<Value, String> {
    jobs::on_frontend_ready(&app);
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn uploader_saved(paths: Vec<String>) -> Result<Vec<bool>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .iter()
            .map(|p| {
                std::fs::metadata(p)
                    .map(|m| m.is_file() && m.len() > 0)
                    .unwrap_or(false)
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())
}
// ---------------------------------------------------------------- UP 主列举

#[tauri::command]
pub async fn uploader_detail(id: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
        let key = if id.len()==12 && id.starts_with("BV") && id.bytes().all(|c| c.is_ascii_alphanumeric()) {
            format!("bvid={id}")
        } else {
            let aid = id.trim_start_matches("av").parse::<u64>().map_err(|_| "视频编号无效".to_string())?;
            format!("aid={aid}")
        };
        let client = CLIENT.get_or_init(reqwest::blocking::Client::new);
        let response = client.get(format!("https://api.bilibili.com/x/web-interface/view?{key}"))
            .header("Referer", "https://www.bilibili.com/")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
            .timeout(std::time::Duration::from_secs(8)).send().map_err(|e| e.to_string())?;
        if matches!(response.status().as_u16(), 412 | 429 | 403) {return Ok(json!({"limited":true}));}
        let body:Value = serde_json::from_str(&response.text().map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
        if matches!(body["code"].as_i64(),Some(-412 | -352 | -799 | -403)){return Ok(json!({"limited":true}));}
        let d=&body["data"];
        Ok::<Value,String>(json!({"title":d["title"],"pages":d["pages"],"thumbnail":d["pic"],"duration":d["duration"],"view_count":d["stat"]["view"]}))
    }).await.map_err(|e|e.to_string())?
}

/// `uploader:list`：贴 UP 主页链接 / UID，列出 TA 的投稿视频（flat 列表）。
/// `limit`（`limit` 为 0 或缺省取全部）：前 N 条。带登录态（扫码 cookie 优先，
/// 其次浏览器 cookie）可看更多投稿并解锁高清晰度。
#[tauri::command]
pub async fn uploader_list(
    _app: AppHandle,
    st: State<'_, AppState>,
    input: String,
    limit: Option<i64>,
) -> Result<Value, String> {
    let Some(ytdlp_path) = tools::locate("yt-dlp") else {
        return Ok(json!({ "error": "没找到 yt-dlp 引擎。请确认 vendor/bin/yt-dlp.exe 存在。" }));
    };
    let cookie_file = login_cookie_file(&st);
    let cookies_browser = cookie_browser(&st, cookie_file.is_none());
    let limit = match limit {
        Some(n) if n > 0 => Some(n as usize),
        _ => None,
    };
    // 与 probe 一致的交互模型：同步等待（async 命令跑在线程池，不阻塞 UI；
    // 全量投稿较慢时前端按钮转「加载中」即可）。
    Ok(
        match ytdlp::list_uploader_videos(
            &input,
            &ytdlp_path,
            limit,
            cookies_browser.as_deref(),
            cookie_file.as_deref(),
        ) {
            Ok((uploader, videos)) => json!({ "uploader": uploader, "videos": videos }),
            Err(message) => json!({ "error": message }),
        },
    )
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}
