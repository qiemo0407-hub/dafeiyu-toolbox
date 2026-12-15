//! 下载任务：一个任务 = 一个 yt-dlp 子进程 + 从 stdout 解析的进度（1:1 移植 `lib/downloadTask.js`）。

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{json, Value};

use crate::decode::decode_buffer;
use crate::task::JobCtx;
use crate::tools;

pub const STATUS_QUEUED: &str = "queued";
pub const STATUS_RUNNING: &str = "running";
pub const STATUS_MERGING: &str = "merging";
pub const STATUS_FINISHED: &str = "finished";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_CANCELLED: &str = "cancelled";

pub const CHANNEL_TASK_UPDATE: &str = "task:update";

/// 状态文案。
pub fn status_text(status: &str) -> &'static str {
    match status {
        STATUS_QUEUED => "排队中",
        STATUS_RUNNING => "下载中",
        STATUS_MERGING => "处理中",
        STATUS_FINISHED => "已完成",
        STATUS_FAILED => "失败",
        STATUS_CANCELLED => "已取消",
        _ => "",
    }
}

pub fn is_active(status: &str) -> bool {
    status == STATUS_RUNNING || status == STATUS_MERGING
}

pub fn is_finished(status: &str) -> bool {
    status == STATUS_FINISHED || status == STATUS_FAILED || status == STATUS_CANCELLED
}

/// 建任务用的参数（对应 JS 构造函数的 opts）。
#[derive(Debug, Clone)]
pub struct DownloadOpts {
    pub id: String,
    pub url: String,
    pub title: String,
    pub quality_text: String,
    pub format_selector: String,
    pub audio_only: bool,
    pub cookies_browser: Option<String>,
    pub cookie_file_path: Option<String>,
    /// mp3/wav；m4a 不传（直接拷贝）；"original" 保留原始音频流
    pub audio_format_arg: Option<String>,
    pub playlist: bool,
    pub output_dir: String,
    pub output_template: Option<String>,
    pub rate_limit_kb: f64,
    pub ytdlp_path: PathBuf,
    pub ffmpeg_path: Option<PathBuf>,
}

impl Default for DownloadOpts {
    fn default() -> Self {
        DownloadOpts {
            id: String::new(),
            url: String::new(),
            title: String::new(),
            quality_text: String::new(),
            format_selector: String::new(),
            audio_only: false,
            cookies_browser: None,
            cookie_file_path: None,
            audio_format_arg: None,
            playlist: false,
            output_dir: String::new(),
            output_template: None,
            rate_limit_kb: 0.0,
            ytdlp_path: PathBuf::new(),
            ffmpeg_path: None,
        }
    }
}

struct State {
    id: String,
    url: String,
    title: String,
    quality_text: String,
    format_selector: String,
    audio_only: bool,
    cookies_browser: Option<String>,
    cookie_file_path: Option<String>,
    audio_format_arg: Option<String>,
    playlist: bool,
    output_dir: String,
    output_template: Option<String>,
    rate_limit_kb: f64,
    site: String,
    ytdlp_path: PathBuf,
    ffmpeg_path: Option<PathBuf>,

    status: &'static str,
    progress: f64,
    speed_text: String,
    eta_text: String,
    detail_text: String,
    output_path: Option<String>,
    log_text: String,

    child: Option<Arc<Mutex<Child>>>,
    cancelled: bool,
    done_notified: bool,
    emitter: Option<crate::task::Emitter>,
    cancel_flag: Option<Arc<AtomicBool>>,

    // 进度合并：B 站音视频分离，yt-dlp 会依次下 1~2 路流，
    // 每路都是 0→100%，需要按路数折算成整体进度。
    expected_streams: usize,
    completed_streams: usize,
    stream_counted: bool,
    /// yt-dlp 报出的失败原因（不被后续进度行覆盖）
    error_text: Option<String>,
    playlist_index: i64,
    playlist_total: i64,
}

impl State {
    fn snapshot_value(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "qualityText": self.quality_text,
            "status": self.status,
            "statusText": status_text(self.status),
            "progress": self.progress,
            "speedText": self.speed_text,
            "etaText": self.eta_text,
            "detailText": self.detail_text,
            "outputPath": self.output_path,
            "url": self.url,
            "site": self.site,
        })
    }

    fn push_log(&mut self, line: &str) {
        self.log_text.push_str(line);
        self.log_text.push('\n');
        if self.log_text.chars().count() > 40_000 {
            let total = self.log_text.chars().count();
            let skip = total - 20_000;
            self.log_text = self.log_text.chars().skip(skip).collect();
        }
    }

    fn last_error_line(&self) -> Option<String> {
        self.log_text
            .split('\n')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .filter_map(strip_error_prefix)
            .last()
            .map(|s| s.to_string())
    }

    /// 参数拼装（逐字照搬 JS makeArguments）。
    fn make_arguments(&self) -> Vec<String> {
        let mut args: Vec<String> = vec![
            "--newline".into(),
            "--no-warnings".into(),
            "--socket-timeout".into(),
            "20".into(),
            "--retries".into(),
            "5".into(),
            "--concurrent-fragments".into(),
            "4".into(),
            "-f".into(),
        ];
        args.push(self.format_selector.clone());

        if self.rate_limit_kb > 0.0 {
            args.push("--limit-rate".into());
            args.push(format!("{}K", self.rate_limit_kb.round() as i64));
        }

        if self.audio_only {
            if self.audio_format_arg.as_deref() != Some("original") {
                // 不调用提取/转码后处理器，保留平台返回的原始音频流。
                args.push("-x".into());
                let format = self
                    .audio_format_arg
                    .clone()
                    .unwrap_or_else(|| "m4a".into());
                args.push("--audio-format".into());
                args.push(format.clone());
                if format == "mp3" {
                    args.push("--audio-quality".into());
                    args.push("320k".into());
                }
            }
        } else {
            args.push("--merge-output-format".into());
            args.push("mp4/mkv".into());
        }

        // -o 模板用绝对路径，避免 cwd 含中文出错。
        let template = match &self.output_template {
            Some(template) => template.clone(),
            None => Path::new(&self.output_dir)
                .join("%(title)s [%(id)s].%(ext)s")
                .to_string_lossy()
                .to_string(),
        };
        args.push("-o".into());
        args.push(template);

        if let Some(ffmpeg) = &self.ffmpeg_path {
            args.push("--ffmpeg-location".into());
            args.push(ffmpeg.to_string_lossy().to_string());
        }
        // 优先用扫码登录的 cookie 文件，其次用浏览器 cookie
        let cookie_file_ok = self
            .cookie_file_path
            .as_deref()
            .map(|path| !path.is_empty() && Path::new(path).exists())
            .unwrap_or(false);
        if cookie_file_ok {
            args.push("--cookies".into());
            args.push(self.cookie_file_path.clone().unwrap_or_default());
        } else if let Some(browser) = &self.cookies_browser {
            args.push("--cookies-from-browser".into());
            args.push(browser.clone());
        }

        args.push(if self.playlist {
            "--yes-playlist".into()
        } else {
            "--no-playlist".into()
        });
        args.push(self.url.clone());
        args
    }

    /// 输出行解析（照搬 JS handleLine）。返回是否需要向前端推一次状态。
    fn handle_line(&mut self, raw: &str) -> bool {
        let line = raw.trim();
        if line.is_empty() {
            return false;
        }
        self.push_log(line);

        // 已判定失败后，只继续收集错误信息，不再让重试的进度行覆盖失败原因
        if self.status == STATUS_FAILED {
            if let Some(reason) = strip_error_prefix(line) {
                self.error_text = Some(reason.to_string());
                self.detail_text = reason.to_string();
                return true;
            }
            return false;
        }

        // 音视频分片合并后，yt-dlp 会删掉原始分片，
        // 真正的成品路径只出现在 [Merger] 这一行，必须单独解析。
        if line.starts_with("[Merger]") && line.contains("Merging formats into") {
            if let Some(caps) = merger_into_re().captures(line) {
                self.output_path = Some(caps[1].to_string());
                return true;
            }
            return false;
        }

        if line.starts_with("[info]") {
            if let Some(caps) = formats_re().captures(line) {
                // 形如 "137, 140" 或 "137+140"，逗号和加号都当分隔符
                let pieces: Vec<&str> = caps[1]
                    .split(|c| c == ',' || c == '+')
                    .filter(|s| !s.is_empty())
                    .collect();
                if !pieces.is_empty() {
                    self.expected_streams = pieces.len();
                }
            }
            return true;
        }

        if line.starts_with("[download]") {
            // 合集下载时按条目折算总进度
            if let Some(caps) = playlist_item_re().captures(line) {
                self.playlist_index = caps[1].parse::<i64>().unwrap_or(0).max(1);
                self.playlist_total = caps[2].parse::<i64>().unwrap_or(0).max(1);
                self.completed_streams = 0;
                self.stream_counted = false;
                self.detail_text = format!("第 {}/{} 个", self.playlist_index, self.playlist_total);
                return true;
            }

            if let Some(caps) = percent_re().captures(line) {
                let fraction = caps[1]
                    .parse::<f64>()
                    .map(|v| (v / 100.0).clamp(0.0, 1.0))
                    .unwrap_or(0.0);
                if fraction >= 0.999 && !self.stream_counted {
                    self.stream_counted = true;
                    self.completed_streams += 1;
                }
                let streams = self.expected_streams.max(1) as f64;
                let current = if self.stream_counted { 0.0 } else { fraction };
                let entry_fraction = ((self.completed_streams as f64 + current) / streams).min(1.0);
                let overall = if self.playlist_total > 1 {
                    (self.playlist_index as f64 - 1.0 + entry_fraction) / self.playlist_total as f64
                } else {
                    entry_fraction
                };
                self.progress = overall.clamp(0.0, 0.99);
            }
            if let Some(caps) = speed_re().captures(line) {
                self.speed_text = caps[1].trim().to_string();
                self.eta_text = caps[2].trim().to_string();
            }
            if let Some(index) = line.find("Destination:") {
                let rest = line[index + "Destination:".len()..].trim();
                if !rest.is_empty() {
                    self.output_path = Some(rest.to_string());
                }
                self.stream_counted = false;
                let mut labels = Vec::new();
                if self.playlist_total > 1 {
                    labels.push(format!("{}/{}", self.playlist_index, self.playlist_total));
                }
                if self.expected_streams > 1 {
                    labels.push(format!(
                        "第 {}/{} 路",
                        (self.completed_streams + 1).min(self.expected_streams),
                        self.expected_streams
                    ));
                }
                self.detail_text = if labels.is_empty() {
                    "正在下载".to_string()
                } else {
                    labels.join(" · ")
                };
            }
            if line.contains("has already been downloaded") {
                self.progress = 1.0;
                self.detail_text = "文件已存在".to_string();
                // 这行里带着成品路径，解析出来，否则任务没有「显示」入口
                let name = already_downloaded_prefix_re().replace(line, "").to_string();
                let name = already_downloaded_suffix_re()
                    .replace(&name, "")
                    .trim()
                    .to_string();
                if !name.is_empty() {
                    let candidate = if Path::new(&name).is_absolute() {
                        PathBuf::from(&name)
                    } else {
                        Path::new(&self.output_dir).join(&name)
                    };
                    if candidate.exists() {
                        self.output_path = Some(candidate.to_string_lossy().to_string());
                    }
                }
            }
            return true;
        }

        if line.starts_with("[Merger]") {
            self.status = STATUS_MERGING;
            self.progress = 0.99;
            self.detail_text = "合并音视频…".to_string();
            if let Some(caps) = merger_tail_re().captures(line) {
                self.output_path = Some(caps[1].to_string());
            }
            return true;
        }

        if line.starts_with("[ExtractAudio]") || line.starts_with("[FixupM4a]") {
            self.status = STATUS_MERGING;
            self.progress = 0.99;
            self.detail_text = "抽取音频…".to_string();
            if let Some(caps) = destination_re().captures(line) {
                self.output_path = Some(caps[1].trim().to_string());
            }
            return true;
        }

        if line.starts_with("[ffmpeg]") {
            self.detail_text = "ffmpeg 处理中…".to_string();
            return true;
        }

        if let Some(reason) = strip_error_prefix(line) {
            self.error_text = Some(reason.to_string());
            self.detail_text = reason.to_string();
            self.status = STATUS_FAILED;
            return true;
        }

        false
    }

    fn handle_termination(&mut self, code: i32) {
        self.child = None;

        if self.cancelled || self.status == STATUS_CANCELLED {
            self.status = STATUS_CANCELLED;
            self.detail_text = "已取消".to_string();
        } else if self.status == STATUS_FAILED {
            // 失败原因优先于退出码，别让用户只看到「第 1/2 路」这种进度文案
            self.detail_text = self
                .error_text
                .clone()
                .or_else(|| self.last_error_line())
                .unwrap_or_else(|| format!("yt-dlp 退出码 {code}"));
        } else if code == 0 {
            self.status = STATUS_FINISHED;
            self.progress = 1.0;
            self.speed_text.clear();
            self.eta_text.clear();
            self.detail_text = if self.output_path.is_some() {
                "已保存".to_string()
            } else {
                "已完成".to_string()
            };
        } else {
            self.status = STATUS_FAILED;
            self.detail_text = self
                .last_error_line()
                .unwrap_or_else(|| format!("yt-dlp 退出码 {code}"));
        }

        self.done_notified = true;
    }
}

fn strip_error_prefix(text: &str) -> Option<&str> {
    text.strip_prefix("ERROR:").map(|rest| rest.trim_start())
}

fn merger_into_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"Merging formats into\s+"(.+)"\s*$"#).unwrap())
}

fn formats_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"format\(s\):\s*(.+)$").unwrap())
}

fn playlist_item_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"Downloading item (\d+) of (\d+)").unwrap())
}

fn percent_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([0-9]+(?:\.[0-9]+)?)%").unwrap())
}

fn speed_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"at\s+(.+?)\s+ETA\s+([0-9:]+|Unknown)").unwrap())
}

fn already_downloaded_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[[^\]]+\]\s*").unwrap())
}

fn already_downloaded_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s*has already been downloaded\s*$").unwrap())
}

fn merger_tail_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"into "(.+)"$"#).unwrap())
}

fn destination_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"Destination:\s*(.+)$").unwrap())
}

fn generate_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let suffix = rand::random::<u32>() % 1_000_000;
    format!("{millis}-{suffix}")
}

/// 一个下载任务。内部状态 `Arc<Mutex<State>>`，可从任意线程读写。
pub struct DownloadTask {
    state: Arc<Mutex<State>>,
}

impl DownloadTask {
    pub fn new(opts: DownloadOpts) -> Self {
        let id = if opts.id.trim().is_empty() {
            generate_id()
        } else {
            opts.id
        };
        let title = if opts.title.is_empty() {
            "未命名".to_string()
        } else {
            opts.title
        };
        let state = State {
            id,
            url: opts.url,
            title,
            quality_text: opts.quality_text,
            format_selector: opts.format_selector,
            audio_only: opts.audio_only,
            cookies_browser: opts.cookies_browser,
            cookie_file_path: opts.cookie_file_path,
            audio_format_arg: opts.audio_format_arg,
            playlist: opts.playlist,
            output_dir: opts.output_dir,
            output_template: opts.output_template,
            rate_limit_kb: if opts.rate_limit_kb > 0.0 {
                opts.rate_limit_kb
            } else {
                0.0
            },
            site: "bilibili".to_string(),
            ytdlp_path: opts.ytdlp_path,
            ffmpeg_path: opts.ffmpeg_path,

            status: STATUS_QUEUED,
            progress: 0.0,
            speed_text: String::new(),
            eta_text: String::new(),
            detail_text: "等待开始".to_string(),
            output_path: None,
            log_text: String::new(),

            child: None,
            cancelled: false,
            done_notified: false,
            emitter: None,
            cancel_flag: None,

            expected_streams: 1,
            completed_streams: 0,
            stream_counted: false,
            error_text: None,
            playlist_index: 1,
            playlist_total: 1,
        };
        DownloadTask {
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// 复制一个配置相同、状态全新的任务（对应 JS duplicate，用于「重试」）。
    pub fn duplicate(&self) -> DownloadTask {
        let state = lock(&self.state);
        let fresh = State {
            id: generate_id(),
            url: state.url.clone(),
            title: state.title.clone(),
            quality_text: state.quality_text.clone(),
            format_selector: state.format_selector.clone(),
            audio_only: state.audio_only,
            cookies_browser: state.cookies_browser.clone(),
            cookie_file_path: state.cookie_file_path.clone(),
            audio_format_arg: state.audio_format_arg.clone(),
            playlist: state.playlist,
            output_dir: state.output_dir.clone(),
            output_template: state.output_template.clone(),
            rate_limit_kb: state.rate_limit_kb,
            site: state.site.clone(),
            ytdlp_path: state.ytdlp_path.clone(),
            ffmpeg_path: state.ffmpeg_path.clone(),

            status: STATUS_QUEUED,
            progress: 0.0,
            speed_text: String::new(),
            eta_text: String::new(),
            detail_text: "等待开始".to_string(),
            output_path: None,
            log_text: String::new(),

            child: None,
            cancelled: false,
            done_notified: false,
            emitter: None,
            cancel_flag: None,

            expected_streams: 1,
            completed_streams: 0,
            stream_counted: false,
            error_text: None,
            playlist_index: 1,
            playlist_total: 1,
        };
        DownloadTask {
            state: Arc::new(Mutex::new(fresh)),
        }
    }

    /// 前端 / 队列用的 JSON 视图，字段名与 JS `toPlain()` 完全一致。
    pub fn snapshot(&self) -> Value {
        lock(&self.state).snapshot_value()
    }

    pub fn status(&self) -> String {
        lock(&self.state).status.to_string()
    }

    pub fn id(&self) -> String {
        lock(&self.state).id.clone()
    }

    pub fn url(&self) -> String {
        lock(&self.state).url.clone()
    }

    pub fn output_path(&self) -> Option<String> {
        lock(&self.state).output_path.clone()
    }

    /// 对应 `download:log`：完整日志文本。
    pub fn log_text(&self) -> String {
        lock(&self.state).log_text.clone()
    }

    pub fn finished(&self) -> bool {
        is_finished(lock(&self.state).status)
    }

    /// 取消：真正杀掉 yt-dlp 子进程；还没启动就直接置为已取消。
    pub fn cancel(&self) {
        let (child, emitter) = {
            let mut state = lock(&self.state);
            state.cancelled = true;
            if let Some(flag) = &state.cancel_flag {
                flag.store(true, Ordering::SeqCst);
            }
            (state.child.clone(), state.emitter.clone())
        };
        if let Some(child) = child {
            // Windows 上 kill 默认是 TerminateProcess，够用
            let mut proc = child.lock().unwrap_or_else(|e| e.into_inner());
            let _ = proc.kill();
        } else {
            let payload = {
                let mut state = lock(&self.state);
                state.status = STATUS_CANCELLED;
                state.detail_text = "已取消".to_string();
                state.done_notified = true;
                state.snapshot_value()
            };
            if let Some(emit) = emitter {
                emit(CHANNEL_TASK_UPDATE, payload);
            }
        }
    }

    /// 立即返回；内部起线程跑 yt-dlp，进度通过 `ctx.send("task:update", snapshot)` 推送。
    pub fn start(&self, ctx: JobCtx) {
        {
            let mut state = lock(&self.state);
            // Reserve the slot before the queue pump scans for the next job.
            if state.status != STATUS_QUEUED || state.cancelled {
                return;
            }
            state.status = STATUS_RUNNING;
            state.emitter = Some(ctx.emit.clone());
            state.cancel_flag = Some(ctx.cancel.clone());
        }

        let ytdlp_path = lock(&self.state).ytdlp_path.clone();
        if !ytdlp_path.is_file() {
            {
                let mut state = lock(&self.state);
                state.status = STATUS_FAILED;
                state.detail_text = "找不到 yt-dlp 可执行文件".to_string();
                state.done_notified = true;
            }
            emit_snapshot(&self.state);
            return;
        }

        {
            let state = lock(&self.state);
            let _ = fs::create_dir_all(&state.output_dir);
        }

        let state = self.state.clone();
        thread::spawn(move || run_task(state, ctx));
    }
}

fn lock(state: &Arc<Mutex<State>>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit_snapshot(state: &Arc<Mutex<State>>) {
    let (emitter, payload) = {
        let state = lock(state);
        (state.emitter.clone(), state.snapshot_value())
    };
    if let Some(emit) = emitter {
        emit(CHANNEL_TASK_UPDATE, payload);
    }
}

fn run_task(state: Arc<Mutex<State>>, ctx: JobCtx) {
    let args = lock(&state).make_arguments();
    let ytdlp_path = lock(&state).ytdlp_path.clone();

    // windowsHide: true 等价 CREATE_NO_WINDOW，避免每个任务闪黑窗
    // PYTHONIOENCODING/PYTHONUTF8：让 yt-dlp 用 UTF-8 输出，中文路径不再乱码
    let mut cmd = Command::new(&ytdlp_path);
    cmd.args(&args)
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tools::hidden(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => {
            {
                let mut state = lock(&state);
                state.status = STATUS_FAILED;
                state.detail_text = format!("启动失败：{error}");
                state.child = None;
                state.done_notified = true;
            }
            emit_snapshot(&state);
            return;
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));

    {
        let mut state = lock(&state);
        state.child = Some(child.clone());
        state.status = STATUS_RUNNING;
        state.detail_text = "连接中…".to_string();
    }
    emit_snapshot(&state);

    // stderr 单独切行：混在一个缓冲区里会出现跨流的半行拼接，导致 ERROR 行被破坏。
    let err_state = state.clone();
    let err_cancel = ctx.cancel.clone();
    let err_reader =
        stderr.map(|pipe| thread::spawn(move || read_lines(pipe, &err_state, &err_cancel)));

    // 取消监视：下载卡住没有输出时也能及时杀掉子进程。
    let mon_state = state.clone();
    let mon_cancel = ctx.cancel.clone();
    let mon_child = child.clone();
    let monitor = thread::spawn(move || loop {
        if mon_cancel.load(Ordering::SeqCst) {
            let mut proc = mon_child.lock().unwrap_or_else(|e| e.into_inner());
            let _ = proc.kill();
            break;
        }
        if lock(&mon_state).child.is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(80));
    });

    if let Some(pipe) = stdout {
        read_lines(pipe, &state, &ctx.cancel);
    }

    let code = {
        let mut proc = child.lock().unwrap_or_else(|e| e.into_inner());
        proc.wait()
            .map(|status| status.code().unwrap_or(-1))
            .unwrap_or(-1)
    };
    if let Some(reader) = err_reader {
        let _ = reader.join();
    }
    {
        let mut state = lock(&state);
        state.handle_termination(code);
    }
    emit_snapshot(&state);
    let _ = monitor.join();
}

/// 按字节切行再解码（多字节中文可能正好被管道从中间截断）。
fn read_lines<R: Read>(mut pipe: R, state: &Arc<Mutex<State>>, cancel: &Arc<AtomicBool>) {
    let mut chunk = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::with_capacity(8192);
    loop {
        let read = match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        pending.extend_from_slice(&chunk[..read]);

        let mut consumed_to = 0usize;
        while let Some(offset) = pending[consumed_to..].iter().position(|b| *b == b'\n') {
            let end = consumed_to + offset;
            let line = decode_buffer(&pending[consumed_to..end]);
            consumed_to = end + 1;
            let changed = {
                let mut state = lock(state);
                state.handle_line(&line)
            };
            if changed {
                emit_snapshot(state);
            }
        }
        if consumed_to > 0 {
            pending.drain(..consumed_to);
        }

        if cancel.load(Ordering::SeqCst) {
            let child = { lock(state).child.clone() };
            if let Some(child) = child {
                let mut proc = child.lock().unwrap_or_else(|e| e.into_inner());
                let _ = proc.kill();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_task() -> DownloadTask {
        DownloadTask::new(DownloadOpts {
            url: "https://www.bilibili.com/video/BV1xx411c7mD".to_string(),
            format_selector: "bv*+ba".to_string(),
            output_dir: std::env::temp_dir().to_string_lossy().to_string(),
            ..Default::default()
        })
    }

    fn feed(task: &DownloadTask, lines: &[&str]) {
        let mut state = lock(&task.state);
        for line in lines {
            state.handle_line(line);
        }
    }

    #[test]
    fn snapshot_fields_match_js_plain() {
        let task = test_task();
        let snap = task.snapshot();
        assert_eq!(snap["status"], "queued");
        assert_eq!(snap["statusText"], "排队中");
        assert_eq!(snap["title"], "未命名");
        assert_eq!(snap["detailText"], "等待开始");
        assert_eq!(snap["progress"], 0.0);
        assert_eq!(snap["site"], "bilibili");
        assert!(snap["outputPath"].is_null());
        for key in [
            "id",
            "title",
            "qualityText",
            "status",
            "statusText",
            "progress",
            "speedText",
            "etaText",
            "detailText",
            "outputPath",
            "url",
            "site",
        ] {
            assert!(snap.get(key).is_some(), "缺少字段 {key}");
        }
        assert_eq!(snap.as_object().unwrap().len(), 12);
        assert_eq!(task.status(), "queued");
        assert!(!task.finished());
    }

    #[test]
    fn progress_line_parsing() {
        let task = test_task();
        let changed = {
            let mut state = lock(&task.state);
            state.handle_line("[download]  12.3% of  10.00MiB at  1.20MiB/s ETA 00:08")
        };
        assert!(changed);
        let state = lock(&task.state);
        assert!((state.progress - 0.123).abs() < 1e-9);
        assert_eq!(state.speed_text, "1.20MiB/s");
        assert_eq!(state.eta_text, "00:08");
        assert!(state.log_text.contains("12.3%"));
    }

    #[test]
    fn multi_stream_progress_and_labels() {
        let task = test_task();
        feed(
            &task,
            &[
                "[info] 294233: Downloading 1 format(s): 137+140",
                "[download] Destination: D:/v/part.f137.mp4",
                "[download] 100% of 5.00MiB in 00:01",
                "[download] Destination: D:/v/part.f140.m4a",
                "[download]  50.0% of 1.00MiB at 1.00MiB/s ETA 00:00",
            ],
        );
        let state = lock(&task.state);
        assert_eq!(state.expected_streams, 2);
        // 第一路下完计 1，第二路 50% → (1 + 0.5) / 2 = 0.75
        assert!((state.progress - 0.75).abs() < 1e-9);
        assert_eq!(state.detail_text, "第 2/2 路");
    }

    #[test]
    fn playlist_progress() {
        let task = test_task();
        feed(
            &task,
            &[
                "[download] Downloading item 2 of 4",
                "[download]  50.0% of 1.00MiB at 1.00MiB/s ETA 00:01",
            ],
        );
        let state = lock(&task.state);
        assert_eq!(state.playlist_index, 2);
        assert_eq!(state.playlist_total, 4);
        // (2 - 1 + 0.5) / 4
        assert!((state.progress - 0.375).abs() < 1e-9);
    }

    #[test]
    fn progress_capped_below_one() {
        let task = test_task();
        feed(&task, &["[download] 100% of 1.00MiB in 00:01"]);
        let state = lock(&task.state);
        assert_eq!(state.progress, 0.99);
    }

    #[test]
    fn already_downloaded_sets_path() {
        let dir = std::env::temp_dir();
        let file = dir.join(format!("dafeiyu-test-{}.mp4", std::process::id()));
        fs::write(&file, b"x").unwrap();
        let task = test_task();
        feed(
            &task,
            &[&format!(
                "[download] {} has already been downloaded",
                file.to_string_lossy()
            )],
        );
        let state = lock(&task.state);
        assert_eq!(state.progress, 1.0);
        assert_eq!(state.detail_text, "文件已存在");
        assert_eq!(
            state.output_path.clone().unwrap(),
            file.to_string_lossy().to_string()
        );
        let _ = fs::remove_file(&file);
    }

    #[test]
    fn merger_and_audio_stages() {
        let task = test_task();
        feed(
            &task,
            &[
                "[Merger] Merging formats into \"D:/v/out.mp4\"",
                "[ExtractAudio] Destination: D:/v/out.m4a",
            ],
        );
        {
            let state = lock(&task.state);
            assert_eq!(state.output_path.as_deref(), Some("D:/v/out.m4a"));
            assert_eq!(state.status, STATUS_MERGING);
            assert_eq!(state.progress, 0.99);
            assert_eq!(state.detail_text, "抽取音频…");
        }

        feed(&task, &["[ffmpeg] Post-processor running"]);
        assert_eq!(lock(&task.state).detail_text, "ffmpeg 处理中…");
    }

    #[test]
    fn merger_output_path_captured() {
        let task = test_task();
        feed(&task, &["[Merger] Merging formats into \"D:/v/final.mp4\""]);
        let state = lock(&task.state);
        assert_eq!(state.output_path.as_deref(), Some("D:/v/final.mp4"));
    }

    #[test]
    fn error_line_wins_over_later_progress() {
        let task = test_task();
        feed(
            &task,
            &[
                "[download]  20.0% of 1MiB at 1MiB/s ETA 00:01",
                "ERROR: [BiliBili] Unable to download JSON metadata",
                "[download]  30.0% of 1MiB at 1MiB/s ETA 00:01",
            ],
        );
        let state = lock(&task.state);
        assert_eq!(state.status, STATUS_FAILED);
        assert_eq!(
            state.error_text.as_deref(),
            Some("[BiliBili] Unable to download JSON metadata")
        );
        assert_eq!(
            state.detail_text,
            "[BiliBili] Unable to download JSON metadata"
        );
        assert!((state.progress - 0.2).abs() < 1e-9);
    }

    #[test]
    fn termination_transitions() {
        let task = test_task();
        feed(&task, &["[download] Destination: D:/v/a.mp4"]);
        {
            let mut state = lock(&task.state);
            state.handle_termination(0);
        }
        {
            let state = lock(&task.state);
            assert_eq!(state.status, STATUS_FINISHED);
            assert_eq!(state.progress, 1.0);
            assert_eq!(state.detail_text, "已保存");
            assert!(state.done_notified);
        }

        let failed = test_task();
        feed(&failed, &["ERROR: something broke"]);
        {
            let mut state = lock(&failed.state);
            state.handle_termination(1);
        }
        let state = lock(&failed.state);
        assert_eq!(state.status, STATUS_FAILED);
        assert_eq!(state.detail_text, "something broke");
    }

    #[test]
    fn termination_without_output_path_and_exit_code_fallback() {
        let task = test_task();
        {
            let mut state = lock(&task.state);
            state.handle_termination(0);
        }
        assert_eq!(lock(&task.state).detail_text, "已完成");

        let task = test_task();
        {
            let mut state = lock(&task.state);
            state.handle_termination(2);
        }
        let state = lock(&task.state);
        assert_eq!(state.status, STATUS_FAILED);
        assert_eq!(state.detail_text, "yt-dlp 退出码 2");
    }

    #[test]
    fn cancelled_termination() {
        let task = test_task();
        task.cancel();
        assert_eq!(task.status(), STATUS_CANCELLED);
        assert_eq!(task.snapshot()["detailText"], "已取消");

        let task = test_task();
        feed(&task, &["[download]  10.0% of 1MiB at 1MiB/s ETA 00:01"]);
        {
            let mut state = lock(&task.state);
            state.cancelled = true;
            state.handle_termination(-1);
        }
        let state = lock(&task.state);
        assert_eq!(state.status, STATUS_CANCELLED);
        assert_eq!(state.detail_text, "已取消");
    }

    #[test]
    fn log_is_truncated() {
        let task = test_task();
        {
            let mut state = lock(&task.state);
            for i in 0..3000 {
                state.handle_line(&format!("noise line {i:04} padding padding padding"));
            }
        }
        let log = task.log_text();
        assert!(log.chars().count() <= 40_000);
        assert!(log.chars().count() >= 20_000);
        assert!(log.contains("noise line 2999"));
        assert!(!log.contains("noise line 0000"));
    }

    fn args_of(opts: DownloadOpts) -> Vec<String> {
        DownloadTask::new(opts)
            .state
            .lock()
            .unwrap()
            .make_arguments()
    }

    #[test]
    fn arguments_for_video_download() {
        let args = args_of(DownloadOpts {
            url: "https://b/v".to_string(),
            format_selector: "bv*[height<=1080]+ba".to_string(),
            output_dir: "D:/videos".to_string(),
            ..Default::default()
        });
        assert_eq!(
            &args[..8],
            &[
                "--newline",
                "--no-warnings",
                "--socket-timeout",
                "20",
                "--retries",
                "5",
                "--concurrent-fragments",
                "4"
            ]
        );
        assert_eq!(args[8], "-f");
        assert_eq!(args[9], "bv*[height<=1080]+ba");
        assert!(args
            .windows(2)
            .any(|w| w == ["--merge-output-format", "mp4/mkv"]));
        assert!(args.contains(&"--no-playlist".to_string()));
        assert!(!args.contains(&"-x".to_string()));
        assert_eq!(args.last().unwrap(), "https://b/v");
        let template_index = args.iter().position(|a| a == "-o").unwrap();
        assert!(args[template_index + 1].ends_with("%(title)s [%(id)s].%(ext)s"));
    }

    #[test]
    fn arguments_for_audio_and_limits() {
        let args = args_of(DownloadOpts {
            url: "u".to_string(),
            format_selector: "ba[ext=m4a]/ba".to_string(),
            audio_only: true,
            audio_format_arg: Some("mp3".to_string()),
            rate_limit_kb: 1500.4,
            playlist: true,
            ffmpeg_path: Some(PathBuf::from("C:/bin/ffmpeg.exe")),
            ..Default::default()
        });
        assert!(args.windows(2).any(|w| w == ["--limit-rate", "1500K"]));
        assert!(args.contains(&"-x".to_string()));
        assert!(args.windows(2).any(|w| w == ["--audio-format", "mp3"]));
        assert!(args.windows(2).any(|w| w == ["--audio-quality", "320k"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--ffmpeg-location", "C:/bin/ffmpeg.exe"]));
        assert!(args.contains(&"--yes-playlist".to_string()));
        assert!(!args.iter().any(|a| a == "--merge-output-format"));

        let args = args_of(DownloadOpts {
            url: "u".to_string(),
            format_selector: "ba/bestaudio".to_string(),
            audio_only: true,
            audio_format_arg: Some("original".to_string()),
            ..Default::default()
        });
        assert!(!args.contains(&"-x".to_string()));
        assert!(!args.iter().any(|a| a == "--audio-format"));
        // m4a 不传格式参数时默认 m4a
        let args = args_of(DownloadOpts {
            url: "u".to_string(),
            format_selector: "ba[ext=m4a]/ba".to_string(),
            audio_only: true,
            ..Default::default()
        });
        assert!(args.windows(2).any(|w| w == ["--audio-format", "m4a"]));
        assert!(!args.iter().any(|a| a == "--audio-quality"));
    }

    #[test]
    fn arguments_prefer_cookie_file() {
        let dir = std::env::temp_dir();
        let cookie = dir.join(format!("dafeiyu-cookies-{}.txt", std::process::id()));
        fs::write(&cookie, b"cookie").unwrap();

        let args = args_of(DownloadOpts {
            url: "u".to_string(),
            format_selector: "s".to_string(),
            cookie_file_path: Some(cookie.to_string_lossy().to_string()),
            cookies_browser: Some("chrome".to_string()),
            ..Default::default()
        });
        assert!(args
            .windows(2)
            .any(|w| w[0] == "--cookies" && w[1] == cookie.to_string_lossy()));
        assert!(!args.contains(&"--cookies-from-browser".to_string()));

        let missing = dir.join("definitely-missing-cookies.txt");
        let args = args_of(DownloadOpts {
            url: "u".to_string(),
            format_selector: "s".to_string(),
            cookie_file_path: Some(missing.to_string_lossy().to_string()),
            cookies_browser: Some("chrome".to_string()),
            ..Default::default()
        });
        assert!(args
            .windows(2)
            .any(|w| w == ["--cookies-from-browser", "chrome"]));
        assert!(!args.contains(&"--cookies".to_string()));

        let args = args_of(DownloadOpts {
            url: "u".to_string(),
            format_selector: "s".to_string(),
            output_template: Some("D:/v/%(title)s.%(ext)s".to_string()),
            ..Default::default()
        });
        assert!(args
            .windows(2)
            .any(|w| w == ["-o", "D:/v/%(title)s.%(ext)s"]));
        let _ = fs::remove_file(&cookie);
    }

    #[test]
    fn duplicate_resets_runtime_state() {
        let task = test_task();
        feed(&task, &["[download] 40.0% of 1MiB at 1MiB/s ETA 00:01"]);
        {
            let mut state = lock(&task.state);
            state.handle_termination(0);
        }
        let copy = task.duplicate();
        let snap = copy.snapshot();
        assert_ne!(snap["id"], task.snapshot()["id"]);
        assert_eq!(snap["status"], "queued");
        assert_eq!(snap["detailText"], "等待开始");
        assert_eq!(snap["progress"], 0.0);
        assert_eq!(copy.log_text(), "");
        assert_eq!(snap["url"], task.snapshot()["url"]);
    }

    #[test]
    fn status_helpers() {
        assert!(is_active("running"));
        assert!(is_active("merging"));
        assert!(!is_active("queued"));
        assert!(is_finished("finished"));
        assert!(is_finished("failed"));
        assert!(is_finished("cancelled"));
        assert!(!is_finished("running"));
        assert_eq!(status_text("merging"), "处理中");
        assert_eq!(status_text("unknown"), "");
    }

    #[test]
    fn repeated_start_does_not_replace_active_job() {
        let task = test_task();
        lock(&task.state).status = STATUS_RUNNING;
        task.start(JobCtx::new(
            task.id(),
            std::sync::Arc::new(|_, _| panic!("unexpected restart")),
        ));
        assert_eq!(task.status(), STATUS_RUNNING);
        assert!(lock(&task.state).emitter.is_none());
    }

    #[test]
    fn missing_ytdlp_fails_fast() {
        let task = DownloadTask::new(DownloadOpts {
            url: "u".to_string(),
            format_selector: "s".to_string(),
            ytdlp_path: PathBuf::from("C:/definitely/missing/yt-dlp.exe"),
            ..Default::default()
        });
        let ctx = JobCtx::new(task.id(), Arc::new(|_: &str, _: Value| {}));
        task.start(ctx);
        assert_eq!(task.status(), STATUS_FAILED);
        assert_eq!(task.snapshot()["detailText"], "找不到 yt-dlp 可执行文件");
    }
}
