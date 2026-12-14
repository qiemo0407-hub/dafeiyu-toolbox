//! 音频提取任务：一个任务 = 一个 ffmpeg 子进程（对应 Electron 版 `lib/extractJob.js`）。
//!
//! 事件约定：进度与终态都通过 `ctx.send("extract:update", snapshot())` 推送；
//! 管理器在终态更新后刷新 `extract:list`（对应 JS 里 `onDone` → 整表广播 + pump）。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::decode::decode_buffer;
use crate::task::{Emitter, JobCtx};
use crate::tools;

/// 进度/终态事件通道。
pub const UPDATE_CHANNEL: &str = "extract:update";
/// 任务列表事件通道（payload 由管理器整表组装）。
pub const LIST_CHANNEL: &str = "extract:list";

/// 提取格式定义，对齐 JS `AUDIO_FORMATS` 的 label / short / ext / outputArgs。
pub struct ExtractFormat {
    pub key: &'static str,
    pub label: &'static str,
    pub short: &'static str,
    pub ext: &'static str,
    pub output_args: &'static [&'static str],
}

/// 可用的提取目标格式（顺序与 JS 对象字面量一致）。
pub const AUDIO_FORMATS: [ExtractFormat; 3] = [
    ExtractFormat {
        key: "m4a",
        label: "M4A（优先原音轨）",
        short: "M4A",
        ext: "m4a",
        output_args: &["-vn", "-c:a", "copy", "-movflags", "+faststart"],
    },
    ExtractFormat {
        key: "mp3",
        label: "MP3 320k",
        short: "MP3",
        ext: "mp3",
        output_args: &["-vn", "-c:a", "libmp3lame", "-b:a", "320k"],
    },
    ExtractFormat {
        key: "wav",
        label: "WAV（PCM）",
        short: "WAV",
        ext: "wav",
        output_args: &["-vn", "-c:a", "pcm_s16le"],
    },
];

/// 按 key 查格式。
pub fn audio_format(key: &str) -> Option<&'static ExtractFormat> {
    AUDIO_FORMATS.iter().find(|f| f.key == key)
}

/// 解析 `hh:mm:ss(.mmm)`；格式不对返回 None（对应 JS `parseTime`）。
pub fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut value = 0.0;
    for part in parts {
        let trimmed = part.trim();
        // JS 里 Number("") === 0，Number(" ") === 0。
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
        "running" => "提取中",
        "finished" => "已完成",
        "failed" => "失败",
        "cancelled" => "已取消",
        _ => "",
    }
}

/// JS: `(AUDIO_FORMATS[format] || { short: format || "未知" }).short`
fn format_label(format: &str) -> String {
    match audio_format(format) {
        Some(spec) => spec.short.to_string(),
        None if format.is_empty() => "未知".to_string(),
        None => format.to_string(),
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

/// 拼 ffmpeg 参数（对应 JS start() 里的 args 数组）。
fn build_args(spec: &ExtractFormat, source: &Path, output: &Path) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-y".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-i".into(),
        source.display().to_string(),
    ];
    args.extend(spec.output_args.iter().map(|s| s.to_string()));
    args.push(output.display().to_string());
    args
}

struct State {
    status: String,
    progress: f64,
    detail_text: String,
    log_text: String,
    duration: f64,
    done_notified: bool,
}

struct Inner {
    id: String,
    source_path: PathBuf,
    output_path: PathBuf,
    format: String,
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
            "formatLabel": format_label(&self.format),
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

    fn failure_hint(&self) -> Option<String> {
        let log = lock(&self.state).log_text.clone();
        let format = self.format.clone();
        let lines: Vec<&str> = log
            .split('\n')
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect();
        if format == "m4a"
            && lines.iter().any(|line| {
                line.contains("Could not find tag")
                    || line.contains("codec not currently supported")
            })
        {
            return Some("源音轨不是 AAC，M4A 无法直拷，换 MP3 或 WAV".to_string());
        }
        if lines.iter().any(|line| {
            line.contains("does not contain any stream")
                || line.contains("Output file does not contain any stream")
        }) {
            return Some("这个文件里没有可提取的音轨".to_string());
        }
        lines
            .iter()
            .rev()
            .find(|line| {
                line.starts_with("Error")
                    || line.contains("Invalid data")
                    || line.contains("Conversion failed")
            })
            .map(|line| line.to_string())
    }

    fn on_line(&self, raw: &str, emit: &Emitter) {
        let line = raw.trim();
        if line.is_empty() {
            return;
        }
        let mut should_emit = false;
        {
            let mut state = lock(&self.state);
            state.log_text.push_str(line);
            state.log_text.push('\n');
            if state.log_text.chars().count() > 40000 {
                state.log_text = tail_chars(&state.log_text, 20000);
            }

            if line.contains("Duration:") {
                if let Some(text) = capture_duration(line) {
                    if let Some(seconds) = parse_time(text) {
                        if seconds > 0.0 {
                            state.duration = seconds;
                        }
                    }
                }
                return;
            }

            if let Some(rest) = line.strip_prefix("out_time=") {
                if let Some(seconds) = parse_time(rest) {
                    if state.duration > 0.0 {
                        let progress = (seconds / state.duration).max(0.0).min(0.99);
                        state.progress = progress;
                        state.detail_text =
                            format!("提取中 {}%", (progress * 100.0).round() as i64);
                        should_emit = true;
                    }
                }
            } else if line.starts_with("progress=end") {
                state.progress = 0.99;
                state.detail_text = "收尾中…".to_string();
                should_emit = true;
            } else if line.starts_with("Error")
                || line.contains("Error opening")
                || line.contains("Invalid data found")
            {
                state.detail_text = line.to_string();
            }
        }
        if should_emit {
            self.emit_update(emit);
        }
    }
}

/// 音频提取任务。
#[derive(Clone)]
pub struct ExtractJob {
    inner: Arc<Inner>,
}

impl ExtractJob {
    pub fn new(id: String, source_path: PathBuf, output_path: PathBuf, format: String) -> Self {
        let id = if id.is_empty() { gen_id() } else { id };
        ExtractJob {
            inner: Arc::new(Inner {
                id,
                source_path,
                output_path,
                format,
                state: Mutex::new(State {
                    status: "queued".to_string(),
                    progress: 0.0,
                    detail_text: "等待开始".to_string(),
                    log_text: String::new(),
                    duration: 0.0,
                    done_notified: false,
                }),
                child: Mutex::new(None),
                cancelled: AtomicBool::new(false),
                ctx_cancel: Mutex::new(None),
                emit: Mutex::new(None),
            }),
        }
    }

    /// 重试用副本：同源同目标同格式，换一个新 id。
    pub fn duplicate(&self) -> Self {
        ExtractJob::new(
            gen_id(),
            self.inner.source_path.clone(),
            self.inner.output_path.clone(),
            self.inner.format.clone(),
        )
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

    pub fn format(&self) -> &str {
        &self.inner.format
    }

    /// 是否已通知过终态（对应 JS 的 `doneNotified`）。
    pub fn is_done(&self) -> bool {
        self.inner.is_done()
    }

    /// 启动 ffmpeg：同步完成前置校验并置为 running，子进程与读流在后台线程里跑。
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

        let spec = match audio_format(&inner.format) {
            Some(spec) => spec,
            None => {
                let label = if inner.format.is_empty() {
                    "未选择"
                } else {
                    inner.format.as_str()
                };
                {
                    let mut state = lock(&inner.state);
                    state.status = "failed".to_string();
                    state.detail_text = format!("不支持的提取格式：{label}");
                }
                inner.emit_update(&ctx.emit);
                inner.finish();
                return;
            }
        };

        let args = build_args(spec, &inner.source_path, &inner.output_path);
        {
            let mut state = lock(&inner.state);
            state.status = "running".to_string();
            state.detail_text = "读取音轨…".to_string();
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

    let cancelled = inner.is_cancelled() || lock(&inner.state).status == "cancelled";
    if cancelled {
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
        let detail = inner.failure_hint().unwrap_or_else(|| {
            format!(
                "ffmpeg 退出码 {}",
                exit_code
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "null".to_string())
            )
        });
        let mut state = lock(&inner.state);
        state.status = "failed".to_string();
        state.detail_text = detail;
    }
    inner.emit_update(&ctx.emit);
    inner.finish();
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
        pump_lines(
            reader,
            move |line: String| inner.on_line(&line, &emit),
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
                        let line = decode_buffer(&buf);
                        buf.clear();
                        on_line(line);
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

    fn dummy_emitter() -> Emitter {
        Arc::new(|_: &str, _: Value| {})
    }

    #[test]
    fn parse_time_ok() {
        assert_eq!(parse_time("00:00:12.500"), Some(12.5));
        assert_eq!(parse_time("01:02:03"), Some(3723.0));
        assert_eq!(parse_time(" 00:01:00 "), Some(60.0));
    }

    #[test]
    fn parse_time_invalid() {
        assert_eq!(parse_time("12:30"), None);
        assert_eq!(parse_time("N/A"), None);
        assert_eq!(parse_time("aa:bb:cc"), None);
    }

    #[test]
    fn format_label_fallback() {
        assert_eq!(format_label("m4a"), "M4A");
        assert_eq!(format_label("mp3"), "MP3");
        assert_eq!(format_label("flac"), "flac");
        assert_eq!(format_label(""), "未知");
    }

    #[test]
    fn duration_regex_behaviour() {
        assert_eq!(
            capture_duration("  Duration: 00:01:02.50, start: 0.000000, bitrate: 128 kb/s"),
            Some("00:01:02.50")
        );
        assert_eq!(capture_duration("  Duration: N/A, bitrate: N/A"), None);
        assert_eq!(capture_duration("no marker here"), None);
    }

    #[test]
    fn build_args_order() {
        let spec = audio_format("mp3").unwrap();
        let args = build_args(
            spec,
            Path::new("C:\\in\\a.mp4"),
            Path::new("C:\\out\\a.mp3"),
        );
        assert_eq!(
            args,
            vec![
                "-hide_banner",
                "-nostdin",
                "-y",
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
    }

    #[test]
    fn snapshot_fields() {
        let job = ExtractJob::new(
            "j1".to_string(),
            PathBuf::from("C:\\in\\a.mp4"),
            PathBuf::from("C:\\out\\a.m4a"),
            "m4a".to_string(),
        );
        let value = job.snapshot();
        assert_eq!(value["id"], "j1");
        assert_eq!(value["sourceName"], "a.mp4");
        assert_eq!(value["formatLabel"], "M4A");
        assert_eq!(value["status"], "queued");
        assert_eq!(value["statusText"], "排队中");
        assert_eq!(value["progress"], 0.0);
        assert_eq!(value["detailText"], "等待开始");
        assert_eq!(value["outputPath"], "C:\\out\\a.m4a");
    }

    #[test]
    fn cancel_before_start() {
        let job = ExtractJob::new(
            "j2".to_string(),
            PathBuf::from("C:\\in\\a.mp4"),
            PathBuf::from("C:\\out\\a.m4a"),
            "m4a".to_string(),
        );
        job.cancel();
        assert_eq!(job.status(), "cancelled");
        assert_eq!(job.snapshot()["detailText"], "已取消");
        assert!(job.is_done());
    }

    #[test]
    fn start_with_bad_format_fails() {
        let job = ExtractJob::new(
            "j3".to_string(),
            PathBuf::from("C:\\in\\a.mp4"),
            PathBuf::from("C:\\out\\a.flac"),
            "flac".to_string(),
        );
        job.start(JobCtx::new("j3".to_string(), dummy_emitter()));
        assert_eq!(job.status(), "failed");
        let detail = job.snapshot()["detailText"]
            .as_str()
            .unwrap_or("")
            .to_string();
        assert!(detail.contains("不支持的提取格式") || detail == "找不到 ffmpeg");
    }

    #[test]
    fn file_size_text_missing_file() {
        assert_eq!(file_size_text(Path::new("C:\\not-exist-xyz.bin")), "完成");
    }

    #[test]
    fn tail_keeps_last_chars() {
        assert_eq!(tail_chars("abcdef", 3), "def");
        assert_eq!(tail_chars("abc", 3), "abc");
    }
}
