//! 格式转换任务：音频 / 图片 / 视频（右键转 MP4），全部走本地 ffmpeg
//! （对应 Electron 版 `lib/convert.js`）。
//!
//! 事件约定：进度与终态都通过 `ctx.send("convert:update", snapshot())` 推送；
//! 管理器在终态更新后刷新 `convert:list`（对应 JS 里 `onDone` → 整表广播 + pump）。

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::decode::decode_buffer;
use crate::task::{Emitter, JobCtx};
use crate::tools;

/// 进度/终态事件通道。
pub const UPDATE_CHANNEL: &str = "convert:update";
/// 任务列表事件通道（payload 由管理器整表组装）。
pub const LIST_CHANNEL: &str = "convert:list";

/// 可接受的音频输入扩展名。
pub const AUDIO_IN: [&str; 17] = [
    "m4a", "mp3", "wav", "flac", "aac", "ogg", "opus", "wma", "aiff", "mp4", "mkv", "mov", "flv",
    "webm", "avi", "wmv", "ts",
];
/// 可输出的音频格式。
pub const AUDIO_OUT: [&str; 4] = ["m4a", "mp3", "wav", "flac"];
/// 可接受的图片输入扩展名。
pub const IMAGE_IN: [&str; 7] = ["png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif"];
/// 可输出的图片格式。
pub const IMAGE_OUT: [&str; 3] = ["png", "jpg", "webp"];
/// 可接受的视频输入扩展名。
pub const VIDEO_IN: [&str; 11] = [
    "mp4", "mkv", "mov", "m4v", "flv", "webm", "avi", "wmv", "ts", "mpg", "mpeg",
];
/// 可输出的视频格式。
pub const VIDEO_OUT: [&str; 1] = ["mp4"];

fn reserved() -> &'static Mutex<HashSet<PathBuf>> {
    static RESERVED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    RESERVED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn gen_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{}-{}", millis, rand::random::<u32>() % 1_000_000)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn status_text(status: &str) -> &'static str {
    match status {
        "queued" => "排队中",
        "running" => "转换中",
        "finished" => "已完成",
        "failed" => "失败",
        "cancelled" => "已取消",
        _ => "",
    }
}

fn blank_label<'a>(value: &'a str, empty: &'a str) -> &'a str {
    if value.is_empty() {
        empty
    } else {
        value
    }
}

/// 音频输出参数，对齐 JS `audioOutArgs`。
fn audio_out_args(fmt: &str) -> Result<Vec<&'static str>, String> {
    match fmt {
        "m4a" => Ok(vec!["-vn", "-c:a", "aac", "-b:a", "256k"]),
        "mp3" => Ok(vec!["-vn", "-c:a", "libmp3lame", "-b:a", "320k"]),
        "wav" => Ok(vec!["-vn", "-c:a", "pcm_s16le"]),
        "flac" => Ok(vec!["-vn", "-c:a", "flac"]),
        _ => Err(format!(
            "不支持的音频输出格式：{}",
            blank_label(fmt, "未选择")
        )),
    }
}

/// 图片输出参数，对齐 JS `imageOutArgs`。
fn image_out_args(fmt: &str) -> Result<Vec<&'static str>, String> {
    match fmt {
        "png" => Ok(vec!["-frames:v", "1"]),
        "jpg" => Ok(vec!["-frames:v", "1", "-q:v", "2"]),
        "webp" => Ok(vec!["-frames:v", "1", "-q:v", "80"]),
        _ => Err(format!(
            "不支持的图片输出格式：{}",
            blank_label(fmt, "未选择")
        )),
    }
}

/// 视频输出参数，对齐 JS `videoOutArgs`。
fn video_out_args(fmt: &str) -> Result<Vec<&'static str>, String> {
    if fmt != "mp4" {
        return Err(format!(
            "不支持的视频输出格式：{}",
            blank_label(fmt, "未选择")
        ));
    }
    Ok(vec![
        "-map",
        "0:v:0",
        "-map",
        "0:a:0?",
        "-c:v",
        "libx264",
        "-preset",
        "medium",
        "-crf",
        "20",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-movflags",
        "+faststart",
    ])
}

/// 拼 ffmpeg 参数（对应 JS start() 里的 args 数组）。
fn build_args(
    kind: &str,
    out_format: &str,
    source: &Path,
    output: &Path,
) -> Result<Vec<String>, String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-i".into(),
        source.display().to_string(),
    ];
    let extra = match kind {
        "audio" => audio_out_args(out_format)?,
        "image" => image_out_args(out_format)?,
        "video" => video_out_args(out_format)?,
        _ => return Err(format!("不支持的转换类型：{}", blank_label(kind, "空"))),
    };
    args.extend(extra.into_iter().map(|item| item.to_string()));
    args.push(output.display().to_string());
    Ok(args)
}

/// 预订一个不冲突的输出路径，对齐 JS `uniqueOutput`。
pub fn unique_output(dir: &Path, base: &str, ext: &str) -> Result<PathBuf, String> {
    let stripped = ext.strip_prefix('.').unwrap_or(ext);
    let clean_ext = stripped.to_lowercase();
    if clean_ext.is_empty() || !clean_ext.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        return Err(format!("无效的输出扩展名：{}", blank_label(ext, "空")));
    }
    let mut index = 1u32;
    let mut candidate = dir.join(format!("{base}.{clean_ext}"));
    while candidate.exists() || lock(reserved()).contains(&candidate) {
        index += 1;
        candidate = dir.join(format!("{base} ({index}).{clean_ext}"));
        if index > 999 {
            return Err("同名输出文件过多，请清理输出目录后重试".to_string());
        }
    }
    lock(reserved()).insert(candidate.clone());
    Ok(candidate)
}

/// 释放预订，对齐 JS `releaseOutput`。
pub fn release_output(path: &Path) {
    if !path.as_os_str().is_empty() {
        lock(reserved()).remove(path);
    }
}

/// 文件大小文案，对齐 JS `fileSizeText`。
pub fn file_size_text(path: &Path) -> String {
    let size = match std::fs::metadata(path) {
        Ok(meta) => meta.len() as f64,
        Err(_) => return "完成".to_string(),
    };
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = size;
    let mut index = 0usize;
    while value >= 1024.0 && index < UNITS.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    if value >= 100.0 {
        format!("{} {}", value.round() as i64, UNITS[index])
    } else {
        format!("{:.1} {}", value, UNITS[index])
    }
}

/// 保留末尾 n 个字符（JS 用 `slice(-20000)` 截断日志）。
fn tail_chars(text: &str, n: usize) -> String {
    let count = text.chars().count();
    if count <= n {
        return text.to_string();
    }
    text.chars().skip(count - n).collect()
}

/// 复刻 `/Duration:\s*([0-9:.]+)/`。
fn capture_duration(line: &str) -> Option<&str> {
    let marker = "Duration:";
    let start = line.find(marker)? + marker.len();
    let rest = line[start..].trim_start();
    let end = rest
        .char_indices()
        .find(|(_, ch)| !(ch.is_ascii_digit() || *ch == ':' || *ch == '.'))
        .map(|(idx, _)| idx)
        .unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(&rest[..end])
    }
}

/// JS: `text.split(":").map(Number)`，长度必须为 3 且不能有 NaN。
fn split_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut value = 0.0;
    for part in parts {
        let trimmed = part.trim();
        let number = if trimmed.is_empty() {
            0.0
        } else {
            match trimmed.parse::<f64>() {
                Ok(v) if !v.is_nan() => v,
                _ => return None,
            }
        };
        value = value * 60.0 + number;
    }
    Some(value)
}

struct State {
    status: String,
    progress: f64,
    detail_text: String,
    log_text: String,
    done_notified: bool,
}

struct Inner {
    id: String,
    source_path: PathBuf,
    output_path: PathBuf,
    kind: String,
    out_format: String,
    state: Mutex<State>,
    child: Mutex<Option<Child>>,
    cancelled: AtomicBool,
    ctx_cancel: Mutex<Option<Arc<AtomicBool>>>,
    emit: Mutex<Option<Emitter>>,
}

impl Inner {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn flag_cancelled(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    fn snapshot_value(&self) -> Value {
        let state = lock(&self.state);
        json!({
            "id": self.id,
            "sourceName": file_name(&self.source_path),
            "outputName": file_name(&self.output_path),
            "kind": self.kind,
            "status": state.status,
            "statusText": status_text(&state.status),
            "progress": state.progress,
            "detailText": state.detail_text,
            "outputPath": self.output_path.display().to_string(),
        })
    }

    fn emit_update(&self, emit: &Emitter) {
        let payload = self.snapshot_value();
        emit(UPDATE_CHANNEL, payload);
    }

    fn emit_stored(&self) {
        let stored = lock(&self.emit).clone();
        if let Some(emit) = stored {
            self.emit_update(&emit);
        }
    }

    fn finish(&self) {
        release_output(&self.output_path);
        lock(&self.state).done_notified = true;
    }

    fn is_done(&self) -> bool {
        lock(&self.state).done_notified
    }

    fn kill_child(&self) {
        let mut guard = lock(&self.child);
        if let Some(child) = guard.as_mut() {
            let _ = child.kill();
        }
    }

    fn remove_partial_output(&self) {
        if !self.output_path.as_os_str().is_empty() && self.output_path.exists() {
            let _ = std::fs::remove_file(&self.output_path);
        }
    }

    fn on_line(&self, line: &str, duration: &mut f64, emit: &Emitter) {
        let mut should_emit = false;
        {
            let mut state = lock(&self.state);
            state.log_text.push_str(line);
            state.log_text.push('\n');
            if state.log_text.chars().count() > 40000 {
                state.log_text = tail_chars(&state.log_text, 20000);
            }
        }
        if line.contains("Duration:") {
            if let Some(text) = capture_duration(line) {
                if let Some(seconds) = split_time(text) {
                    *duration = seconds;
                }
            }
        }
        if let Some(rest) = line.strip_prefix("out_time=") {
            if *duration > 0.0 {
                if let Some(seconds) = split_time(rest) {
                    let mut state = lock(&self.state);
                    let progress = (seconds / *duration).max(0.0).min(0.99);
                    state.progress = progress;
                    state.detail_text = format!("转换中 {}%", (progress * 100.0).round() as i64);
                    should_emit = true;
                }
            }
        }
        if self.kind == "image" && line.starts_with("progress=end") {
            let mut state = lock(&self.state);
            state.progress = 0.99;
            should_emit = true;
        }
        if should_emit {
            self.emit_update(emit);
        }
    }
}

/// 格式转换任务。
#[derive(Clone)]
pub struct ConvertJob {
    inner: Arc<Inner>,
}

impl ConvertJob {
    pub fn new(
        id: String,
        source_path: PathBuf,
        output_path: PathBuf,
        kind: String,
        out_format: String,
    ) -> Self {
        let id = if id.is_empty() { gen_id() } else { id };
        ConvertJob {
            inner: Arc::new(Inner {
                id,
                source_path,
                output_path,
                kind,
                out_format,
                state: Mutex::new(State {
                    status: "queued".to_string(),
                    progress: 0.0,
                    detail_text: "等待开始".to_string(),
                    log_text: String::new(),
                    done_notified: false,
                }),
                child: Mutex::new(None),
                cancelled: AtomicBool::new(false),
                ctx_cancel: Mutex::new(None),
                emit: Mutex::new(None),
            }),
        }
    }

    /// 与 JS `toPlain()` 字段完全一致。
    pub fn snapshot(&self) -> Value {
        self.inner.snapshot_value()
    }

    pub fn status(&self) -> String {
        lock(&self.inner.state).status.clone()
    }

    pub fn id(&self) -> String {
        self.inner.id.clone()
    }

    pub fn source_path(&self) -> &Path {
        &self.inner.source_path
    }

    pub fn output_path(&self) -> &Path {
        &self.inner.output_path
    }

    pub fn kind(&self) -> &str {
        &self.inner.kind
    }

    pub fn out_format(&self) -> &str {
        &self.inner.out_format
    }

    /// 是否已通知过终态（对应 JS 的 `doneNotified`）。
    pub fn is_done(&self) -> bool {
        self.inner.is_done()
    }

    /// 启动 ffmpeg：同步完成参数校验并置为 running，子进程与读流在后台线程里跑。
    pub fn start(&self, ctx: JobCtx) {
        let inner = self.inner.clone();
        *lock(&inner.ctx_cancel) = Some(ctx.cancel.clone());
        *lock(&inner.emit) = Some(ctx.emit.clone());

        let ffmpeg = match tools::locate("ffmpeg") {
            Some(path) => path,
            None => {
                {
                    let mut state = lock(&inner.state);
                    state.status = "failed".to_string();
                    state.detail_text = "找不到 ffmpeg".to_string();
                }
                inner.emit_update(&ctx.emit);
                inner.finish();
                return;
            }
        };

        let args = match build_args(
            &inner.kind,
            &inner.out_format,
            &inner.source_path,
            &inner.output_path,
        ) {
            Ok(args) => args,
            Err(message) => {
                {
                    let mut state = lock(&inner.state);
                    state.status = "failed".to_string();
                    state.detail_text = message;
                }
                inner.emit_update(&ctx.emit);
                inner.finish();
                return;
            }
        };

        {
            let mut state = lock(&inner.state);
            state.status = "running".to_string();
            state.detail_text = "转换中…".to_string();
        }
        inner.emit_update(&ctx.emit);

        std::thread::spawn(move || run(inner, ctx, ffmpeg, args));
    }

    pub fn cancel(&self) {
        let inner = &self.inner;
        inner.flag_cancelled();
        let ctx_cancel = lock(&inner.ctx_cancel).clone();
        if let Some(flag) = ctx_cancel {
            flag.store(true, Ordering::SeqCst);
        }
        let has_child = lock(&inner.child).is_some();
        if has_child {
            inner.kill_child();
        } else {
            {
                let mut state = lock(&inner.state);
                state.status = "cancelled".to_string();
                state.detail_text = "已取消".to_string();
            }
            inner.remove_partial_output();
            inner.emit_stored();
            inner.finish();
        }
    }
}

fn run(inner: Arc<Inner>, ctx: JobCtx, ffmpeg: PathBuf, args: Vec<String>) {
    if inner.is_cancelled() {
        {
            let mut state = lock(&inner.state);
            state.status = "cancelled".to_string();
            state.detail_text = "已取消".to_string();
        }
        inner.remove_partial_output();
        inner.emit_update(&ctx.emit);
        inner.finish();
        return;
    }

    let mut cmd = Command::new(&ffmpeg);
    cmd.args(&args);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    tools::hidden(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            {
                let mut state = lock(&inner.state);
                state.status = "failed".to_string();
                state.detail_text = format!("启动失败：{err}");
            }
            inner.emit_update(&ctx.emit);
            inner.finish();
            return;
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    *lock(&inner.child) = Some(child);

    let mut readers = Vec::new();
    if let Some(pipe) = stdout {
        spawn_reader(
            pipe,
            inner.clone(),
            ctx.emit.clone(),
            ctx.cancel.clone(),
            &mut readers,
        );
    }
    if let Some(pipe) = stderr {
        spawn_reader(
            pipe,
            inner.clone(),
            ctx.emit.clone(),
            ctx.cancel.clone(),
            &mut readers,
        );
    }

    let mut killed = false;
    let exit_code: Option<i32> = loop {
        if !killed && (inner.is_cancelled() || ctx.cancelled()) {
            killed = true;
            inner.flag_cancelled();
            inner.kill_child();
        }
        let polled: Option<Option<i32>> = {
            let mut guard = lock(&inner.child);
            match guard.as_mut() {
                Some(child) => match child.try_wait() {
                    Ok(Some(status)) => Some(status.code()),
                    Ok(None) => None,
                    Err(_) => Some(None),
                },
                None => Some(None),
            }
        };
        if let Some(code) = polled {
            break code;
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    for handle in readers {
        let _ = handle.join();
    }

    *lock(&inner.child) = None;

    if inner.is_cancelled() {
        {
            let mut state = lock(&inner.state);
            state.status = "cancelled".to_string();
            state.detail_text = "已取消".to_string();
        }
        inner.remove_partial_output();
    } else if exit_code == Some(0) && inner.output_path.exists() {
        let size = file_size_text(&inner.output_path);
        let mut state = lock(&inner.state);
        state.status = "finished".to_string();
        state.progress = 1.0;
        state.detail_text = format!("已保存 · {size}");
    } else if !inner.is_done() {
        let detail = failure_detail(&inner, exit_code);
        let mut state = lock(&inner.state);
        state.status = "failed".to_string();
        state.detail_text = detail;
    }
    inner.emit_update(&ctx.emit);
    inner.finish();
}

/// 失败文案：日志里最后一条像错误的行（截断 160 字），否则用退出码。
fn failure_detail(inner: &Inner, exit_code: Option<i32>) -> String {
    let log = lock(&inner.state).log_text.clone();
    let line = log
        .split('\n')
        .map(|item| item.strip_suffix('\r').unwrap_or(item))
        .filter(|item| {
            item.starts_with("Error")
                || item.contains("Invalid data")
                || item.contains("Could not")
                || item.contains("Unable to find")
        })
        .last();
    let text: String = line.unwrap_or("").chars().take(160).collect();
    if text.is_empty() {
        format!(
            "ffmpeg 退出码 {}",
            exit_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "null".to_string())
        )
    } else {
        text
    }
}

/// 逐行读取管道；取消命中时杀掉子进程（对应 JS 的 data 监听 + kill）。
fn spawn_reader<R: Read + Send + 'static>(
    reader: R,
    inner: Arc<Inner>,
    emit: Emitter,
    cancel: Arc<AtomicBool>,
    readers: &mut Vec<std::thread::JoinHandle<()>>,
) {
    let tick_inner = inner.clone();
    readers.push(std::thread::spawn(move || {
        let mut duration = 0.0f64;
        pump_lines(
            reader,
            move |line: String| inner.on_line(&line, &mut duration, &emit),
            move || {
                if cancel.load(Ordering::SeqCst) {
                    tick_inner.flag_cancelled();
                    tick_inner.kill_child();
                }
            },
        );
    }));
}

fn pump_lines<R: Read>(mut reader: R, mut on_line: impl FnMut(String), mut on_tick: impl FnMut()) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                for &byte in &chunk[..read] {
                    if byte == b'\n' {
                        let line = decode_buffer(&buf).trim().to_string();
                        buf.clear();
                        if !line.is_empty() {
                            on_line(line);
                        }
                    } else {
                        buf.push(byte);
                    }
                }
                on_tick();
            }
            Err(_) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dafeiyu-convert-{tag}-{}", gen_id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn audio_args_matrix() {
        assert_eq!(
            audio_out_args("m4a").unwrap(),
            vec!["-vn", "-c:a", "aac", "-b:a", "256k"]
        );
        assert_eq!(
            audio_out_args("mp3").unwrap(),
            vec!["-vn", "-c:a", "libmp3lame", "-b:a", "320k"]
        );
        assert_eq!(
            audio_out_args("wav").unwrap(),
            vec!["-vn", "-c:a", "pcm_s16le"]
        );
        assert_eq!(audio_out_args("flac").unwrap(), vec!["-vn", "-c:a", "flac"]);
        assert_eq!(
            audio_out_args("ogg").unwrap_err(),
            "不支持的音频输出格式：ogg"
        );
        assert_eq!(
            audio_out_args("").unwrap_err(),
            "不支持的音频输出格式：未选择"
        );
    }

    #[test]
    fn image_and_video_args() {
        assert_eq!(image_out_args("png").unwrap(), vec!["-frames:v", "1"]);
        assert_eq!(
            image_out_args(""),
            Err("不支持的图片输出格式：未选择".to_string())
        );
        assert_eq!(
            video_out_args("mkv"),
            Err("不支持的视频输出格式：mkv".to_string())
        );
        let args = video_out_args("mp4").unwrap();
        assert_eq!(args[0], "-map");
        assert_eq!(args[1], "0:v:0");
        assert_eq!(args[2], "-map");
        assert_eq!(args[3], "0:a:0?");
        assert!(args.contains(&"+faststart"));
    }

    #[test]
    fn build_args_order_and_kind_error() {
        let args = build_args(
            "audio",
            "mp3",
            Path::new("C:\\in\\a.mp4"),
            Path::new("C:\\out\\a.mp3"),
        )
        .unwrap();
        assert_eq!(
            args,
            vec![
                "-hide_banner",
                "-nostdin",
                "-progress",
                "pipe:1",
                "-i",
                "C:\\in\\a.mp4",
                "-vn",
                "-c:a",
                "libmp3lame",
                "-b:a",
                "320k",
                "C:\\out\\a.mp3",
            ]
        );
        assert_eq!(
            build_args("movie", "mp4", Path::new("a"), Path::new("b")).unwrap_err(),
            "不支持的转换类型：movie"
        );
        assert_eq!(
            build_args("", "mp4", Path::new("a"), Path::new("b")).unwrap_err(),
            "不支持的转换类型：空"
        );
    }

    #[test]
    fn unique_output_dedupes() {
        let dir = temp_dir("dedupe");
        let first = unique_output(&dir, "a", "mp3").unwrap();
        assert_eq!(first.file_name().unwrap(), "a.mp3");
        let second = unique_output(&dir, "a", "mp3").unwrap();
        assert_eq!(second.file_name().unwrap(), "a (2).mp3");
        release_output(&first);
        release_output(&second);

        std::fs::write(dir.join("b.mp4"), b"x").unwrap();
        let third = unique_output(&dir, "b", ".MP4").unwrap();
        assert_eq!(third.file_name().unwrap(), "b (2).mp4");
        release_output(&third);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_output_rejects_bad_ext() {
        let dir = std::env::temp_dir();
        assert_eq!(
            unique_output(&dir, "a", "").unwrap_err(),
            "无效的输出扩展名：空"
        );
        assert_eq!(
            unique_output(&dir, "a", "m p4").unwrap_err(),
            "无效的输出扩展名：m p4"
        );
    }

    #[test]
    fn snapshot_fields() {
        let job = ConvertJob::new(
            "c1".to_string(),
            PathBuf::from("C:\\in\\a.mkv"),
            PathBuf::from("C:\\out\\a.mp4"),
            "video".to_string(),
            "mp4".to_string(),
        );
        let value = job.snapshot();
        assert_eq!(value["id"], "c1");
        assert_eq!(value["sourceName"], "a.mkv");
        assert_eq!(value["outputName"], "a.mp4");
        assert_eq!(value["kind"], "video");
        assert_eq!(value["status"], "queued");
        assert_eq!(value["statusText"], "排队中");
        assert_eq!(value["progress"], 0.0);
        assert_eq!(value["detailText"], "等待开始");
        assert_eq!(value["outputPath"], "C:\\out\\a.mp4");
    }

    #[test]
    fn cancel_before_start() {
        let job = ConvertJob::new(
            "c2".to_string(),
            PathBuf::from("C:\\in\\a.mkv"),
            PathBuf::from("C:\\out\\c2-out.mp4"),
            "video".to_string(),
            "mp4".to_string(),
        );
        job.cancel();
        assert_eq!(job.status(), "cancelled");
        assert_eq!(job.snapshot()["detailText"], "已取消");
        assert!(job.is_done());
    }

    #[test]
    fn time_parsing() {
        assert_eq!(split_time("00:00:05.000"), Some(5.0));
        assert_eq!(split_time("01:00:00"), Some(3600.0));
        assert_eq!(split_time("N/A"), None);
        assert_eq!(
            capture_duration("  Duration: 00:00:10.00, start: 0.0"),
            Some("00:00:10.00")
        );
    }

    #[test]
    fn matrix_constants() {
        assert_eq!(AUDIO_OUT.len(), 4);
        assert_eq!(IMAGE_OUT, ["png", "jpg", "webp"]);
        assert_eq!(VIDEO_OUT, ["mp4"]);
        assert_eq!(VIDEO_IN.len(), 11);
        assert!(AUDIO_IN.contains(&"opus"));
    }
}
