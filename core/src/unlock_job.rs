//! 音频解锁任务（移植自 `lib/unlockJob.js` + `main.js` 的 `startUnlock`）。
//!
//! 一个任务 = 一个 .ncm 文件的本地解密：状态机（queued → running → finished/failed/cancelled）、
//! 按百分点节流的进度推送、按元数据重命名、封面随解密一起导出、取消时清理半成品文件。

use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use rand::Rng;
use serde::Serialize;
use serde_json::{json, Value};

use crate::ncm;
use crate::task::JobCtx;

/// 单个任务的进度/状态更新（对应 JS `unlock:update`）。
pub const CHANNEL_UPDATE: &str = "unlock:update";
/// 任务列表变更（对应 JS `unlock:list`，由队列层在任务结束时发送）。
pub const CHANNEL_LIST: &str = "unlock:list";

const CHUNK_SIZE: u64 = 1024 * 1024;
const MAX_INDEX: i32 = 999;

// ---------------------------------------------------------------- 状态机

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Queued,
    Running,
    Finished,
    Failed,
    Cancelled,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Running => "running",
            Status::Finished => "finished",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Status::Queued => "排队中",
            Status::Running => "解锁中",
            Status::Finished => "已完成",
            Status::Failed => "失败",
            Status::Cancelled => "已取消",
        }
    }
}

/// 解析结果中任务真正需要的部分（对应 JS `parsed`）。
#[derive(Clone)]
struct Parsed {
    audio_offset: u64,
    image: Option<Vec<u8>>,
    is_png: bool,
    keystream: [u8; 256],
    audio_size: u64,
}

impl Parsed {
    fn from_header(header: ncm::Header) -> Self {
        let is_png = header.image_ext() == "png";
        Parsed {
            audio_offset: header.audio_offset,
            image: header.image,
            is_png,
            keystream: header.keystream,
            audio_size: header.audio_size,
        }
    }
}

struct State {
    id: String,
    source_path: PathBuf,
    output_path: PathBuf,
    /// 解析出的输出格式（mp3 / flac），用于 `formatLabel`。
    format: String,
    parsed: Option<Parsed>,
    export_cover: bool,
    status: Status,
    progress: f64,
    detail_text: String,
    output_name: String,
    last_pushed_pct: i32,
}

/// 构造参数（对应 JS `new UnlockJob(opts)`）。
#[derive(Default)]
pub struct UnlockOptions {
    /// 为空时自动生成「时间戳-随机数」，与 JS 一致。
    pub id: Option<String>,
    pub source_path: PathBuf,
    pub output_path: PathBuf,
    /// `ncm::parse_header` 的结果；`None` 时任务会直接失败（对应 JS `parsed` 缺失）。
    pub parsed: Option<ncm::Header>,
    pub export_cover: bool,
}

pub struct UnlockJob {
    state: Arc<Mutex<State>>,
    /// 对应 JS 的 `this.cancelled`（解密循环按块检查）。
    cancel: Arc<AtomicBool>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn new_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let suffix = rand::thread_rng().gen_range(0..1_000_000u32);
    format!("{millis}-{suffix}")
}

// ---------------------------------------------------------------- 文案工具

/// 与 JS `fileSizeText` 一致：>=100 取整，否则保留一位小数；读不到文件时返回「完成」。
pub fn file_size_text(path: &Path) -> String {
    let size = match fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(_) => return "完成".to_string(),
    };
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = size as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{} {}", value.round() as u64, units[unit])
    } else {
        // JS toFixed(1) 是四舍五入（远离零），Rust 的 {:.1} 是银行家舍入，这里显式先舍入。
        let rounded = (value * 10.0).round() / 10.0;
        format!("{:.1} {}", rounded, units[unit])
    }
}

fn snapshot_of(state: &State) -> Value {
    let format_label = if state.format.is_empty() {
        "未知".to_string()
    } else {
        state.format.to_uppercase()
    };
    json!({
        "id": &state.id,
        "sourceName": file_name(&state.source_path),
        "outputName": &state.output_name,
        "formatLabel": format_label,
        "status": state.status.as_str(),
        "statusText": state.status.text(),
        "progress": state.progress,
        "detailText": &state.detail_text,
        "outputPath": state.output_path.to_string_lossy(),
    })
}

// ---------------------------------------------------------------- 任务

impl UnlockJob {
    pub fn new(opts: UnlockOptions) -> Self {
        let format = opts
            .parsed
            .as_ref()
            .map(|h| h.format.to_string())
            .unwrap_or_default();
        Self::with_parsed(
            opts.id,
            opts.source_path,
            opts.output_path,
            opts.parsed.map(Parsed::from_header),
            format,
            opts.export_cover,
        )
    }

    fn with_parsed(
        id: Option<String>,
        source_path: PathBuf,
        output_path: PathBuf,
        parsed: Option<Parsed>,
        format: String,
        export_cover: bool,
    ) -> Self {
        let output_name = file_name(&output_path);
        let state = State {
            id: id.unwrap_or_else(new_id),
            source_path,
            output_path,
            format,
            parsed,
            export_cover,
            status: Status::Queued,
            progress: 0.0,
            detail_text: "等待开始".to_string(),
            output_name,
            last_pushed_pct: -1,
        };
        UnlockJob {
            state: Arc::new(Mutex::new(state)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 重试用的副本：新 id，其余参数照抄（对应 JS `duplicate()`）。
    pub fn duplicate(&self) -> Self {
        let st = lock(&self.state);
        Self::with_parsed(
            None,
            st.source_path.clone(),
            st.output_path.clone(),
            st.parsed.clone(),
            st.format.clone(),
            st.export_cover,
        )
    }

    /// 前端消费的字段（与 JS `toPlain()` 完全一致）。
    pub fn snapshot(&self) -> Value {
        snapshot_of(&lock(&self.state))
    }

    pub fn status(&self) -> String {
        lock(&self.state).status.as_str().to_string()
    }

    /// 取消：排队中直接结束并写入「已取消」；运行中只置标志，由解密循环中断。
    pub fn cancel(&self) {
        let mut st = lock(&self.state);
        match st.status {
            Status::Queued => {
                self.cancel.store(true, Ordering::SeqCst);
                st.status = Status::Cancelled;
                st.detail_text = "已取消".to_string();
            }
            Status::Running => {
                self.cancel.store(true, Ordering::SeqCst);
            }
            _ => {}
        }
    }

    /// 立即返回：解密在后台线程执行，进度通过 `ctx.send("unlock:update", snapshot)` 推送。
    pub fn start(&self, ctx: JobCtx) {
        let state = Arc::clone(&self.state);
        let cancel = Arc::clone(&self.cancel);
        thread::spawn(move || run_job(state, cancel, ctx));
    }
}

fn run_job(state: Arc<Mutex<State>>, cancel: Arc<AtomicBool>, ctx: JobCtx) {
    if lock(&state).parsed.is_none() {
        {
            let mut st = lock(&state);
            st.status = Status::Failed;
            st.detail_text = "解锁失败：缺少解析结果，请重新添加文件".to_string();
        }
        send_update(&state, &ctx);
        return;
    }

    {
        let mut st = lock(&state);
        st.status = Status::Running;
        st.detail_text = "解密中…".to_string();
    }
    send_update(&state, &ctx);

    let result = decrypt(&state, &cancel, &ctx);
    let cancelled = || cancel.load(Ordering::SeqCst) || ctx.cancelled();

    match result {
        Ok(()) => {
            if cancelled() {
                mark_cancelled(&state);
            } else {
                {
                    let mut st = lock(&state);
                    st.status = Status::Finished;
                    st.progress = 1.0;
                    let output = st.output_path.clone();
                    st.detail_text = format!("已保存 · {}", file_size_text(&output));
                }
                write_cover(&state);
            }
        }
        Err(Fail::Cancelled) => mark_cancelled(&state),
        Err(Fail::Msg(message)) => {
            if cancelled() {
                mark_cancelled(&state);
            } else {
                let mut st = lock(&state);
                st.status = Status::Failed;
                st.detail_text = format!("解锁失败：{message}");
            }
        }
    }

    send_update(&state, &ctx);
}

fn send_update(state: &Arc<Mutex<State>>, ctx: &JobCtx) {
    let payload = snapshot_of(&lock(state));
    ctx.send(CHANNEL_UPDATE, payload);
}

fn mark_cancelled(state: &Arc<Mutex<State>>) {
    {
        let mut st = lock(state);
        st.status = Status::Cancelled;
        st.detail_text = "已取消".to_string();
    }
    remove_partial_output(state);
}

// ---------------------------------------------------------------- 解密

enum Fail {
    Cancelled,
    Msg(String),
}

fn decrypt(state: &Arc<Mutex<State>>, cancel: &Arc<AtomicBool>, ctx: &JobCtx) -> Result<(), Fail> {
    let (source_path, output_path, audio_offset, keystream, total) = {
        let st = lock(state);
        let parsed = st
            .parsed
            .as_ref()
            .ok_or_else(|| Fail::Msg("缺少解析结果，请重新添加文件".to_string()))?;
        (
            st.source_path.clone(),
            st.output_path.clone(),
            parsed.audio_offset,
            parsed.keystream,
            parsed.audio_size,
        )
    };

    let mut input = BufReader::with_capacity(
        CHUNK_SIZE as usize,
        File::open(&source_path).map_err(|e| Fail::Msg(e.to_string()))?,
    );
    input
        .seek(SeekFrom::Start(audio_offset))
        .map_err(|e| Fail::Msg(e.to_string()))?;
    let mut output = File::create(&output_path).map_err(|e| Fail::Msg(e.to_string()))?;

    let result = copy_audio(
        state,
        cancel,
        ctx,
        &mut input,
        &mut output,
        &keystream,
        total,
    );
    if result.is_err() {
        // 与 JS 一致：失败/取消时清掉半成品。
        let _ = fs::remove_file(&output_path);
    }
    result
}

fn copy_audio(
    state: &Arc<Mutex<State>>,
    cancel: &Arc<AtomicBool>,
    ctx: &JobCtx,
    input: &mut BufReader<File>,
    output: &mut File,
    keystream: &[u8; 256],
    total: u64,
) -> Result<(), Fail> {
    let mut position: u64 = 0;
    let mut written: u64 = 0;
    let mut buf = vec![0u8; CHUNK_SIZE as usize];
    while position < total {
        if ctx.cancelled() || cancel.load(Ordering::SeqCst) {
            ctx.mark_cancelled();
            return Err(Fail::Cancelled);
        }
        let size = std::cmp::min(CHUNK_SIZE, total - position) as usize;
        input
            .read_exact(&mut buf[..size])
            .map_err(|_| Fail::Msg("NCM 文件不完整（音频段被截断）".to_string()))?;
        for (i, byte) in buf[..size].iter_mut().enumerate() {
            *byte ^= keystream[((written + i as u64) & 0xff) as usize];
        }
        output
            .write_all(&buf[..size])
            .map_err(|e| Fail::Msg(e.to_string()))?;
        written += size as u64;
        position += size as u64;
        if total > 0 {
            publish_progress(state, ctx, written, total);
        }
    }
    output.flush().map_err(|e| Fail::Msg(e.to_string()))?;
    if ctx.cancelled() || cancel.load(Ordering::SeqCst) {
        ctx.mark_cancelled();
        return Err(Fail::Cancelled);
    }
    Ok(())
}

/// 进度按百分点变化节流，避免刷屏（与 JS `lastPushedPct` 逻辑一致）。
fn publish_progress(state: &Arc<Mutex<State>>, ctx: &JobCtx, written: u64, total: u64) {
    let ratio = written as f64 / total as f64;
    let pct = (ratio * 100.0).floor() as i32;
    let payload = {
        let mut st = lock(state);
        if pct == st.last_pushed_pct {
            return;
        }
        st.last_pushed_pct = pct;
        st.progress = ratio.min(0.99);
        st.detail_text = format!("解密中 {pct}%");
        snapshot_of(&st)
    };
    ctx.send(CHANNEL_UPDATE, payload);
}

/// 封面随解密一起导出：`歌名 - cover.jpg / .png`，失败不影响音频。
fn write_cover(state: &Arc<Mutex<State>>) {
    let (export_cover, image, is_png, output_path) = {
        let st = lock(state);
        let image = st.parsed.as_ref().and_then(|p| p.image.clone());
        let is_png = st.parsed.as_ref().map(|p| p.is_png).unwrap_or(false);
        (st.export_cover, image, is_png, st.output_path.clone())
    };
    if !export_cover {
        return;
    }
    let Some(image) = image else { return };
    if image.is_empty() {
        return;
    }
    let ext = if is_png { "png" } else { "jpg" };
    let Some(base) = output_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return;
    };
    let dir = output_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let cover_path = dir.join(format!("{base} - cover.{ext}"));
    let _ = fs::write(cover_path, image);
}

fn remove_partial_output(state: &Arc<Mutex<State>>) {
    let output_path = lock(state).output_path.clone();
    if output_path.exists() {
        let _ = fs::remove_file(&output_path);
    }
}

// ---------------------------------------------------------------- 入队规划（main.js `startUnlock`）

/// 被跳过的文件（对应 JS `rejected: [{ file, reason }]`）。
#[derive(Clone, Serialize)]
pub struct Rejected {
    pub file: PathBuf,
    pub reason: String,
}

/// `startUnlock` 的入参（settings 由调用方读出后传入）。
#[derive(Default)]
pub struct PlanOptions {
    pub files: Vec<PathBuf>,
    /// `payload.sameFolder !== false`，缺省 true。
    pub same_folder: Option<bool>,
    /// `payload.outputDir`（空串视为未设置）。
    pub output_dir: Option<String>,
    /// `setting("unlockOutputDir", "")`。
    pub unlock_output_dir: Option<String>,
    /// `setting("downloadDir")`。
    pub download_dir: Option<String>,
    /// `payload.renameByMeta !== false`，缺省 true。
    pub rename_by_meta: Option<bool>,
    pub export_cover: bool,
    /// 已有任务的输出路径，用于避免重名。
    pub taken: Vec<PathBuf>,
}

pub struct PlanOutcome {
    pub jobs: Vec<UnlockJob>,
    pub rejected: Vec<Rejected>,
    /// 与 JS 的 `{ error }` 对应；为 `Some` 时前端只提示错误。
    pub error: Option<String>,
}

/// 对应 main.js `startUnlock`：过滤文件、解析头部、定输出目录与文件名（含重名编号）。
pub fn plan_jobs(opts: &PlanOptions) -> PlanOutcome {
    let mut jobs: Vec<UnlockJob> = Vec::new();
    let mut rejected: Vec<Rejected> = Vec::new();

    if opts.files.is_empty() {
        return PlanOutcome {
            jobs,
            rejected,
            error: Some("没有待解锁的文件".to_string()),
        };
    }

    let rename_by_meta = opts.rename_by_meta.unwrap_or(true);
    let same_folder = opts.same_folder.unwrap_or(true);
    // `payload.outputDir || setting("unlockOutputDir", "") || setting("downloadDir")`
    let fallback_dir = [
        &opts.output_dir,
        &opts.unlock_output_dir,
        &opts.download_dir,
    ]
    .into_iter()
    .filter_map(|v| v.as_deref())
    .find(|s| !s.is_empty())
    .map(PathBuf::from);

    let mut taken = opts.taken.clone();
    for path in &opts.files {
        let is_file = fs::metadata(path).map(|m| m.is_file()).unwrap_or(false);
        if !is_file {
            rejected.push(Rejected {
                file: path.clone(),
                reason: "文件不存在".to_string(),
            });
            continue;
        }
        let is_ncm = path
            .extension()
            .map(|e| e.to_string_lossy().eq_ignore_ascii_case("ncm"))
            .unwrap_or(false);
        if !is_ncm {
            rejected.push(Rejected {
                file: path.clone(),
                reason: "不是 .ncm 文件".to_string(),
            });
            continue;
        }
        let header = match ncm::parse_header(path, opts.export_cover) {
            Ok(header) => header,
            Err(err) => {
                rejected.push(Rejected {
                    file: path.clone(),
                    reason: format!("解析失败：{err}"),
                });
                continue;
            }
        };
        let target_dir = if same_folder {
            path.parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        } else {
            fallback_dir.clone().unwrap_or_default()
        };
        if fs::create_dir_all(&target_dir).is_err() {
            return PlanOutcome {
                jobs,
                rejected,
                error: Some(format!("无法创建输出目录：{}", target_dir.display())),
            };
        }
        let base = ncm::build_base_name(path, header.meta.as_ref(), rename_by_meta);
        let ext = if header.format == "flac" {
            "flac"
        } else {
            "mp3"
        };
        let candidate = match pick_candidate(&target_dir, &base, ext, &taken) {
            Some(path) => path,
            None => {
                return PlanOutcome {
                    jobs,
                    rejected,
                    error: Some("同名输出文件过多，请清理输出目录后重试".to_string()),
                };
            }
        };
        taken.push(candidate.clone());
        jobs.push(UnlockJob::new(UnlockOptions {
            id: None,
            source_path: path.clone(),
            output_path: candidate,
            parsed: Some(header),
            export_cover: opts.export_cover,
        }));
    }

    if jobs.is_empty() {
        let error = rejected
            .first()
            .map(|r| r.reason.clone())
            .unwrap_or_else(|| "没有可解锁的文件".to_string());
        return PlanOutcome {
            jobs,
            rejected,
            error: Some(error),
        };
    }

    PlanOutcome {
        jobs,
        rejected,
        error: None,
    }
}

/// 与 JS 一致：已存在或已被占用就加 ` (2)`、` (3)`…，超过 999 返回 `None`。
fn pick_candidate(dir: &Path, base: &str, ext: &str, taken: &[PathBuf]) -> Option<PathBuf> {
    let mut candidate = dir.join(format!("{base}.{ext}"));
    let mut index = 1;
    while candidate.exists() || taken.iter().any(|p| p == &candidate) {
        index += 1;
        if index > MAX_INDEX {
            return None;
        }
        candidate = dir.join(format!("{base} ({index}).{ext}"));
    }
    Some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
    use aes::Aes128;

    use crate::task::Emitter;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dafeiyu-unlock-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 用 ncm 模块的算法逆向造一个能通过 parse_header 的最小 NCM 文件。
    fn write_ncm(dir: &Path, name: &str, audio: &[u8]) -> PathBuf {
        let rc4_key: &[u8] = b"1234567890abcdef";
        let mut plain = b"neteasecloudmusic".to_vec();
        plain.extend_from_slice(rc4_key);
        let pad = 16 - plain.len() % 16;
        plain.extend(std::iter::repeat(pad as u8).take(pad));

        let cipher = Aes128::new(GenericArray::from_slice(b"hzHRAmso5kInbaxW"));
        let mut encrypted = Vec::new();
        for chunk in plain.chunks(16) {
            let mut block = *GenericArray::from_slice(chunk);
            cipher.encrypt_block(&mut block);
            encrypted.extend_from_slice(block.as_slice());
        }
        let mut raw_key = encrypted;
        for byte in raw_key.iter_mut() {
            *byte ^= 0x64;
        }

        let keystream = ncm::keystream_256(&ncm::build_key_box(rc4_key).unwrap());
        let mut out = Vec::new();
        out.extend_from_slice(b"CTENFDAM");
        out.extend_from_slice(&[0u8, 0u8]);
        out.extend_from_slice(&(raw_key.len() as u32).to_le_bytes());
        out.extend_from_slice(&raw_key);
        out.extend_from_slice(&0u32.to_le_bytes()); // 元数据长度
        out.extend_from_slice(&[0u8; 5]); // CRC32 + 保留位
        out.extend_from_slice(&0u32.to_le_bytes()); // 封面帧长度
        out.extend_from_slice(&0u32.to_le_bytes()); // 封面长度
        for (i, byte) in audio.iter().enumerate() {
            out.push(byte ^ keystream[i & 0xff]);
        }
        let path = dir.join(name);
        fs::write(&path, out).unwrap();
        path
    }

    fn collector() -> (Emitter, Arc<Mutex<Vec<(String, Value)>>>) {
        let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let emit: Emitter = Arc::new(move |channel: &str, payload: Value| {
            sink.lock().unwrap().push((channel.to_string(), payload));
        });
        (emit, events)
    }

    fn wait_until(job: &UnlockJob, want: &str) {
        for _ in 0..300 {
            if job.status() == want {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("等待状态 {want} 超时，当前 {}", job.status());
    }

    #[test]
    fn file_size_text_matches_js() {
        let dir = temp_dir("size");
        let path = dir.join("a.bin");

        fs::write(&path, vec![0u8; 99]).unwrap();
        assert_eq!(file_size_text(&path), "99.0 B");
        fs::write(&path, vec![0u8; 100]).unwrap();
        assert_eq!(file_size_text(&path), "100 B");
        fs::write(&path, vec![0u8; 1024]).unwrap();
        assert_eq!(file_size_text(&path), "1.0 KB");
        fs::write(&path, vec![0u8; 1500]).unwrap();
        assert_eq!(file_size_text(&path), "1.5 KB");
        fs::write(&path, vec![0u8; 1024 * 1024]).unwrap();
        assert_eq!(file_size_text(&path), "1.0 MB");
        assert_eq!(file_size_text(&dir.join("missing")), "完成");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_fields_match_js() {
        let job = UnlockJob::new(UnlockOptions {
            source_path: PathBuf::from(r"C:\music\song.ncm"),
            output_path: PathBuf::from(r"C:\music\song.mp3"),
            ..Default::default()
        });
        let snap = job.snapshot();
        assert_eq!(snap["sourceName"], "song.ncm");
        assert_eq!(snap["outputName"], "song.mp3");
        assert_eq!(snap["formatLabel"], "未知");
        assert_eq!(snap["status"], "queued");
        assert_eq!(snap["statusText"], "排队中");
        assert_eq!(snap["progress"], 0.0);
        assert_eq!(snap["detailText"], "等待开始");
        assert_eq!(snap["outputPath"], r"C:\music\song.mp3");
        assert!(snap["id"].as_str().unwrap().contains('-'));
        assert_eq!(job.status(), "queued");

        let copy = job.duplicate();
        assert_ne!(copy.snapshot()["id"], snap["id"]);
        assert_eq!(copy.status(), "queued");
    }

    #[test]
    fn cancel_queued_job() {
        let job = UnlockJob::new(UnlockOptions {
            source_path: PathBuf::from("a.ncm"),
            output_path: PathBuf::from("a.mp3"),
            ..Default::default()
        });
        job.cancel();
        let snap = job.snapshot();
        assert_eq!(snap["status"], "cancelled");
        assert_eq!(snap["statusText"], "已取消");
        assert_eq!(snap["detailText"], "已取消");
        job.cancel();
        assert_eq!(job.status(), "cancelled");
    }

    #[test]
    fn start_without_parsed_fails_with_js_message() {
        let (emit, events) = collector();
        let job = Arc::new(UnlockJob::new(UnlockOptions {
            id: None,
            source_path: PathBuf::from("a.ncm"),
            output_path: PathBuf::from("a.mp3"),
            ..Default::default()
        }));
        let id = job.snapshot()["id"].as_str().unwrap().to_string();
        job.start(JobCtx::new(id, emit));
        wait_until(&job, "failed");

        let snap = job.snapshot();
        assert_eq!(snap["statusText"], "失败");
        assert_eq!(snap["detailText"], "解锁失败：缺少解析结果，请重新添加文件");
        let events = events.lock().unwrap();
        assert!(events
            .iter()
            .any(|(channel, payload)| channel == CHANNEL_UPDATE
                && payload["detailText"] == "解锁失败：缺少解析结果，请重新添加文件"));
    }

    #[test]
    fn decrypts_ncm_to_flac_and_reports_finished() {
        let dir = temp_dir("ncm");
        let mut audio = b"fLaC".to_vec();
        audio.extend((0..5000).map(|i| (i % 251) as u8));
        let source = write_ncm(&dir, "song.ncm", &audio);
        let header = ncm::parse_header(&source, false).unwrap();
        assert_eq!(header.format, "flac");

        let output = dir.join("song.flac");
        let (emit, events) = collector();
        let job = Arc::new(UnlockJob::new(UnlockOptions {
            id: None,
            source_path: source.clone(),
            output_path: output.clone(),
            parsed: Some(header),
            export_cover: false,
        }));
        let id = job.snapshot()["id"].as_str().unwrap().to_string();
        job.start(JobCtx::new(id, emit));
        wait_until(&job, "finished");

        assert_eq!(fs::read(&output).unwrap(), audio);
        let snap = job.snapshot();
        assert_eq!(snap["statusText"], "已完成");
        assert_eq!(snap["formatLabel"], "FLAC");
        assert_eq!(snap["progress"], 1.0);
        assert!(snap["detailText"]
            .as_str()
            .unwrap()
            .starts_with("已保存 · "));
        let events = events.lock().unwrap();
        assert!(
            events
                .iter()
                .any(|(channel, payload)| channel == CHANNEL_UPDATE
                    && payload["status"] == "finished")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_cover_next_to_output() {
        let dir = temp_dir("cover");
        let output = dir.join("song.mp3");
        fs::write(&output, b"x").unwrap();
        let job = UnlockJob::new(UnlockOptions {
            id: None,
            source_path: dir.join("song.ncm"),
            output_path: output.clone(),
            parsed: None,
            export_cover: true,
        });
        {
            let mut st = lock(&job.state);
            st.parsed = Some(Parsed {
                audio_offset: 0,
                image: Some(vec![1, 2, 3]),
                is_png: false,
                keystream: [0u8; 256],
                audio_size: 0,
            });
        }
        write_cover(&job.state);
        assert_eq!(
            fs::read(dir.join("song - cover.jpg")).unwrap(),
            vec![1, 2, 3]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_rejects_invalid_inputs() {
        let dir = temp_dir("plan-bad");
        let text_file = dir.join("a.txt");
        fs::write(&text_file, b"x").unwrap();
        let fake_ncm = dir.join("b.ncm");
        fs::write(&fake_ncm, b"not an ncm file").unwrap();
        let missing = dir.join("c.ncm");

        let outcome = plan_jobs(&PlanOptions {
            files: vec![text_file, fake_ncm, missing],
            ..Default::default()
        });
        assert!(outcome.jobs.is_empty());
        assert_eq!(outcome.rejected.len(), 3);
        assert_eq!(outcome.rejected[0].reason, "不是 .ncm 文件");
        assert_eq!(outcome.rejected[1].reason, "解析失败：不是网易云 NCM 文件");
        assert_eq!(outcome.rejected[2].reason, "文件不存在");
        assert_eq!(outcome.error.as_deref(), Some("不是 .ncm 文件"));

        let empty = plan_jobs(&PlanOptions::default());
        assert_eq!(empty.error.as_deref(), Some("没有待解锁的文件"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_numbers_duplicate_output_names() {
        let dir = temp_dir("plan-ok");
        let source = write_ncm(&dir, "song.ncm", b"ID3\x04\x00\x00\x00\x00\x00\x00");
        fs::write(dir.join("song.mp3"), b"old").unwrap();

        let first = plan_jobs(&PlanOptions {
            files: vec![source.clone()],
            ..Default::default()
        });
        assert!(first.error.is_none());
        assert_eq!(first.jobs.len(), 1);
        assert_eq!(first.jobs[0].snapshot()["outputName"], "song (2).mp3");
        assert_eq!(first.jobs[0].snapshot()["formatLabel"], "MP3");

        let second = plan_jobs(&PlanOptions {
            files: vec![source],
            taken: vec![dir.join("song (2).mp3")],
            ..Default::default()
        });
        assert!(second.error.is_none());
        assert_eq!(second.jobs[0].snapshot()["outputName"], "song (3).mp3");

        let _ = fs::remove_dir_all(&dir);
    }
}
