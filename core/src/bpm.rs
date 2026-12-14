//! BPM 测速：ffmpeg 解码成 11025Hz 单声道 PCM，再跑 onset 包络自相关算法。
//!
//! 与 Electron 版 `lib/bpm.js` 逐函数对应：`decodeToMono` → [`decode_to_mono`]，
//! `detect` → [`detect_samples`]。数值路径（Float32Array / Float64Array 的存储宽度、
//! 所有常量与阈值）保持一致，同一文件给出的 bpm 与 JS 版一致到同等精度。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::{decode, tools};

/// 分析采样率（ffmpeg 重采样目标）。
pub const ANALYSIS_RATE: u32 = 11025;
/// FFT 帧长。
pub const FRAME_SIZE: usize = 1024;
/// 帧移。
pub const HOP: usize = 256;
pub const MIN_BPM: f64 = 40.0;
pub const MAX_BPM: f64 = 240.0;

/// 检测结果（对应 JS `detect()` 的 `{ bpm, confidence }`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detection {
    pub bpm: f64,
    pub confidence: f64,
}

/// `bpm:detect` 的完整实现。
///
/// * `Ok({ "ok": true, "bpm": <保留 1 位小数>, "confidence": <0~1> })`：与 JS 处理器成功分支一致。
/// * `Err(msg)`：msg 与 JS 处理器 `{ error: msg }` 的文案一致（找不到 ffmpeg、解码失败、测不出来）。
pub fn detect(path: &str) -> Result<Value, String> {
    let ffmpeg = tools::locate("ffmpeg").ok_or_else(|| "没找到 ffmpeg。".to_string())?;
    let samples = decode_to_mono(path, &ffmpeg)?;
    let result = detect_samples(&samples, ANALYSIS_RATE)
        .ok_or_else(|| "这段音频太短或节奏太弱，测不出来。可用手动打点校准。".to_string())?;
    Ok(json!({
        "ok": true,
        "bpm": js_round(result.bpm * 10.0) / 10.0,
        "confidence": result.confidence,
    }))
}

/// JS `Math.round`：.5 一律向 +∞ 取整（与 Rust `f64::round` 的负半数行为不同）。
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// 临时 wav，离开作用域即删（对应 JS 里各分支的 `fs.rmSync(tmp)`）。
struct TempWav(PathBuf);

impl Drop for TempWav {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// 对应 JS `decodeToMono`：任意音/视频 → 11025Hz 单声道 f32 采样。
pub fn decode_to_mono(input: &str, ffmpeg: &Path) -> Result<Vec<f32>, String> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = TempWav(std::env::temp_dir().join(format!(
        "chumo-bpm-{}-{}.wav",
        millis,
        std::process::id()
    )));

    let mut cmd = Command::new(ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-nostdin")
        .arg("-y")
        .arg("-i")
        .arg(input)
        .arg("-vn")
        .arg("-ac")
        .arg("1")
        .arg("-ar")
        .arg(ANALYSIS_RATE.to_string())
        .arg("-c:a")
        .arg("pcm_s16le")
        .arg(&tmp.0);
    tools::hidden(&mut cmd);

    let out = cmd.output().map_err(|e| format!("无法启动 ffmpeg：{e}"))?;
    if !out.status.success() {
        let text = decode::decode_buffer(&out.stderr);
        let line = text
            .lines()
            .filter(|l| l.contains("Error") || l.contains("Invalid data"))
            .last();
        return Err(match line {
            Some(l) => l.to_string(),
            None => format!(
                "音频解码失败（ffmpeg 退出码 {}）",
                out.status.code().unwrap_or(-1)
            ),
        });
    }

    let raw = fs::read(&tmp.0).map_err(|e| format!("读取解码结果失败：{e}"))?;
    drop(tmp);
    Ok(pcm_s16le_to_mono(&raw, 44))
}

/// 标准 44 字节 WAV 头之后是 s16le 数据（ffmpeg 的输出即如此）。
fn pcm_s16le_to_mono(raw: &[u8], data_start: usize) -> Vec<f32> {
    if raw.len() <= data_start {
        return Vec::new();
    }
    let count = (raw.len() - data_start) / 2;
    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        let at = data_start + i * 2;
        let value = i16::from_le_bytes([raw[at], raw[at + 1]]);
        samples.push((value as f64 / 32768.0) as f32);
    }
    samples
}

/// 对应 JS `detect(audio)`：纯采样路径，返回 None 表示「太短 / 节奏太弱」。
#[allow(unused_assignments)]
pub fn detect_samples(mono: &[f32], sample_rate: u32) -> Option<Detection> {
    if mono.is_empty() || sample_rate == 0 {
        return None;
    }
    let seconds = mono.len() as f64 / ANALYSIS_RATE as f64;
    if seconds < 2.5 {
        return None;
    }
    let frame_count = mono.len() / HOP;
    if frame_count < 32 {
        return None;
    }

    let mut envelope = build_envelope(mono, frame_count);
    let fps = ANALYSIS_RATE as f64 / HOP as f64;
    normalize_envelope(&mut envelope, fps);

    let lag_min = 2usize.max((fps * 60.0 / MAX_BPM).floor() as usize);
    let mut lag_max = (fps * 60.0 / MIN_BPM).ceil() as usize;
    if lag_max * 2 >= frame_count {
        lag_max = (lag_min + 2).max((frame_count - 2) / 2);
    }
    if lag_max <= lag_min {
        return None;
    }

    let acf = autocorrelation(&envelope, lag_max * 2);
    let grid = grid_scores(&envelope, lag_max);

    let mut max_acf = 0f64;
    let mut max_grid = 0f64;
    for lag in lag_min..=lag_max {
        max_acf = max_acf.max(acf.get(lag).copied().unwrap_or(0.0));
        max_grid = max_grid.max(grid.get(lag).copied().unwrap_or(0.0));
    }
    if max_acf <= 1e-9 {
        return None;
    }
    let max_grid = if max_grid <= 1e-9 { 1.0 } else { max_grid };

    let mut scores = vec![0f64; lag_max + 2];
    let mut best_lag: i64 = -1;
    let mut best_score = f64::NEG_INFINITY;

    for lag in lag_min..=lag_max {
        let bpm = 60.0 * fps / lag as f64;
        let prior = (-0.5 * ((bpm / 122.0).ln() / 0.55).powi(2)).exp();
        let score = (0.55 * acf[lag] / max_acf + 0.45 * grid[lag] / max_grid) * prior;
        scores[lag] = score;
        if score > best_score {
            best_score = score;
            best_lag = lag as i64;
        }
    }
    if best_lag <= 0 {
        return None;
    }

    let faster_lag = (best_lag / 2) as usize;
    if faster_lag >= lag_min && faster_lag < scores.len() {
        let faster_bpm = 60.0 * fps / faster_lag as f64;
        if faster_bpm <= 208.0 && scores[faster_lag] >= best_score * 0.80 {
            best_lag = faster_lag as i64;
            best_score = scores[faster_lag];
        }
    }
    let _ = best_score;

    let best_lag = best_lag as usize;
    let peak = acf.get(best_lag).copied().unwrap_or(0.0);
    let mut refined = best_lag as f64;
    if let Some(r1) = refine_period(&envelope, best_lag) {
        refined = r1;
    }
    if let Some(r2) = refit_period_from_peaks(&envelope, refined) {
        if (r2 - refined).abs() < refined * 0.03 {
            refined = r2;
        }
    }
    if refined <= 1.0 {
        return None;
    }

    let bpm_value = 60.0 * fps / refined;

    let mut values: Vec<f64> = (lag_min..=lag_max)
        .map(|lag| acf.get(lag).copied().unwrap_or(0.0))
        .collect();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = values[values.len() / 2];
    let confidence = ((peak - median) / 0.45).clamp(0.0, 1.0);

    Some(Detection {
        bpm: bpm_value,
        confidence,
    })
}

/// onset 包络（频谱通量）。
fn build_envelope(mono: &[f32], frame_count: usize) -> Vec<f32> {
    let mut window = vec![0f32; FRAME_SIZE];
    for (i, w) in window.iter_mut().enumerate() {
        *w = (0.5 * (1.0 - (2.0 * std::f64::consts::PI * i as f64 / (FRAME_SIZE - 1) as f64).cos()))
            as f32;
    }

    let mut re = vec![0f32; FRAME_SIZE];
    let mut im = vec![0f32; FRAME_SIZE];
    let mut previous = vec![0f32; FRAME_SIZE / 2];
    let mut envelope = vec![0f32; frame_count];

    for (f, slot) in envelope.iter_mut().enumerate() {
        let offset = f * HOP;
        for i in 0..FRAME_SIZE {
            let index = offset + i;
            re[i] = if index < mono.len() {
                (mono[index] as f64 * window[i] as f64) as f32
            } else {
                0.0
            };
            im[i] = 0.0;
        }

        fft(&mut re, &mut im);

        let mut flux = 0f64;
        for k in 1..FRAME_SIZE / 2 {
            let magnitude =
                ((re[k] as f64) * (re[k] as f64) + (im[k] as f64) * (im[k] as f64)).sqrt();
            let logged = (1.0 + 120.0 * magnitude).ln();
            let diff = logged - previous[k] as f64;
            if diff > 0.0 {
                flux += diff;
            }
            previous[k] = logged as f32;
        }
        *slot = flux as f32;
    }
    envelope
}

/// 迭代 FFT（原地，长度须为 2 的幂；与 JS 版逐行同构）。
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    if n <= 1 || im.len() < n {
        return;
    }

    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut length = 2usize;
    while length <= n {
        let angle = -2.0 * std::f64::consts::PI / length as f64;
        let w_re = angle.cos();
        let w_im = angle.sin();
        let half = length >> 1;

        let mut start = 0usize;
        while start < n {
            let mut cur_re = 1f64;
            let mut cur_im = 0f64;
            for k in 0..half {
                let u = start + k;
                let v = u + half;
                let vr = re[v] as f64 * cur_re - im[v] as f64 * cur_im;
                let vi = re[v] as f64 * cur_im + im[v] as f64 * cur_re;
                re[v] = (re[u] as f64 - vr) as f32;
                im[v] = (im[u] as f64 - vi) as f32;
                re[u] = (re[u] as f64 + vr) as f32;
                im[u] = (im[u] as f64 + vi) as f32;

                let next_re = cur_re * w_re - cur_im * w_im;
                cur_im = cur_re * w_im + cur_im * w_re;
                cur_re = next_re;
            }
            start += length;
        }
        length <<= 1;
    }
}

/// 去局部均值（滑窗用前缀和，Float64 累加）后按峰值归一。
fn normalize_envelope(envelope: &mut [f32], fps: f64) {
    let n = envelope.len();
    if n == 0 {
        return;
    }
    let window = 3usize.max(js_round(fps * 0.4).max(0.0) as usize);

    let mut prefix = vec![0f64; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + envelope[i] as f64;
    }

    let half = window / 2;
    let mut local = vec![0f32; n];
    for (i, slot) in local.iter_mut().enumerate() {
        let a = i.saturating_sub(half);
        let b = (i + half).min(n - 1);
        *slot = ((prefix[b + 1] - prefix[a]) / (b - a + 1) as f64) as f32;
    }

    let mut peak = 0f64;
    for i in 0..n {
        let mut value = envelope[i] as f64 - local[i] as f64;
        if value < 0.0 {
            value = 0.0;
        }
        envelope[i] = value as f32;
        if value > peak {
            peak = value;
        }
    }
    if peak > 1e-6 {
        for slot in envelope.iter_mut() {
            *slot = (*slot as f64 / peak) as f32;
        }
    }
}

fn autocorrelation(envelope: &[f32], max_lag: usize) -> Vec<f64> {
    let n = envelope.len();
    let mut limit = max_lag;
    if limit >= n {
        limit = n.saturating_sub(1);
    }
    if limit < 1 {
        return vec![0.0];
    }

    let mut acf = vec![0f64; limit + 1];
    let mut total = 0f64;
    for v in envelope {
        total += (*v as f64) * (*v as f64);
    }
    if total <= 1e-9 {
        return acf;
    }

    for (lag, slot) in acf.iter_mut().enumerate() {
        let mut sum = 0f64;
        let mut i = 0usize;
        while i + lag < n {
            sum += envelope[i] as f64 * envelope[i + lag] as f64;
            i += 1;
        }
        *slot = sum / total;
    }
    acf
}

fn grid_scores(envelope: &[f32], max_lag: usize) -> Vec<f64> {
    let n = envelope.len();
    let mut result = vec![0f64; max_lag + 1];
    if n == 0 {
        return result;
    }
    let mut total = 0f64;
    for v in envelope {
        total += *v as f64;
    }
    if total <= 1e-9 {
        return result;
    }
    let overall = total / n as f64;

    for lag in 1..=max_lag {
        let mut best = 0f64;
        for phase in 0..lag {
            let mut sum = 0f64;
            let mut count = 0usize;
            let mut i = phase;
            while i < n {
                sum += envelope[i] as f64;
                count += 1;
                i += lag;
            }
            if count < 2 {
                continue;
            }
            let average = sum / count as f64;
            if average > best {
                best = average;
            }
        }
        result[lag] = best / overall;
    }
    result
}

fn correlate(data: &[f32], lag: usize) -> f64 {
    let mut sum = 0f64;
    let mut i = 0usize;
    while i + lag < data.len() {
        sum += data[i] as f64 * data[i + lag] as f64;
        i += 1;
    }
    sum
}

/// 4 倍线性插值后再做抛物线细化，得到亚帧周期的周期估计。
fn refine_period(envelope: &[f32], coarse_lag: usize) -> Option<f64> {
    const FACTOR: usize = 4;
    let n = envelope.len();
    if n < 4 {
        return None;
    }

    let up_len = (n - 1) * FACTOR + 1;
    let mut up = vec![0f32; up_len];
    for i in 0..n - 1 {
        let a = envelope[i];
        let delta = envelope[i + 1] - a;
        for k in 0..FACTOR {
            up[i * FACTOR + k] = (a as f64 + delta as f64 * (k as f64 / FACTOR as f64)) as f32;
        }
    }
    up[up_len - 1] = envelope[n - 1];

    let center = (coarse_lag * FACTOR) as i64;
    let span = (2 * FACTOR) as i64;
    let mut best_value = f64::NEG_INFINITY;
    let mut best_lag = if center > 0 { center as usize } else { 0 };

    let mut lag = center - span;
    while lag <= center + span {
        if lag >= 1 {
            let l = lag as usize;
            if l < up_len - 1 {
                let sum = correlate(&up, l);
                if sum > best_value {
                    best_value = sum;
                    best_lag = l;
                }
            }
        }
        lag += 1;
    }

    let mut delta = 0f64;
    if best_lag > 1 && best_lag + 1 < up_len {
        let y0 = correlate(&up, best_lag - 1);
        let y1 = best_value;
        let y2 = correlate(&up, best_lag + 1);
        let denominator = y0 - 2.0 * y1 + y2;
        if denominator.abs() > 1e-9 {
            let d = 0.5 * (y0 - y2) / denominator;
            if d > -1.0 && d < 1.0 {
                delta = d;
            }
        }
    }

    Some((best_lag as f64 + delta) / FACTOR as f64)
}

/// 用包络峰值的「锚点 + 最近整数倍」回归重新拟合周期。
fn refit_period_from_peaks(envelope: &[f32], period_frames: f64) -> Option<f64> {
    let n = envelope.len();
    if n < 3 {
        return None;
    }

    let mut peaks: Vec<f64> = Vec::new();
    let mut strengths: Vec<f64> = Vec::new();

    for i in 1..n - 1 {
        let value = envelope[i] as f64;
        if value <= 0.2 {
            continue;
        }
        if value < envelope[i - 1] as f64 || value <= envelope[i + 1] as f64 {
            continue;
        }

        let y0 = envelope[i - 1] as f64;
        let y1 = value;
        let y2 = envelope[i + 1] as f64;
        let denominator = y0 - 2.0 * y1 + y2;
        let mut d = if denominator.abs() > 1e-9 {
            0.5 * (y0 - y2) / denominator
        } else {
            0.0
        };
        if d > 0.5 {
            d = 0.5;
        }
        if d < -0.5 {
            d = -0.5;
        }

        peaks.push(i as f64 + d);
        strengths.push(value);
    }

    if peaks.len() < 6 {
        return None;
    }

    let mut used = vec![false; strengths.len()];
    let mut anchors: Vec<usize> = Vec::new();
    let anchor_count = strengths.len().min(4);
    for _ in 0..anchor_count {
        let mut best: i64 = -1;
        for i in 0..strengths.len() {
            if !used[i] && (best < 0 || strengths[i] > strengths[best as usize]) {
                best = i as i64;
            }
        }
        if best < 0 {
            break;
        }
        anchors.push(best as usize);
        used[best as usize] = true;
    }

    let mut best_period = 0f64;
    let mut best_inliers = 0usize;

    for &anchor_index in &anchors {
        let anchor = peaks[anchor_index];
        let mut period = period_frames;

        for iteration in 0..3 {
            let mut numerator = 0f64;
            let mut denominator = 0f64;
            let mut inliers = 0usize;

            for peak in &peaks {
                let offset = *peak - anchor;
                let k = js_round(offset / period);
                if k == 0.0 {
                    continue;
                }
                let residual = offset - k * period;
                if residual.abs() > period * 0.2 {
                    continue;
                }
                numerator += k * offset;
                denominator += k * k;
                inliers += 1;
            }

            if denominator <= 0.0 {
                break;
            }
            let next = numerator / denominator;
            if next <= 0.0 || (next - period).abs() > period * 0.05 {
                break;
            }
            period = next;

            if iteration == 2 && inliers > best_inliers {
                best_inliers = inliers;
                best_period = period;
            }
        }
    }

    if best_inliers == 0 {
        return None;
    }
    Some(best_period)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 合成节拍轨：每个节拍一个 20ms 的 1kHz 衰减正弦，便于包络出尖峰。
    fn click_track(bpm: f64, seconds: f64) -> Vec<f32> {
        let rate = ANALYSIS_RATE as f64;
        let total = (seconds * rate) as usize;
        let mut out = vec![0f32; total];
        let period = 60.0 / bpm * rate;
        let click_len = (rate * 0.02) as usize;
        let mut start_f = 0f64;
        while (start_f as usize) < total {
            let start = start_f as usize;
            for i in 0..click_len {
                if start + i >= total {
                    break;
                }
                let t = i as f64 / rate;
                let env = (-t / 0.005).exp();
                let wave = (2.0 * std::f64::consts::PI * 1000.0 * t).sin();
                out[start + i] += (0.8 * env * wave) as f32;
            }
            start_f += period;
        }
        out
    }

    #[test]
    fn js_round_matches_javascript() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(2.4), 2.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(-2.6), -3.0);
        assert_eq!(js_round(0.0), 0.0);
    }

    #[test]
    fn fft_matches_naive_dft() {
        let n = 8usize;
        let signal: Vec<f64> = (0..n)
            .map(|i| ((i as f64 * 0.7).sin() + 0.3 * i as f64) as f32 as f64)
            .collect();
        let mut re: Vec<f32> = signal.iter().map(|v| *v as f32).collect();
        let mut im = vec![0f32; n];
        fft(&mut re, &mut im);

        for k in 0..n {
            let mut dr = 0f64;
            let mut di = 0f64;
            for (t, x) in signal.iter().enumerate() {
                let angle = -2.0 * std::f64::consts::PI * k as f64 * t as f64 / n as f64;
                dr += x * angle.cos();
                di += x * angle.sin();
            }
            assert!((re[k] as f64 - dr).abs() < 1e-3, "re[{k}] = {}", re[k]);
            assert!((im[k] as f64 - di).abs() < 1e-3, "im[{k}] = {}", im[k]);
        }
    }

    #[test]
    fn bit_reversal_path_handles_power_of_two() {
        let mut re = vec![1f32, 2.0, 3.0, 4.0];
        let mut im = vec![0f32; 4];
        fft(&mut re, &mut im);
        // DFT 的 0 号 bin 应等于时域和。
        assert!((re[0] - 10.0).abs() < 1e-4);
        assert!(im[0].abs() < 1e-4);
    }

    #[test]
    fn pcm_decoding_scales_and_offsets() {
        let mut raw = vec![0u8; 44];
        raw.extend_from_slice(&i16::MAX.to_le_bytes());
        raw.extend_from_slice(&i16::MIN.to_le_bytes());
        raw.extend_from_slice(&0i16.to_le_bytes());
        let mono = pcm_s16le_to_mono(&raw, 44);
        assert_eq!(mono.len(), 3);
        assert!((mono[0] - 1.0).abs() < 1e-4);
        assert!((mono[1] + 1.0).abs() < 1e-4);
        assert_eq!(mono[2], 0.0);
        // 头部不足 44 字节时不应 panic。
        assert!(pcm_s16le_to_mono(&raw[..10], 44).is_empty());
    }

    #[test]
    fn autocorrelation_finds_periodic_lag() {
        let mut envelope = vec![0f32; 600];
        for i in (0..600).step_by(50) {
            envelope[i] = 1.0;
        }
        let acf = autocorrelation(&envelope, 120);
        let mut best = 40usize;
        for lag in 41..=60 {
            if acf[lag] > acf[best] {
                best = lag;
            }
        }
        assert_eq!(best, 50);
    }

    #[test]
    fn grid_scores_prefers_true_period() {
        let mut envelope = vec![0f32; 600];
        for i in (0..600).step_by(50) {
            envelope[i] = 1.0;
        }
        let grid = grid_scores(&envelope, 120);
        assert!(grid[50] > grid[47]);
        assert!(grid[50] > grid[53]);
        // 求和为 0 时整表归零，不 panic。
        let zeros = grid_scores(&vec![0f32; 100], 10);
        assert!(zeros.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn normalize_removes_dc_offset() {
        let mut envelope = vec![2f32; 200];
        normalize_envelope(&mut envelope, 11025.0 / 256.0);
        assert!(envelope.iter().all(|v| *v == 0.0));

        let mut spikes = vec![0f32; 200];
        spikes[20] = 1.0;
        normalize_envelope(&mut spikes, 11025.0 / 256.0);
        assert!((spikes[20] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn refit_recovers_known_period() {
        // 8 个间距 21 帧的三角峰，回归应回到 21 附近。
        let mut envelope = vec![0f32; 300];
        for k in 0..8 {
            let i = 20 + k * 21;
            envelope[i - 1] = 0.6;
            envelope[i] = 1.0;
            envelope[i + 1] = 0.5;
        }
        let period = refit_period_from_peaks(&envelope, 20.0).expect("应能拟合出周期");
        assert!((period - 21.0).abs() < 0.6, "period = {period}");
    }

    #[test]
    fn refine_period_interpolates_around_coarse_lag() {
        let mut envelope = vec![0f32; 400];
        for i in (0..400).step_by(21) {
            envelope[i] = 1.0;
        }
        let refined = refine_period(&envelope, 21).expect("应给出细化周期");
        assert!((refined - 21.0).abs() < 0.6, "refined = {refined}");
    }

    #[test]
    fn too_short_or_silent_returns_none() {
        assert!(detect_samples(&[], ANALYSIS_RATE).is_none());
        assert!(detect_samples(&vec![0f32; ANALYSIS_RATE as usize], 0).is_none());
        // 2 秒（< 2.5 秒）
        assert!(detect_samples(&vec![0.1f32; ANALYSIS_RATE as usize * 2], ANALYSIS_RATE).is_none());
        // 10 秒纯静音：能量为 0，测不出来但不 panic。
        assert!(detect_samples(&vec![0f32; ANALYSIS_RATE as usize * 10], ANALYSIS_RATE).is_none());
    }

    #[test]
    fn detects_synthetic_click_track() {
        let samples = click_track(120.0, 30.0);
        let result = detect_samples(&samples, ANALYSIS_RATE).expect("应测出 BPM");
        assert!((result.bpm - 120.0).abs() < 4.0, "bpm = {}", result.bpm);
        assert!(result.confidence >= 0.0 && result.confidence <= 1.0);

        let fast = click_track(90.0, 30.0);
        let slow_result = detect_samples(&fast, ANALYSIS_RATE).expect("应测出 BPM");
        assert!(
            (slow_result.bpm - 90.0).abs() < 4.0,
            "bpm = {}",
            slow_result.bpm
        );
    }
}
