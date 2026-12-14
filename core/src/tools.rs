//! 外部引擎（ffmpeg / yt-dlp）定位：优先随包 vendor/bin，其次用户目录，最后系统 PATH。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 当前可执行文件所在目录。
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 随包分发的引擎目录。
pub fn vendor_bin() -> PathBuf {
    if let Ok(dir) = std::env::var("DAFEIYU_BIN") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return path;
        }
    }
    let exe_dir = exe_dir();
    let direct = exe_dir.join("vendor").join("bin");
    if direct.is_dir() {
        return direct;
    }
    // 兼容 Electron 目录结构：<exe_dir>/resources/app/vendor/bin
    let nested = exe_dir
        .join("resources")
        .join("app")
        .join("vendor")
        .join("bin");
    if nested.is_dir() {
        return nested;
    }
    // 开发态：从 target/debug 向上找仓库根的 vendor/bin
    let mut cursor: Option<&Path> = Some(exe_dir.as_path());
    for _ in 0..4 {
        let Some(dir) = cursor else { break };
        let candidate = dir.join("vendor").join("bin");
        if candidate.is_dir() {
            return candidate;
        }
        cursor = dir.parent();
    }
    direct
}

fn with_exe(name: &str) -> String {
    if name.to_lowercase().ends_with(".exe") {
        name.to_string()
    } else {
        format!("{name}.exe")
    }
}

/// 找一个外部程序；找不到返回 None。
pub fn locate(name: &str) -> Option<PathBuf> {
    let exe = with_exe(name);
    let mut candidates = vec![vendor_bin().join(&exe)];
    if let Ok(appdata) = std::env::var("APPDATA") {
        candidates.push(
            PathBuf::from(appdata)
                .join("大肥鱼工具箱")
                .join("bin")
                .join(&exe),
        );
    }
    for candidate in candidates {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    which(&exe)
}

fn which(name: &str) -> Option<PathBuf> {
    let mut cmd = Command::new("where");
    cmd.arg(name);
    hidden(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = crate::decode::decode_buffer(&out.stdout);
    text.lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

/// 子进程不要弹黑框。
#[cfg(windows)]
pub fn hidden(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hidden(_cmd: &mut Command) {}
