//! 队列编排：下载 / 提取 / 转换 / 解锁四个队列的 pump 与 IPC 动作。
//!
//! 逐项对应 `main.js` 的 `enqueueDownload / pump / enqueueBatch / startExtract / pumpExtract /
//! startConvert / pumpConvert / startUnlock / pumpUnlock` 以及这些队列的 cancel/retry/remove 处理。
//!
//! 事件约定：
//! - `<kind>:update` 由各任务模块自己发（`task:update` 由 DownloadTask 发）；
//! - 任务进入终态（finished / failed / cancelled）时，本模块补发整表 `<kind>:list` 并继续 pump，
//!   等价 JS 里的 `onDone` → `send(list)` → `pump()`。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use dafeiyu_core::convert as convert_mod;
use dafeiyu_core::download_options::{
    audio_choice, clamp_concurrent, clamp_height, normalized_media_url, sanitize_folder,
    translate_filename_template, video_selector, DEFAULT_FILENAME_TEMPLATE,
};
use dafeiyu_core::download_task::{self, DownloadOpts, DownloadTask};
use dafeiyu_core::extract_job::{self, ExtractJob};
use dafeiyu_core::task::{Emitter, JobCtx};
use dafeiyu_core::tools;
use dafeiyu_core::unlock_job::{self, PlanOptions, UnlockJob};
use dafeiyu_core::windows_integration::{ExternalAction, EXTRACT_EXTS};
use dafeiyu_core::ytdlp;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter as TauriEmitter, Manager};

use crate::state::AppState;
use crate::sys_cmds::{download_dir, setting_bool, setting_i64, setting_string};

const QUEUED: &str = "queued";
const RUNNING: &str = "running";

#[derive(Clone, Copy)]
pub enum Kind {
    Download,
    Extract,
    Convert,
    Unlock,
}

impl Kind {
    fn list_channel(self) -> &'static str {
        match self {
            Kind::Download => "tasks:list",
            Kind::Extract => extract_job::LIST_CHANNEL,
            Kind::Convert => convert_mod::LIST_CHANNEL,
            Kind::Unlock => unlock_job::CHANNEL_LIST,
        }
    }

    fn update_channel(self) -> &'static str {
        match self {
            Kind::Download => download_task::CHANNEL_TASK_UPDATE,
            Kind::Extract => extract_job::UPDATE_CHANNEL,
            Kind::Convert => convert_mod::UPDATE_CHANNEL,
            Kind::Unlock => unlock_job::CHANNEL_UPDATE,
        }
    }
}

// ---------------------------------------------------------------- 通用事件

/// 纯转发的事件发送器（登录轮询、外部动作等场景用）。
pub fn app_emitter(app: &AppHandle) -> Emitter {
    let handle = app.clone();
    Arc::new(move |channel: &str, payload: Value| {
        let _ = handle.emit(channel, payload);
    })
}

/// 任务用的事件发送器：先转发给前端，再在终态时补发 list 并继续 pump。
fn job_emitter(app: &AppHandle, kind: Kind) -> Emitter {
    let handle = app.clone();
    Arc::new(move |channel: &str, payload: Value| {
        let _ = handle.emit(channel, payload.clone());
        if is_terminal(kind, channel, &payload) {
            on_job_done(&handle, kind, &payload);
        }
    })
}

fn is_terminal(kind: Kind, channel: &str, payload: &Value) -> bool {
    if channel != kind.update_channel() {
        return false;
    }
    matches!(
        payload.get("status").and_then(Value::as_str),
        Some("finished" | "failed" | "cancelled")
    )
}

fn on_job_done(app: &AppHandle, kind: Kind, payload: &Value) {
    if let Kind::Download = kind {
        if payload.get("status").and_then(Value::as_str) == Some("finished") {
            notify_download_finished(app, payload);
        }
    }
    emit_list(app, kind);
    match kind {
        Kind::Download => pump_downloads(app),
        Kind::Extract => pump_extract(app),
        Kind::Convert => pump_convert(app),
        Kind::Unlock => pump_unlock(app),
    }
}

/// 整表快照广播（对应 JS `send("<kind>:list", jobs.map(toPlain()))`）。
pub fn emit_list(app: &AppHandle, kind: Kind) {
    let st = app.state::<AppState>();
    let payload = match kind {
        Kind::Download => {
            let list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
            Value::Array(list.iter().map(|task| task.snapshot()).collect())
        }
        Kind::Extract => {
            let list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
            Value::Array(list.iter().map(|job| job.snapshot()).collect())
        }
        Kind::Convert => {
            let list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
            Value::Array(list.iter().map(|job| job.snapshot()).collect())
        }
        Kind::Unlock => {
            let list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
            Value::Array(list.iter().map(|job| job.snapshot()).collect())
        }
    };
    let _ = app.emit(kind.list_channel(), payload);
}

// ---------------------------------------------------------------- 下载队列

pub fn pump_downloads(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.pumping_downloads.swap(true, Ordering::SeqCst) {
        return;
    }
    loop {
        let limit = clamp_concurrent(setting_i64(&st, "maxConcurrent", 2)) as usize;
        let next = {
            let list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
            let active = list
                .iter()
                .filter(|task| download_task::is_active(&task.status()))
                .count();
            if active >= limit {
                None
            } else {
                list.iter()
                    .find(|task| task.status() == download_task::STATUS_QUEUED)
                    .cloned()
            }
        };
        let Some(task) = next else { break };
        let ctx = JobCtx::new(task.id(), job_emitter(app, Kind::Download));
        task.start(ctx);
        emit_list(app, Kind::Download);
    }
    st.pumping_downloads.store(false, Ordering::SeqCst);
    // 兜底：与后台线程的终态事件擦肩时，标志刚放开就再判一次，避免队列停摆。
    if downloads_pending(&st) {
        pump_downloads(app);
    }
}

fn downloads_pending(st: &AppState) -> bool {
    let limit = clamp_concurrent(setting_i64(st, "maxConcurrent", 2)) as usize;
    let list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
    let active = list
        .iter()
        .filter(|task| download_task::is_active(&task.status()))
        .count();
    active < limit
        && list
            .iter()
            .any(|task| task.status() == download_task::STATUS_QUEUED)
}

/// `download:start`：把一条已解析的 info 加进下载队列。
pub fn enqueue_download(app: &AppHandle, payload: &Value) -> Value {
    let st = app.state::<AppState>();

    let Some(ytdlp_path) = tools::locate("yt-dlp") else {
        return json!({ "error": "没找到 yt-dlp，无法下载" });
    };

    let input_text = text_of(payload, "input");
    let webpage_url = text_of(payload, "webpage_url");
    let mut target = if webpage_url.is_empty() {
        normalized_media_url(&input_text)
    } else {
        webpage_url
    };
    if target.is_empty() {
        return json!({ "error": "链接为空" });
    }

    // 「下载整个合集」：把目标切换到合集 URL，走 playlist 模式下载全部。
    let mut whole_collection = false;
    let mut folder_title = text_of(payload, "collectionTitle");
    if flag(payload, "downloadCollection") {
        if let Some(collection) = payload.get("collection") {
            if let Some(url) = collection.get("url").and_then(Value::as_str) {
                if !url.is_empty() {
                    target = url.to_string();
                    whole_collection = true;
                    let title = collection
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    folder_title = if !title.is_empty() {
                        title.to_string()
                    } else if !folder_title.is_empty() {
                        folder_title
                    } else {
                        "合集".to_string()
                    };
                }
            }
        }
    }

    let audio_only = flag(payload, "audioOnly");
    let (selector, quality_text, audio_format_arg) = if audio_only {
        let requested = {
            let value = text_of(payload, "audioFormat");
            if value.is_empty() {
                setting_string(&st, "downloadAudioFormat", "m4a")
            } else {
                value
            }
        };
        let choice = audio_choice(&requested);
        (choice.selector, choice.label, Some(choice.format))
    } else {
        let max_height = clamp_height(setting_i64(&st, "maxHeight", 2160)) as i64;
        let raw = payload
            .get("selectedHeight")
            .and_then(value_i64)
            .unwrap_or(0);
        let requested = clamp_height_or(if raw == 0 { 1080 } else { raw }, 1080);
        let height = requested.min(max_height);
        (
            video_selector(height),
            format!("{} · MP4", ytdlp::quality_label(height)),
            None,
        )
    };

    // 分P：默认只下第 1 P；勾选「下载全部分P」才下全部。真正的合集/列表由 wholePlaylist 控制。
    let playlist_download = whole_collection
        || if flag(payload, "isMultiPage") {
            flag(payload, "downloadAllPages")
        } else {
            flag(payload, "wholePlaylist") && flag(payload, "isPlaylist")
        };

    let mut output_dir = download_dir(&st);
    if playlist_download
        && setting_bool(&st, "playlistSingleFolder", false)
        && !folder_title.is_empty()
    {
        output_dir = Path::new(&output_dir)
            .join(sanitize_folder(&folder_title))
            .to_string_lossy()
            .to_string();
    }
    let mut template = setting_string(&st, "filenameTemplate", DEFAULT_FILENAME_TEMPLATE);
    let group = text_of(payload, "archiveGroup");
    if matches!(
        group.as_str(),
        "角色PV" | "角色演示" | "版本PV" | "剧情动画" | "音乐MV" | "前瞻直播" | "其他"
    ) {
        if let Some(page) = payload
            .get("archivePart")
            .and_then(Value::as_u64)
            .filter(|n| (1..=10000).contains(n))
        {
            output_dir = Path::new(&output_dir)
                .join(group)
                .to_string_lossy()
                .into_owned();
            template = format!("P{page:02}-{{title}} [{{bvid}}].{{format}}");
        }
    }
    let output_template = match translate_filename_template(&output_dir, &template) {
        Ok(value) => value,
        Err(message) => return json!({ "error": message }),
    };

    let mut cookies_browser = if flag(payload, "useCookies") {
        let browser = text_of(payload, "cookieBrowser");
        Some(if browser.is_empty() {
            "chrome".to_string()
        } else {
            browser
        })
    } else {
        None
    };
    let mut cookie_file_path: Option<String> = None;
    {
        let login = st.login.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(path) = login.cookie_file_path() {
            cookie_file_path = Some(path.to_string_lossy().to_string());
            cookies_browser = None;
        }
    }

    let title = {
        let value = text_of(payload, "title");
        if value.is_empty() {
            "未命名".to_string()
        } else {
            value
        }
    };
    let new_task_position = setting_string(&st, "newTaskPosition", "last");
    let opts = DownloadOpts {
        id: String::new(),
        url: target,
        title,
        quality_text,
        format_selector: selector,
        audio_only,
        cookies_browser,
        cookie_file_path,
        audio_format_arg,
        playlist: playlist_download,
        output_dir,
        output_template: Some(output_template),
        rate_limit_kb: setting_i64(&st, "downloadRateLimitKB", 0).max(0) as f64,
        ytdlp_path,
        ffmpeg_path: tools::locate("ffmpeg"),
    };
    let task = Arc::new(DownloadTask::new(opts));
    let id = task.id();
    {
        let mut list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
        if new_task_position == "first" {
            match list
                .iter()
                .position(|item| item.status() == download_task::STATUS_QUEUED)
            {
                Some(index) => list.insert(index, task),
                None => list.push(task),
            }
        } else {
            list.push(task);
        }
    }
    emit_list(app, Kind::Download);
    pump_downloads(app);
    json!({ "ok": true, "id": id })
}

/// `download:batch`：逐个入队，返回成功数与失败明细。
pub fn enqueue_batch(app: &AppHandle, payloads: &Value) -> Value {
    let list = payloads.as_array().cloned().unwrap_or_default();
    let mut added = 0usize;
    let mut errors: Vec<Value> = Vec::new();
    for item in list {
        let result = enqueue_download(app, &item);
        match result.get("error").and_then(Value::as_str) {
            Some(message) => errors.push(json!({
                "input": text_of(&item, "input"),
                "error": message,
            })),
            None => added += 1,
        }
    }
    json!({ "ok": true, "added": added, "errors": errors })
}

pub fn download_cancel(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let task = {
        let list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|task| task.id() == id).cloned()
    };
    if let Some(task) = task {
        task.cancel();
    }
    pump_downloads(app);
    json!({ "ok": true })
}

pub fn download_cancel_all(app: &AppHandle) -> Value {
    let st = app.state::<AppState>();
    let targets: Vec<Arc<DownloadTask>> = {
        let list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
        list.iter()
            .filter(|task| {
                let status = task.status();
                download_task::is_active(&status) || status == download_task::STATUS_QUEUED
            })
            .cloned()
            .collect()
    };
    for task in targets {
        task.cancel();
    }
    pump_downloads(app);
    json!({ "ok": true })
}

pub fn download_retry(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    {
        let mut list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = list.iter().position(|task| task.id() == id) {
            let copy = Arc::new(list[index].duplicate());
            list.insert(index + 1, copy);
        }
    }
    emit_list(app, Kind::Download);
    pump_downloads(app);
    json!({ "ok": true })
}

pub fn download_remove(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let target = {
        let list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|task| task.id() == id).cloned()
    };
    if let Some(task) = target {
        let status = task.status();
        if download_task::is_active(&status) || status == download_task::STATUS_QUEUED {
            task.cancel();
        }
    }
    {
        let mut list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|task| task.id() != id);
    }
    emit_list(app, Kind::Download);
    pump_downloads(app);
    json!({ "ok": true })
}

pub fn download_clear_finished(app: &AppHandle) -> Value {
    let st = app.state::<AppState>();
    {
        let mut list = st.downloads.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|task| !download_task::is_finished(&task.status()));
    }
    emit_list(app, Kind::Download);
    json!({ "ok": true })
}

// ---------------------------------------------------------------- 音频提取

pub fn start_extract(app: &AppHandle, payload: &Value) -> Value {
    let st = app.state::<AppState>();
    if tools::locate("ffmpeg").is_none() {
        return json!({ "error": "没找到 ffmpeg，提取音频要用它。" });
    }
    let input_files = string_list(payload, "files");
    if input_files.is_empty() {
        return json!({ "error": "没有待提取的文件" });
    }
    let format = {
        let value = text_of(payload, "format");
        if value.is_empty() {
            "m4a".to_string()
        } else {
            value
        }
    };
    let Some(spec) = extract_job::audio_format(&format) else {
        return json!({ "error": format!("不支持的提取格式：{format}") });
    };

    let files: Vec<String> = input_files
        .iter()
        .filter(|file| is_extractable(Path::new(file)))
        .cloned()
        .collect();
    if files.is_empty() {
        return json!({ "error": "文件不存在或格式不支持" });
    }

    let same_folder = payload
        .get("sameFolder")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mut out_dir = text_of(payload, "outputDir");
    if out_dir.is_empty() {
        out_dir = setting_string(&st, "extractOutputDir", "");
    }
    if out_dir.is_empty() {
        out_dir = download_dir(&st);
    }

    let mut taken: Vec<PathBuf> = {
        let list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        list.iter()
            .map(|job| job.output_path().to_path_buf())
            .collect()
    };

    let mut created: Vec<ExtractJob> = Vec::new();
    for file in &files {
        let source = Path::new(file);
        let target_dir = if same_folder {
            source
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        } else {
            PathBuf::from(&out_dir)
        };
        if std::fs::create_dir_all(&target_dir).is_err() {
            return json!({ "error": format!("无法创建输出目录：{}", target_dir.display()) });
        }
        let base = source
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut candidate = target_dir.join(format!("{base}.{}", spec.ext));
        let mut index = 1;
        while candidate.exists() || taken.contains(&candidate) {
            index += 1;
            if index > 999 {
                return json!({ "error": "同名输出文件过多，请清理输出目录后重试" });
            }
            candidate = target_dir.join(format!("{base} ({index}).{}", spec.ext));
        }
        taken.push(candidate.clone());
        created.push(ExtractJob::new(
            String::new(),
            source.to_path_buf(),
            candidate,
            format.clone(),
        ));
    }

    {
        let mut list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        list.extend(created);
    }
    pump_extract(app);
    emit_list(app, Kind::Extract);
    let jobs = {
        let list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        Value::Array(list.iter().map(|job| job.snapshot()).collect())
    };
    json!({
        "ok": true,
        "jobs": jobs,
        "rejected": input_files.len() - files.len(),
    })
}

pub fn pump_extract(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.pumping_extract.swap(true, Ordering::SeqCst) {
        return;
    }
    loop {
        let next = {
            let list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
            if list.iter().any(|job| job.status() == RUNNING) {
                None
            } else {
                list.iter().find(|job| job.status() == QUEUED).cloned()
            }
        };
        let Some(job) = next else { break };
        let ctx = JobCtx::new(job.id(), job_emitter(app, Kind::Extract));
        job.start(ctx);
        // 串行：真正跑起来就停手；只有同步失败（状态已是终态）才接着启下一个。
        let status = job.status();
        if status == QUEUED || status == RUNNING {
            break;
        }
    }
    st.pumping_extract.store(false, Ordering::SeqCst);
    if serial_pending(&st, Kind::Extract) {
        pump_extract(app);
    }
}

pub fn extract_cancel(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let job = {
        let list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|job| job.id() == id).cloned()
    };
    if let Some(job) = job {
        job.cancel();
    }
    emit_list(app, Kind::Extract);
    pump_extract(app);
    json!({ "ok": true })
}

pub fn extract_retry(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    {
        let mut list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = list.iter().position(|job| job.id() == id) {
            let copy = list[index].duplicate();
            list.insert(index + 1, copy);
        }
    }
    emit_list(app, Kind::Extract);
    pump_extract(app);
    json!({ "ok": true })
}

pub fn extract_remove(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let target = {
        let list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|job| job.id() == id).cloned()
    };
    if let Some(job) = target {
        if matches!(job.status().as_str(), "running" | "queued") {
            job.cancel();
        }
    }
    {
        let mut list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|job| job.id() != id);
    }
    emit_list(app, Kind::Extract);
    pump_extract(app);
    json!({ "ok": true })
}

pub fn extract_clear_finished(app: &AppHandle) -> Value {
    let st = app.state::<AppState>();
    {
        let mut list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|job| !is_terminal_status(&job.status()));
    }
    emit_list(app, Kind::Extract);
    json!({ "ok": true })
}

// ---------------------------------------------------------------- 格式转换

pub fn start_convert(app: &AppHandle, payload: &Value) -> Value {
    let st = app.state::<AppState>();
    if tools::locate("ffmpeg").is_none() {
        return json!({ "error": "没找到 ffmpeg。" });
    }
    let files = string_list(payload, "files");
    if files.is_empty() {
        return json!({ "error": "没有待转换的文件" });
    }
    let out_format = text_of(payload, "outFormat").to_lowercase();
    let kind = text_of(payload, "kind");
    let allowed_out: &[&str] = match kind.as_str() {
        "audio" => &convert_mod::AUDIO_OUT,
        "image" => &convert_mod::IMAGE_OUT,
        "video" => &convert_mod::VIDEO_OUT,
        _ => &[],
    };
    if !allowed_out.contains(&out_format.as_str()) {
        let label = match kind.as_str() {
            "video" => "视频",
            "image" => "图片",
            _ => "音频",
        };
        return json!({ "error": format!("请选择有效的{label}输出格式") });
    }
    let allowed_in: &[&str] = match kind.as_str() {
        "audio" => &convert_mod::AUDIO_IN,
        "image" => &convert_mod::IMAGE_IN,
        _ => &convert_mod::VIDEO_IN,
    };
    for file in &files {
        let path = Path::new(file);
        if !path.is_file() {
            return json!({ "error": format!("不是有效文件：{file}") });
        }
        let ext = extension_lower(path);
        if !allowed_in.contains(&ext.as_str()) {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            return json!({ "error": format!("文件格式不支持：{name}") });
        }
    }

    let mut out_dir = text_of(payload, "outputDir");
    if out_dir.is_empty() {
        out_dir = Path::new(&files[0])
            .parent()
            .map(|dir| dir.to_string_lossy().to_string())
            .unwrap_or_default();
    }
    if std::fs::create_dir_all(&out_dir).is_err() {
        return json!({ "error": format!("无法创建输出目录：{out_dir}") });
    }

    let mut created: Vec<convert_mod::ConvertJob> = Vec::new();
    for file in &files {
        let base = Path::new(file)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default();
        let output = match convert_mod::unique_output(Path::new(&out_dir), &base, &out_format) {
            Ok(path) => path,
            Err(message) => {
                for job in &created {
                    convert_mod::release_output(job.output_path());
                }
                return json!({ "error": message });
            }
        };
        created.push(convert_mod::ConvertJob::new(
            String::new(),
            PathBuf::from(file),
            output,
            kind.clone(),
            out_format.clone(),
        ));
    }

    {
        let mut list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
        list.extend(created);
    }
    pump_convert(app);
    emit_list(app, Kind::Convert);
    let jobs = {
        let list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
        Value::Array(list.iter().map(|job| job.snapshot()).collect())
    };
    json!({ "ok": true, "jobs": jobs })
}

pub fn pump_convert(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.pumping_convert.swap(true, Ordering::SeqCst) {
        return;
    }
    loop {
        let next = {
            let list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
            if list.iter().any(|job| job.status() == RUNNING) {
                None
            } else {
                list.iter().find(|job| job.status() == QUEUED).cloned()
            }
        };
        let Some(job) = next else { break };
        let ctx = JobCtx::new(job.id(), job_emitter(app, Kind::Convert));
        job.start(ctx);
        let status = job.status();
        if status == QUEUED || status == RUNNING {
            break;
        }
    }
    st.pumping_convert.store(false, Ordering::SeqCst);
    if serial_pending(&st, Kind::Convert) {
        pump_convert(app);
    }
}

pub fn convert_cancel(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let job = {
        let list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|job| job.id() == id).cloned()
    };
    if let Some(job) = job {
        job.cancel();
    }
    emit_list(app, Kind::Convert);
    pump_convert(app);
    json!({ "ok": true })
}

pub fn convert_remove(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let target = {
        let list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|job| job.id() == id).cloned()
    };
    if let Some(job) = target {
        if matches!(job.status().as_str(), "running" | "queued") {
            job.cancel();
        }
    }
    {
        let mut list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|job| job.id() != id);
    }
    emit_list(app, Kind::Convert);
    pump_convert(app);
    json!({ "ok": true })
}

pub fn convert_clear_finished(app: &AppHandle) -> Value {
    let st = app.state::<AppState>();
    {
        let mut list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|job| !is_terminal_status(&job.status()));
    }
    emit_list(app, Kind::Convert);
    json!({ "ok": true })
}

// ---------------------------------------------------------------- 音频解锁

pub fn start_unlock(app: &AppHandle, payload: &Value) -> Value {
    let st = app.state::<AppState>();
    let files = string_list(payload, "files");
    if files.is_empty() {
        return json!({ "error": "没有待解锁的文件" });
    }
    let rename_by_meta = payload
        .get("renameByMeta")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let export_cover = flag(payload, "exportCover");
    let same_folder = payload
        .get("sameFolder")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let payload_out_dir = text_of(payload, "outputDir");
    let taken: Vec<PathBuf> = {
        let list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        list.iter()
            .filter_map(|job| {
                job.snapshot()
                    .get("outputPath")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
            })
            .collect()
    };
    let unlock_output_dir = setting_string(&st, "unlockOutputDir", "");
    let download_output_dir = download_dir(&st);

    let outcome = unlock_job::plan_jobs(&PlanOptions {
        files: files.iter().map(PathBuf::from).collect(),
        same_folder: Some(same_folder),
        output_dir: Some(payload_out_dir),
        unlock_output_dir: Some(unlock_output_dir),
        download_dir: Some(download_output_dir),
        rename_by_meta: Some(rename_by_meta),
        export_cover,
        taken,
    });
    let rejected = json!(outcome.rejected);
    if let Some(message) = outcome.error.clone() {
        return json!({ "error": message, "rejected": rejected });
    }

    {
        let mut list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        for job in outcome.jobs {
            list.push(Arc::new(job));
        }
    }
    pump_unlock(app);
    emit_list(app, Kind::Unlock);
    let jobs = {
        let list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        Value::Array(list.iter().map(|job| job.snapshot()).collect())
    };
    json!({ "ok": true, "jobs": jobs, "rejected": rejected })
}

pub fn pump_unlock(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.pumping_unlock.swap(true, Ordering::SeqCst) {
        return;
    }
    {
        let next = {
            let list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
            if list.iter().any(|job| job.status() == RUNNING) {
                None
            } else {
                list.iter().find(|job| job.status() == QUEUED).cloned()
            }
        };
        // UnlockJob 在后台线程里才把状态改成 running，这里不能连发，只启一个。
        if let Some(job) = next {
            let ctx = JobCtx::new(job_id(&job), job_emitter(app, Kind::Unlock));
            job.start(ctx);
        }
    }
    st.pumping_unlock.store(false, Ordering::SeqCst);
    if serial_pending(&st, Kind::Unlock) {
        pump_unlock(app);
    }
}

pub fn unlock_cancel(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let job = {
        let list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|job| job_id(job) == id).cloned()
    };
    if let Some(job) = job {
        job.cancel();
    }
    emit_list(app, Kind::Unlock);
    pump_unlock(app);
    json!({ "ok": true })
}

pub fn unlock_retry(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    {
        let mut list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = list.iter().position(|job| job_id(job) == id) {
            let copy = Arc::new(list[index].duplicate());
            list.insert(index + 1, copy);
        }
    }
    emit_list(app, Kind::Unlock);
    pump_unlock(app);
    json!({ "ok": true })
}

pub fn unlock_remove(app: &AppHandle, id: &str) -> Value {
    let st = app.state::<AppState>();
    let target = {
        let list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|job| job_id(job) == id).cloned()
    };
    if let Some(job) = target {
        if matches!(job.status().as_str(), "running" | "queued") {
            job.cancel();
        }
    }
    {
        let mut list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|job| job_id(job) != id);
    }
    emit_list(app, Kind::Unlock);
    pump_unlock(app);
    json!({ "ok": true })
}

pub fn unlock_clear_finished(app: &AppHandle) -> Value {
    let st = app.state::<AppState>();
    {
        let mut list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|job| !is_terminal_status(&job.status()));
    }
    emit_list(app, Kind::Unlock);
    json!({ "ok": true })
}

// ---------------------------------------------------------------- 串行队列公共判定

fn serial_pending(st: &AppState, kind: Kind) -> bool {
    match kind {
        Kind::Extract => {
            let list = st.extracts.lock().unwrap_or_else(|e| e.into_inner());
            !list.iter().any(|job| job.status() == RUNNING)
                && list.iter().any(|job| job.status() == QUEUED)
        }
        Kind::Convert => {
            let list = st.converts.lock().unwrap_or_else(|e| e.into_inner());
            !list.iter().any(|job| job.status() == RUNNING)
                && list.iter().any(|job| job.status() == QUEUED)
        }
        Kind::Unlock => {
            let list = st.unlocks.lock().unwrap_or_else(|e| e.into_inner());
            !list.iter().any(|job| job.status() == RUNNING)
                && list.iter().any(|job| job.status() == QUEUED)
        }
        Kind::Download => false,
    }
}

// ---------------------------------------------------------------- 右键动作

/// 资源管理器右键动作：等前端就绪后消费（对应 JS `processExternalActions`）。
/// ready（JS `rendererReady`）之前只入队不执行，防止 emit 的 `app:navigate` 无人接。
pub fn process_external_actions(app: &AppHandle) {
    let st = app.state::<AppState>();
    if !st.frontend_ready.load(Ordering::SeqCst) {
        return;
    }
    let actions: Vec<ExternalAction> = {
        let mut list = st
            .external_actions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *list)
    };
    for action in actions {
        let path = Path::new(&action.path);
        if !path.is_file() {
            let _ = app.emit("app:toast", json!("右键打开失败：文件不存在或不可读"));
            continue;
        }
        if action.action_type == "extract" {
            let format = setting_string(&st, "extractFormat", "m4a");
            let result = start_extract(
                app,
                &json!({ "files": [action.path], "format": format, "sameFolder": true }),
            );
            match result.get("error").and_then(Value::as_str) {
                None => {
                    let _ = app.emit("app:navigate", json!("extract"));
                }
                Some(message) => {
                    let _ = app.emit("app:toast", json!(message));
                }
            }
        } else {
            let output_dir = path
                .parent()
                .map(|dir| dir.to_string_lossy().to_string())
                .unwrap_or_default();
            let result = start_convert(
                app,
                &json!({
                    "files": [action.path],
                    "kind": "video",
                    "outFormat": "mp4",
                    "outputDir": output_dir,
                }),
            );
            match result.get("error").and_then(Value::as_str) {
                None => {
                    let _ = app.emit("app:navigate", json!("convert"));
                }
                Some(message) => {
                    let _ = app.emit("app:toast", json!(message));
                }
            }
        }
    }
}

// ---------------------------------------------------------------- 完成提示

fn notify_download_finished(app: &AppHandle, payload: &Value) {
    let st = app.state::<AppState>();
    let sound = setting_bool(&st, "soundOnComplete", false);
    let notify = setting_bool(&st, "notifyOnComplete", false);
    let title = payload
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if sound {
        play_beep();
    }
    if notify {
        show_notification(&title);
    }
}

/// 对应 `shell.beep()`：Win32 Beep(800, 200)，同步阻塞 200ms（任务收尾阶段，无影响）。
fn play_beep() {
    dafeiyu_core::win32::beep();
}

/// 对应 Electron 的 Notification（标题「下载完成」）。托盘气泡，失败不影响任务。
fn show_notification(title: &str) {
    let body = if title.trim().is_empty() {
        "文件已保存".to_string()
    } else {
        title.to_string()
    };
    dafeiyu_core::win32::balloon("下载完成", &body);
}

// ---------------------------------------------------------------- 小工具

fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn value_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|number| number.round() as i64))
}

fn string_list(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// JS `clampHeight(value, fallback)`：不在 360…4320 白名单里就用 fallback。
fn clamp_height_or(value: i64, fallback: i64) -> i64 {
    if dafeiyu_core::download_options::QUALITY_HEIGHTS.contains(&(value as i32)) {
        value
    } else {
        fallback
    }
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn is_extractable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let ext = extension_lower(path);
    EXTRACT_EXTS.iter().any(|item| *item == ext)
}

fn is_terminal_status(status: &str) -> bool {
    matches!(status, "finished" | "failed" | "cancelled")
}

fn job_id(job: &Arc<UnlockJob>) -> String {
    job.snapshot()
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// 前端 ready 兜底：最多等 `timeout_ms`，期间每 50ms 查一次 `frontend_ready`。
/// 两种结果：
/// - ready（正常）：前端 load → invoke frontend_ready 命令路径独占处理，
///   兜底线程只做「迟到校验」——再等 300ms 让命令路径消费完 pending，若仍有
///   残留动作（命令处理异常）才补消费（幂等，take 语义）。
/// - 超时（前端异常）：置位并执行一次 pending，避免右键动作永久丢失。
fn wait_frontend_ready(app: &AppHandle, timeout_ms: u64) {
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let st = app.state::<AppState>();
        let ready = st.frontend_ready.load(Ordering::SeqCst);
        drop(st);
        if ready || std::time::Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// 兜底线程（替代原先写死的 1.5 秒盲等）：见 `wait_frontend_ready` 的两种结果。
/// Electron 版无此兜底，但 Rust 版 ready 依赖前端主动上报，加上更稳。
pub fn schedule_external_actions(app: &AppHandle, timeout_ms: u64) {
    let handle = app.clone();
    thread::spawn(move || {
        wait_frontend_ready(&handle, timeout_ms);
        let st = handle.state::<AppState>();
        let was_ready = st.frontend_ready.swap(true, Ordering::SeqCst);
        drop(st);
        if was_ready {
            // 前端 ready 命令路径已（或正在）消费 pending：等它跑完再查残留。
            thread::sleep(Duration::from_millis(300));
            let st = handle.state::<AppState>();
            let leftover = !st
                .external_actions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            drop(st);
            if !leftover {
                return;
            }
        }
        on_frontend_ready(&handle);
    });
}

/// 前端就绪后的统一入口（frontend_ready 命令与兜底线程共用）：
/// 置位后消费 pending 的外部动作，并处理 `--page=` 落地页跳转。
pub fn on_frontend_ready(app: &AppHandle) {
    let st = app.state::<AppState>();
    if !st.frontend_ready.swap(true, Ordering::SeqCst) {
        // 首次 ready 才处理 `--page=`；兜底线程晚到时不重复跳转。
        let pending = st
            .pending_page
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(page) = pending {
            let _ = app.emit("app:navigate", json!(page));
        }
    }
    process_external_actions(app);
}
