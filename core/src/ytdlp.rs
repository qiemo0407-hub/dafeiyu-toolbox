//! yt-dlp `-J` 探测、格式选择、画质列表提取（1:1 移植 `lib/ytdlp.js`）。
//!
//! 与原版一致：跑一次 `yt-dlp -J` 拿 JSON；播放列表在 flat 模式下没有 formats，
//! 再补取第 1 条的完整信息，用它的 formats 计算可选画质。

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::decode::decode_buffer;
use crate::tools;

const PROBE_TIMEOUT_MS: u64 = 75_000;

/// 跑一次 `yt-dlp -J` 并解析 JSON。
fn run_probe(
    url: &str,
    ytdlp_path: &Path,
    extra_args: &[&str],
    cookies_browser: Option<&str>,
    cookie_file: Option<&Path>,
    timeout_ms: u64,
) -> Result<Value, String> {
    let args = probe_args(url, extra_args, cookies_browser, cookie_file);

    // PYTHONIOENCODING：让 yt-dlp 以 UTF-8 输出，中文标题与路径不乱码
    let mut cmd = Command::new(ytdlp_path);
    cmd.args(&args)
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tools::hidden(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| format!("无法启动 yt-dlp：{e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let err_handle = stderr.map(|mut s| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
            buf
        })
    });

    let child = Arc::new(Mutex::new(child));
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));

    let watchdog = {
        let child = child.clone();
        let done = done.clone();
        let timed_out = timed_out.clone();
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            while Instant::now() < deadline {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            if !done.load(Ordering::SeqCst) {
                timed_out.store(true, Ordering::SeqCst);
                let mut proc = child.lock().unwrap_or_else(|e| e.into_inner());
                let _ = proc.kill();
            }
        })
    };

    let mut out = Vec::new();
    if let Some(mut pipe) = stdout {
        let _ = pipe.read_to_end(&mut out);
    }
    let status = {
        let mut proc = child.lock().unwrap_or_else(|e| e.into_inner());
        proc.wait().ok()
    };
    done.store(true, Ordering::SeqCst);
    let _ = watchdog.join();

    let err = err_handle
        .and_then(|h| h.join().ok())
        .map(|buf| decode_buffer(&buf))
        .unwrap_or_default();

    if timed_out.load(Ordering::SeqCst) {
        return Err("解析超时（75 秒），请检查网络或稍后重试".to_string());
    }
    let code = status.and_then(|s| s.code()).unwrap_or(-1);
    if code != 0 {
        return Err(friendly_error(&err, code));
    }
    let text = decode_buffer(&out);
    if text.trim().is_empty() {
        return Err("解析无输出，可能是链接不受支持或需要登录".to_string());
    }
    serde_json::from_str(&text).map_err(|e| format!("解析 JSON 失败：{e}"))
}

fn probe_args(
    url: &str,
    extra_args: &[&str],
    cookies_browser: Option<&str>,
    cookie_file: Option<&Path>,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-J".into(),
        "--no-warnings".into(),
        "--no-colors".into(),
        "--socket-timeout".into(),
        "20".into(),
    ];
    args.extend(extra_args.iter().map(|s| s.to_string()));
    if let Some(file) = cookie_file {
        args.push("--cookies".into());
        args.push(file.to_string_lossy().to_string());
    } else if let Some(browser) = cookies_browser {
        args.push("--cookies-from-browser".into());
        args.push(browser.to_string());
    }
    args.push(url.to_string());
    args
}

/// 探测一条链接：先 flat 拿列表结构，必要时补取第 1 条完整信息。
pub fn probe(
    url: &str,
    ytdlp_path: &Path,
    cookies_browser: Option<&str>,
    cookie_file: Option<&Path>,
) -> Result<Value, String> {
    let mut result = run_probe(
        url,
        ytdlp_path,
        &["--flat-playlist"],
        cookies_browser,
        cookie_file,
        PROBE_TIMEOUT_MS,
    )?;

    // 分P视频 / 合集 / 列表在 flat 模式下 entries 不带 formats，
    // 会导致画质选择列表为空。补取第一条的完整信息（--playlist-items 1，不取 flat）。
    if needs_first_entry_detail(&result) {
        if let Ok(detail) = run_probe(
            url,
            ytdlp_path,
            &["--playlist-items", "1"],
            cookies_browser,
            cookie_file,
            60_000,
        ) {
            attach_first_entry(&mut result, detail);
        }
    }
    Ok(result)
}

fn needs_first_entry_detail(info: &Value) -> bool {
    if info.get("_type").and_then(Value::as_str) != Some("playlist") {
        return false;
    }
    let Some(first) = info
        .get("entries")
        .and_then(Value::as_array)
        .and_then(|e| e.first())
    else {
        return false;
    };
    let has_formats = first
        .get("formats")
        .and_then(Value::as_array)
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    let has_url = first
        .get("url")
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    !has_formats && has_url
}

/// 把首条的 formats / duration / thumbnail 挂到顶层结果上，供 heightsOf 等函数使用。
fn attach_first_entry(result: &mut Value, detail: Value) {
    let src = if detail.get("_type").and_then(Value::as_str) == Some("playlist") {
        match detail
            .get("entries")
            .and_then(Value::as_array)
            .and_then(|e| e.first())
        {
            Some(first) => first.clone(),
            None => return,
        }
    } else {
        detail
    };

    let formats = match src.get("formats").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list.clone(),
        _ => return,
    };
    let duration = src.get("duration").cloned();
    let thumbnail = src.get("thumbnail").cloned();

    let Some(obj) = result.as_object_mut() else {
        return;
    };
    obj.insert(
        "_firstEntryFormats".to_string(),
        Value::Array(formats.clone()),
    );
    if is_falsy(obj.get("duration")) {
        if let Some(value) = duration {
            obj.insert("duration".to_string(), value);
        }
    }
    if is_falsy(obj.get("thumbnail")) {
        if let Some(value) = thumbnail {
            obj.insert("thumbnail".to_string(), value);
        }
    }
    if let Some(first) = obj
        .get_mut("entries")
        .and_then(Value::as_array_mut)
        .and_then(|entries| entries.first_mut())
    {
        if let Some(map) = first.as_object_mut() {
            map.insert("formats".to_string(), Value::Array(formats));
        }
    }
}

fn is_falsy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => !*b,
        Some(Value::Number(n)) => n.as_f64().map(|v| v == 0.0).unwrap_or(false),
        Some(Value::String(s)) => s.is_empty(),
        _ => false,
    }
}

// ---------------------------------------------------------------- UP 主列举

/// 归一化 UP 主输入：`space.bilibili.com/123` / `space.bilibili.com/123/video` /
/// 纯数字 UID / 带 http(s) 前缀 / 带追踪参数或锚点 → `https://space.bilibili.com/123/video`。
/// 非法输入返回 None。
pub fn normalize_space_url(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    // 纯数字 UID
    if text.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("https://space.bilibili.com/{text}/video"));
    }
    // 剥掉协议前缀；浏览器复制出的空间链接常带 ?spm_id_from=... 等查询参数。
    let rest = match text.split_once("://") {
        Some((scheme, tail))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            tail
        }
        Some(_) => return None,
        None => text,
    };
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let rest = match rest.get(..4) {
        Some(prefix) if prefix.eq_ignore_ascii_case("www.") => &rest[4..],
        _ => rest,
    };
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = parts.next()?;
    if !host.eq_ignore_ascii_case("space.bilibili.com") {
        return None;
    }
    let uid = parts.next()?;
    if uid.is_empty() || !uid.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("https://space.bilibili.com/{uid}/video"))
}

/// UP 主空间视频列表里的一条（flat 条目）。
#[derive(Debug, Clone, Serialize)]
pub struct UploaderVideo {
    pub id: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub url: String,
    pub duration: Option<f64>,
    pub view_count: Option<i64>,
}

/// 列举 UP 主投稿视频（`yt-dlp -J --flat-playlist`，space 页天然是 playlist）。
/// `limit` 为 None 时取全部（服务端截断在 cookie / 风控下可能少于实际投稿数）。
pub fn list_uploader_videos(
    input: &str,
    ytdlp_path: &Path,
    limit: Option<usize>,
    cookies_browser: Option<&str>,
    cookie_file: Option<&Path>,
) -> Result<(String, Vec<UploaderVideo>), String> {
    let url = normalize_space_url(input).ok_or_else(|| {
        "不是有效的 UP 主页链接。支持 space.bilibili.com/数字ID 或纯数字 UID".to_string()
    })?;
    // extra 参数里有运行期拼接项（条数范围），用 String 存再借引用传给 run_probe
    let range = limit.map(|n| format!("1:{n}"));
    let mut extra: Vec<String> = vec!["--flat-playlist".to_string()];
    if let Some(range) = &range {
        extra.push("--playlist-items".to_string());
        extra.push(range.clone());
    }
    let extra_refs: Vec<&str> = extra.iter().map(|s| s.as_str()).collect();
    let info = run_probe(
        &url,
        ytdlp_path,
        &extra_refs,
        cookies_browser,
        cookie_file,
        PROBE_TIMEOUT_MS,
    )?;
    let uploader = info
        .get("uploader")
        .and_then(Value::as_str)
        .or_else(|| info.get("channel").and_then(Value::as_str))
        .or_else(|| info.get("uploader_id").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let mut videos: Vec<UploaderVideo> = Vec::new();
    if let Some(entries) = info.get("entries").and_then(Value::as_array) {
        for entry in entries {
            let Some(id) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            videos.push(UploaderVideo {
                thumbnail: entry
                    .get("thumbnail")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                url: entry
                    .get("url")
                    .and_then(Value::as_str)
                    .filter(|u| !u.is_empty())
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| format!("https://www.bilibili.com/video/{id}")),
                // space 页 flat 列表不回标题（移动端接口），title 空时回退 BV 号；
                // 下载产物仍由 yt-dlp 模板用真实标题命名。
                title: entry
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| id.to_string()),
                id: id.to_string(),
                duration: entry.get("duration").and_then(Value::as_f64),
                view_count: entry.get("view_count").and_then(Value::as_i64).or_else(|| {
                    entry
                        .get("view_count")
                        .and_then(Value::as_f64)
                        .map(|v| v as i64)
                }),
            });
            if let Some(n) = limit {
                if videos.len() >= n {
                    break;
                }
            }
        }
    }
    if videos.is_empty() {
        return Err("没解析到视频。可能该 UP 主没有投稿，或需要登录后访问".to_string());
    }
    Ok((uploader, videos))
}

/// `yt-dlp --version`；拿不到返回 None。
pub fn version(ytdlp_path: &Path) -> Option<String> {
    let mut cmd = Command::new(ytdlp_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    tools::hidden(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let mut out = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_end(&mut out);
    }
    let status = child.wait().ok()?;
    if !status.success() {
        return None;
    }
    let text = decode_buffer(&out).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn strip_error_prefix(text: &str) -> Option<&str> {
    text.strip_prefix("ERROR:").map(|rest| rest.trim_start())
}

/// 把 yt-dlp 的 stderr 变成人话。
pub fn friendly_error(stderr: &str, status: i32) -> String {
    let lines: Vec<&str> = stderr
        .split('\n')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(line) = lines.iter().filter(|l| l.starts_with("ERROR:")).last() {
        return strip_error_prefix(line).unwrap_or(line).to_string();
    }
    if let Some(last) = lines.last() {
        return last.to_string();
    }
    format!("解析失败（yt-dlp 退出码 {status}）")
}

// ---- ProbeResult 派生逻辑（Models.swift）----

pub fn is_video(format: &Value) -> bool {
    match format.get("vcodec").and_then(Value::as_str) {
        Some(codec) => !codec.is_empty() && codec != "none",
        None => false,
    }
}

/// 取可用的 formats：顶层 → 补取的首条 → 任意条目。
pub fn formats_of<'a>(info: &'a Value) -> Vec<&'a Value> {
    if info.is_null() {
        return Vec::new();
    }
    if let Some(list) = info.get("formats").and_then(Value::as_array) {
        if !list.is_empty() {
            return list.iter().collect();
        }
    }
    if let Some(list) = info.get("_firstEntryFormats").and_then(Value::as_array) {
        if !list.is_empty() {
            return list.iter().collect();
        }
    }
    if let Some(entries) = info.get("entries").and_then(Value::as_array) {
        for entry in entries {
            if let Some(list) = entry.get("formats").and_then(Value::as_array) {
                if !list.is_empty() {
                    return list.iter().collect();
                }
            }
        }
    }
    Vec::new()
}

fn number(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(0.0)
}

/// 所有可选高度，去重后从高到低。
pub fn heights_of(info: &Value) -> Vec<i64> {
    let mut set = std::collections::BTreeSet::new();
    for format in formats_of(info) {
        if !is_video(format) {
            continue;
        }
        let height = number(format.get("height"));
        if height > 0.0 {
            set.insert(height as i64);
        }
    }
    let mut out: Vec<i64> = set.into_iter().collect();
    out.sort_unstable_by(|a, b| b.cmp(a));
    out
}

pub fn quality_label(height: i64) -> String {
    if height >= 4320 {
        "8K".to_string()
    } else if height >= 2160 {
        "4K".to_string()
    } else if height >= 1440 {
        "2K".to_string()
    } else if height >= 1080 {
        "1080P".to_string()
    } else if height >= 720 {
        "720P".to_string()
    } else if height >= 480 {
        "480P".to_string()
    } else if height >= 360 {
        "360P".to_string()
    } else {
        format!("{height}P")
    }
}

pub fn duration_text(seconds: f64) -> String {
    if !(seconds > 0.0) {
        return "--:--".to_string();
    }
    let total = seconds.round() as i64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn top_size_text(info: &Value) -> String {
    let mut max = 0.0_f64;
    for format in formats_of(info) {
        if !is_video(format) {
            continue;
        }
        let mut size = number(format.get("filesize"));
        if size <= 0.0 {
            size = number(format.get("filesize_approx"));
        }
        if size > max {
            max = size;
        }
    }
    if max <= 0.0 {
        return String::new();
    }
    let units = ["B", "KB", "MB", "GB"];
    let mut value = max;
    let mut index = 0usize;
    while value >= 1024.0 && index < units.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    let text = if value >= 100.0 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    };
    format!("{text} {}", units[index])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn probe_arguments_match_js() {
        let args = probe_args("https://x/y", &["--flat-playlist"], None, None);
        assert_eq!(
            args,
            vec![
                "-J",
                "--no-warnings",
                "--no-colors",
                "--socket-timeout",
                "20",
                "--flat-playlist",
                "https://x/y",
            ]
        );
        let args = probe_args("u", &["--playlist-items", "1"], Some("chrome"), None);
        assert!(args.contains(&"--cookies-from-browser".to_string()));
        assert_eq!(args.last().unwrap(), "u");
        let cookie_file = Path::new("C:/tmp/cookies.txt");
        let args = probe_args("u", &[], Some("chrome"), Some(cookie_file));
        assert!(args.contains(&"--cookies".to_string()));
        assert!(args.contains(&"C:/tmp/cookies.txt".to_string()));
        assert!(!args.contains(&"--cookies-from-browser".to_string()));
    }

    #[test]
    fn friendly_error_picks_last_error_line() {
        assert_eq!(
            friendly_error("WARNING: x\nERROR: [BiliBili] something bad\n", 1),
            "[BiliBili] something bad"
        );
        assert_eq!(friendly_error("plain line\n", 2), "plain line");
        assert_eq!(friendly_error("", 3), "解析失败（yt-dlp 退出码 3）");
    }

    #[test]
    fn space_url_normalization() {
        // 纯数字 UID
        assert_eq!(
            normalize_space_url("946974").as_deref(),
            Some("https://space.bilibili.com/946974/video")
        );
        // 完整链接（带协议 / video 后缀 / 尾斜杠）
        assert_eq!(
            normalize_space_url("https://space.bilibili.com/946974/video").as_deref(),
            Some("https://space.bilibili.com/946974/video")
        );
        assert_eq!(
            normalize_space_url("http://space.bilibili.com/946974/").as_deref(),
            Some("https://space.bilibili.com/946974/video")
        );
        assert_eq!(
            normalize_space_url("space.bilibili.com/946974").as_deref(),
            Some("https://space.bilibili.com/946974/video")
        );
        // 浏览器复制的链接常带查询参数 / 锚点，不能把 UID 后的参数当成数字校验。
        assert_eq!(
            normalize_space_url("https://space.bilibili.com/946974?spm_id_from=333.1007.0.0")
                .as_deref(),
            Some("https://space.bilibili.com/946974/video")
        );
        assert_eq!(
            normalize_space_url("https://space.bilibili.com/946974/video?tid=0#reply").as_deref(),
            Some("https://space.bilibili.com/946974/video")
        );
        // 域名与协议不区分大小写。
        assert_eq!(
            normalize_space_url("HTTPS://WWW.SPACE.BILIBILI.COM/946974/").as_deref(),
            Some("https://space.bilibili.com/946974/video")
        );
        // 非法输入
        assert_eq!(normalize_space_url(""), None);
        assert_eq!(normalize_space_url("ftp://space.bilibili.com/946974"), None);
        assert_eq!(
            normalize_space_url("https://space.bilibili.com.evil.example/946974"),
            None
        );
        assert_eq!(
            normalize_space_url("https://www.bilibili.com/video/BV1xx"),
            None
        );
        assert_eq!(normalize_space_url("space.bilibili.com/abc"), None);
        assert_eq!(normalize_space_url("随便贴的文字"), None);
    }

    #[test]
    fn quality_labels() {
        assert_eq!(quality_label(4320), "8K");
        assert_eq!(quality_label(2160), "4K");
        assert_eq!(quality_label(1440), "2K");
        assert_eq!(quality_label(1080), "1080P");
        assert_eq!(quality_label(720), "720P");
        assert_eq!(quality_label(480), "480P");
        assert_eq!(quality_label(360), "360P");
        assert_eq!(quality_label(200), "200P");
    }

    #[test]
    fn duration_texts() {
        assert_eq!(duration_text(0.0), "--:--");
        assert_eq!(duration_text(-1.0), "--:--");
        assert_eq!(duration_text(65.0), "01:05");
        assert_eq!(duration_text(59.6), "01:00");
        assert_eq!(duration_text(3661.0), "1:01:01");
        assert_eq!(duration_text(3600.0), "1:00:00");
    }

    #[test]
    fn heights_and_sizes() {
        let info = json!({
            "formats": [
                {"vcodec": "avc1", "height": 1080, "filesize": 100 * 1024 * 1024},
                {"vcodec": "avc1", "height": 720, "filesize_approx": 50 * 1024 * 1024},
                {"vcodec": "avc1", "height": 1080},
                {"vcodec": "none", "height": 2160, "filesize": 999 * 1024 * 1024},
                {"vcodec": "avc1", "height": 0}
            ]
        });
        assert_eq!(heights_of(&info), vec![1080, 720]);
        assert_eq!(top_size_text(&info), "100 MB");
    }

    #[test]
    fn formats_fallback_to_first_entry() {
        let info = json!({
            "_type": "playlist",
            "_firstEntryFormats": [{"vcodec": "avc1", "height": 480, "filesize": 300 * 1024}],
            "entries": [{"id": "a"}]
        });
        assert_eq!(heights_of(&info), vec![480]);
        assert_eq!(top_size_text(&info), "300 KB");

        let nested =
            json!({"entries": [{"id": "a"}, {"formats": [{"vcodec": "avc1", "height": 720}]}]});
        assert_eq!(heights_of(&nested), vec![720]);

        assert_eq!(
            top_size_text(&json!({"formats": [{"vcodec": "none", "height": 1080}]})),
            ""
        );
        assert_eq!(heights_of(&Value::Null), Vec::<i64>::new());
    }

    #[test]
    fn first_entry_detail_attach() {
        let mut flat = json!({
            "_type": "playlist",
            "entries": [{"id": "BV1", "url": "https://b/1?p=1"}]
        });
        assert!(needs_first_entry_detail(&flat));
        let detail = json!({"_type": "playlist", "entries": [{"id": "BV1_p1", "formats": [{"vcodec": "avc1", "height": 1080}], "duration": 90, "thumbnail": "t.jpg"}]});
        attach_first_entry(&mut flat, detail);
        assert_eq!(heights_of(&flat), vec![1080]);
        assert_eq!(flat["duration"], json!(90));
        assert_eq!(flat["thumbnail"], json!("t.jpg"));
        assert_eq!(flat["entries"][0]["formats"][0]["height"], json!(1080));
        // 已经带上 formats 的不用补取
        assert!(!needs_first_entry_detail(&flat));
    }
}
