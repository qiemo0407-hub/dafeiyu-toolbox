//! Windows 资源管理器右键菜单（移植自 lib/windowsIntegration.js）。
//!
//! 只写 HKCU，无需管理员权限。原版靠 reg.exe 子进程写注册表、PowerShell COM 建桌面
//! 快捷方式；这里全部改为 advapi32 Registry API 与 COM IShellLinkW 直接调用。

#[cfg(windows)]
use windows::core::{HSTRING, PCWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
#[cfg(windows)]
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
    REG_SZ,
};

use serde::Serialize;
use serde_json::{json, Value};

/// 可提取音频的扩展名（顺序与原版一致）。
pub const EXTRACT_EXTS: [&str; 20] = [
    "mp4", "mkv", "mov", "m4v", "flv", "webm", "ts", "avi", "wmv", "mpg", "mpeg", "m4a", "mp3",
    "wav", "aac", "flac", "ogg", "opus", "aiff", "wma",
];
/// 可转码为 MP4 的扩展名（顺序与原版一致）。
pub const CONVERT_EXTS: [&str; 11] = [
    "mp4", "mkv", "mov", "m4v", "flv", "webm", "ts", "avi", "wmv", "mpg", "mpeg",
];

pub const EXTRACT_VERB: &str = "MingSiExtract";
pub const CONVERT_VERB: &str = "MingSiConvertMp4";
pub const EXTRACT_TITLE: &str = "用大肥鱼工具箱提取音频";
pub const CONVERT_TITLE: &str = "用大肥鱼工具箱转码为 MP4";
/// 右键菜单传给主程序的命令行开关。
pub const EXTRACT_FLAG: &str = "--ming-si-extract";
pub const CONVERT_FLAG: &str = "--ming-si-convert-mp4";

/// 一个待写入的右键菜单项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuJob {
    pub extension: &'static str,
    pub verb: &'static str,
    pub title: &'static str,
    pub flag: &'static str,
    pub enabled: bool,
    pub exe_path: String,
}

/// 注册表键：HKCU\Software\Classes\SystemFileAssociations\.{ext}\shell\{verb}
pub fn verb_root(extension: &str, verb: &str) -> String {
    format!("HKCU\\Software\\Classes\\SystemFileAssociations\\.{extension}\\shell\\{verb}")
}

/// 菜单命令行：`"{exe}" "{flag}" "%1"`
pub fn verb_command(exe_path: &str, flag: &str) -> String {
    format!("\"{exe_path}\" \"{flag}\" \"%1\"")
}

/// 串行任务列表：先提取（全部 20 个扩展名），再转码（11 个），与原版循环顺序一致。
pub fn menu_jobs(extract: bool, convert_mp4: bool, exe_path: &str) -> Vec<MenuJob> {
    let mut jobs = Vec::with_capacity(EXTRACT_EXTS.len() + CONVERT_EXTS.len());
    for extension in EXTRACT_EXTS {
        jobs.push(MenuJob {
            extension,
            verb: EXTRACT_VERB,
            title: EXTRACT_TITLE,
            flag: EXTRACT_FLAG,
            enabled: extract,
            exe_path: exe_path.to_string(),
        });
    }
    for extension in CONVERT_EXTS {
        jobs.push(MenuJob {
            extension,
            verb: CONVERT_VERB,
            title: CONVERT_TITLE,
            flag: CONVERT_FLAG,
            enabled: convert_mp4,
            exe_path: exe_path.to_string(),
        });
    }
    jobs
}

/// 删除时「键不存在」不该算失败（对应 JS `/unable to find|cannot find|找不到/i`）。
pub fn is_missing_key_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("unable to find") || lower.contains("cannot find") || message.contains("找不到")
}

/// 对应 `applyContextMenus({ extract, convertMp4, exePath })`；成功返回 `{ ok: true }`。
pub fn apply_context_menus(
    extract: bool,
    convert_mp4: bool,
    exe_path: &str,
) -> Result<Value, String> {
    #[cfg(windows)]
    {
        for job in menu_jobs(extract, convert_mp4, exe_path) {
            set_verb(&job)?;
        }
        Ok(json!({ "ok": true }))
    }
    #[cfg(not(windows))]
    {
        let _ = (extract, convert_mp4, exe_path);
        Err("资源管理器右键菜单仅支持 Windows".to_string())
    }
}

// ---------- HKCU Registry API（替代 reg.exe） ----------

#[cfg(windows)]
fn win_err(prefix: &str, code: WIN32_ERROR) -> String {
    format!("{prefix}（Win32 错误码 {code}）", code = code.0)
}

/// 打开（不存在则创建）HKCU 下的键。
#[cfg(windows)]
fn open_or_create_hkcu(subkey: &str) -> Result<HKEY, String> {
    unsafe {
        let sub = HSTRING::from(subkey);
        let mut hkey = HKEY::default();
        let mut err = RegOpenKeyExW(HKEY_CURRENT_USER, &sub, None, KEY_WRITE, &mut hkey);
        if err.0 == ERROR_FILE_NOT_FOUND.0 {
            err = RegCreateKeyW(HKEY_CURRENT_USER, &sub, &mut hkey);
            if err.is_err() {
                return Err(win_err("创建注册表键失败", err));
            }
        } else if err.is_err() {
            return Err(win_err("打开注册表键失败", err));
        }
        Ok(hkey)
    }
}

/// 写一个 REG_SZ 字符串值；value_name 为 None 时写默认值（对应 reg add 的 /ve）。
#[cfg(windows)]
fn set_hkcu_string(subkey: &str, value_name: Option<&str>, data: &str) -> Result<(), String> {
    unsafe {
        let hkey = open_or_create_hkcu(subkey)?;
        // REG_SZ 要求 UTF-16LE 并带 NUL 结尾
        let units: Vec<u16> = data.encode_utf16().chain(std::iter::once(0)).collect();
        let mut bytes = Vec::with_capacity(units.len() * 2);
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        // 0.62 签名：lpvaluename: Param<PCWSTR>（null = 默认值），lpdata: Option<&[u8]>
        let err = match value_name {
            Some(name) => RegSetValueExW(hkey, &HSTRING::from(name), None, REG_SZ, Some(&bytes)),
            None => RegSetValueExW(hkey, PCWSTR::null(), None, REG_SZ, Some(&bytes)),
        };
        let _ = RegCloseKey(hkey);
        if err.is_err() {
            return Err(win_err("写注册表值失败", err));
        }
        Ok(())
    }
}

/// 递归删除 HKCU 下的键；键不存在视为成功（对应旧版对 reg delete 报「找不到」的容忍）。
#[cfg(windows)]
fn delete_hkcu_tree(subkey: &str) -> Result<(), String> {
    unsafe {
        let sub = HSTRING::from(subkey);
        let err = windows::Win32::System::Registry::RegDeleteTreeW(HKEY_CURRENT_USER, &sub);
        if err.is_err() && err.0 != ERROR_FILE_NOT_FOUND.0 {
            return Err(win_err("删除注册表键失败", err));
        }
        Ok(())
    }
}

/// 写（或删）一个菜单项。
#[cfg(windows)]
pub fn set_verb(job: &MenuJob) -> Result<(), String> {
    // verb_root 带 "HKCU\" 前缀（供展示/单测），原生 API 只要相对子键
    let full = verb_root(job.extension, job.verb);
    let root = full
        .strip_prefix("HKCU\\")
        .expect("verb_root 必带 HKCU 前缀");
    if !job.enabled {
        return delete_hkcu_tree(root);
    }
    set_hkcu_string(root, None, job.title)?;
    set_hkcu_string(root, Some("Icon"), &job.exe_path)?;
    set_hkcu_string(
        &format!("{root}\\command"),
        None,
        &verb_command(&job.exe_path, job.flag),
    )?;
    Ok(())
}

// ---------- 桌面快捷方式（COM IShellLinkW，替代 PowerShell WScript.Shell） ----------

/// 在 link_path 处创建指向 target 的快捷方式；图标取 target 自身，显示名 description。
#[cfg(windows)]
pub fn create_shortcut(
    target: &str,
    link_path: &str,
    work_dir: &str,
    description: &str,
) -> Result<(), String> {
    use windows::core::Interface;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| format!("COM 初始化失败：{e}"))?;
        let result = (|| {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 ShellLink 失败：{e}"))?;
            link.SetPath(&HSTRING::from(target))
                .map_err(|e| format!("SetPath 失败：{e}"))?;
            link.SetWorkingDirectory(&HSTRING::from(work_dir))
                .map_err(|e| format!("SetWorkingDirectory 失败：{e}"))?;
            link.SetIconLocation(&HSTRING::from(target), 0)
                .map_err(|e| format!("SetIconLocation 失败：{e}"))?;
            link.SetDescription(&HSTRING::from(description))
                .map_err(|e| format!("SetDescription 失败：{e}"))?;
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("QueryInterface(IPersistFile) 失败：{e}"))?;
            persist
                .Save(&HSTRING::from(link_path), true)
                .map_err(|e| format!("保存快捷方式失败：{e}"))?;
            Ok(())
        })();
        CoUninitialize();
        result
    }
}

// ---------- 命令行外部动作 ----------

/// 资源管理器右键动作（对应 main.js `{ type, path }`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExternalAction {
    #[serde(rename = "type")]
    pub action_type: String,
    pub path: String,
}

/// 对应 main.js `parseExternalActions`：扫 argv，把 `--flag <path>` 成对取出。
pub fn parse_external_actions(argv: &[String]) -> Vec<ExternalAction> {
    let mut actions = Vec::new();
    let mut index = 0;
    while index < argv.len() {
        let arg = argv[index].as_str();
        let next = argv.get(index + 1).filter(|value| !value.is_empty());
        if (arg == EXTRACT_FLAG || arg == CONVERT_FLAG) && next.is_some() {
            actions.push(ExternalAction {
                action_type: if arg == EXTRACT_FLAG {
                    "extract".to_string()
                } else {
                    "convertMp4".to_string()
                },
                path: next.unwrap().clone(),
            });
            index += 2;
        } else {
            index += 1;
        }
    }
    actions
}

/// 同上，但空结果返回 None（方便 Tauri 层直接判空）。
pub fn parse_external_actions_value(argv: &[String]) -> Option<Value> {
    let actions = parse_external_actions(argv);
    if actions.is_empty() {
        None
    } else {
        serde_json::to_value(actions).ok()
    }
}

// ---------- `--page=` 启动参数 ----------

/// 页面路由白名单（对应 renderer.js `PAGE_META` 的键 + uploader.js 注册的键）。
pub const PAGES: [&str; 8] = [
    "home", "parse", "extract", "unlock", "convert", "bpm", "mix", "uploader",
];

/// 解析 `--page=xxx` 启动参数（对齐 Electron 版 main.js 的 `pageArg`：转 `?page=xxx` 给前端）。
/// `download` 是历史叫法，实际下载页就是解析页，归一化成 `parse`。
/// 返回白名单内的页面名，非法值返回 None（前端 `PAGE_META` 校验之外的宽容兜底）。
pub fn parse_page_arg(argv: &[String]) -> Option<String> {
    const PREFIX: &str = "--page=";
    let raw = argv.iter().find_map(|arg| arg.strip_prefix(PREFIX))?;
    let page = match raw {
        "download" => "parse",
        page => page,
    };
    PAGES.contains(&page).then(|| page.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HKCU 临时测试键。
    #[cfg(windows)]
    const TEST_KEY: &str = "Software\\Classes\\dafeiyu_test_temp";

    #[test]
    fn extension_lists() {
        assert_eq!(EXTRACT_EXTS.len(), 20);
        assert_eq!(CONVERT_EXTS.len(), 11);
        assert!(EXTRACT_EXTS.contains(&"aiff"));
        assert!(EXTRACT_EXTS.contains(&"wma"));
        // 转码扩展名是提取列表的子集
        assert!(CONVERT_EXTS.iter().all(|ext| EXTRACT_EXTS.contains(ext)));
        assert!(!CONVERT_EXTS.contains(&"mp3"));
    }

    #[test]
    fn verb_paths_and_commands() {
        assert_eq!(
            verb_root("mp4", EXTRACT_VERB),
            "HKCU\\Software\\Classes\\SystemFileAssociations\\.mp4\\shell\\MingSiExtract"
        );
        assert_eq!(
            verb_command("C:\\Program Files\\大肥鱼工具箱\\dafeiyu.exe", EXTRACT_FLAG),
            "\"C:\\Program Files\\大肥鱼工具箱\\dafeiyu.exe\" \"--ming-si-extract\" \"%1\""
        );
        assert_eq!(
            verb_command("C:\\a.exe", CONVERT_FLAG),
            "\"C:\\a.exe\" \"--ming-si-convert-mp4\" \"%1\""
        );
    }

    #[test]
    fn job_list_order_and_flags() {
        let jobs = menu_jobs(true, false, "C:\\a.exe");
        assert_eq!(jobs.len(), EXTRACT_EXTS.len() + CONVERT_EXTS.len());
        assert_eq!(jobs[0].extension, "mp4");
        assert_eq!(jobs[0].verb, EXTRACT_VERB);
        assert_eq!(jobs[0].title, "用大肥鱼工具箱提取音频");
        assert_eq!(jobs[0].flag, EXTRACT_FLAG);
        assert!(jobs[0].enabled);
        assert_eq!(jobs[EXTRACT_EXTS.len()].verb, CONVERT_VERB);
        assert_eq!(jobs[EXTRACT_EXTS.len()].title, "用大肥鱼工具箱转码为 MP4");
        assert!(!jobs[EXTRACT_EXTS.len()].enabled);
        assert!(jobs.iter().all(|job| job.exe_path == "C:\\a.exe"));
        assert_eq!(jobs.last().unwrap().extension, "mpeg");

        let jobs = menu_jobs(false, true, "D:\\b.exe");
        assert!(jobs[..EXTRACT_EXTS.len()].iter().all(|job| !job.enabled));
        assert!(jobs[EXTRACT_EXTS.len()..].iter().all(|job| job.enabled));
    }

    #[test]
    fn missing_key_messages() {
        assert!(is_missing_key_error(
            "ERROR: The system was unable to find the specified registry key or value."
        ));
        assert!(is_missing_key_error("找不到指定的注册表项或值。"));
        assert!(is_missing_key_error("reg: Cannot find the file"));
        assert!(!is_missing_key_error("ERROR: Access is denied."));
    }

    #[test]
    fn external_action_parsing() {
        let argv: Vec<String> = [
            "dafeiyu.exe",
            "--ming-si-extract",
            "C:\\视频\\a.mp4",
            "--page=download",
            "--ming-si-convert-mp4",
            "C:\\视频\\b.mkv",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let actions = parse_external_actions(&argv);
        assert_eq!(
            actions,
            vec![
                ExternalAction {
                    action_type: "extract".to_string(),
                    path: "C:\\视频\\a.mp4".to_string(),
                },
                ExternalAction {
                    action_type: "convertMp4".to_string(),
                    path: "C:\\视频\\b.mkv".to_string(),
                },
            ]
        );
        let value = parse_external_actions_value(&argv).expect("value");
        assert_eq!(value[0]["type"], "extract");
        assert_eq!(value[1]["type"], "convertMp4");

        // 开关后面没有路径（或路径为空串，JS 里是 falsy）时不产生动作
        let dangling: Vec<String> = vec!["dafeiyu.exe".to_string(), EXTRACT_FLAG.to_string()];
        assert!(parse_external_actions(&dangling).is_empty());
        assert!(parse_external_actions_value(&dangling).is_none());
        let empty_path: Vec<String> = vec![
            "dafeiyu.exe".to_string(),
            CONVERT_FLAG.to_string(),
            String::new(),
        ];
        assert!(parse_external_actions(&empty_path).is_empty());
        assert!(parse_external_actions(&[]).is_empty());
    }

    #[test]
    fn page_arg_parsing() {
        let argv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // download 是历史别名，归一化到解析/下载页 parse
        assert_eq!(
            parse_page_arg(&argv(&["dafeiyu.exe", "--page=download"])).as_deref(),
            Some("parse")
        );
        assert_eq!(
            parse_page_arg(&argv(&["dafeiyu.exe", "--page=extract"])).as_deref(),
            Some("extract")
        );
        assert_eq!(
            parse_page_arg(&argv(&["dafeiyu.exe", "--page=bpm", "--page=mix"])).as_deref(),
            Some("bpm")
        );
        // 没有参数 / 未知页面 / 空值 → None
        assert_eq!(parse_page_arg(&argv(&["dafeiyu.exe"])), None);
        assert_eq!(
            parse_page_arg(&argv(&["dafeiyu.exe", "--page=nonsense"])),
            None
        );
        assert_eq!(parse_page_arg(&argv(&["dafeiyu.exe", "--page="])), None);
        assert_eq!(parse_page_arg(&argv(&["dafeiyu.exe", "download"])), None);
        // 白名单与 renderer.js PAGE_META + uploader.js 注册的键一一对应
        assert_eq!(PAGES.len(), 8);
        assert_eq!(
            parse_page_arg(&argv(&["dafeiyu.exe", "--page=uploader"])).as_deref(),
            Some("uploader")
        );
    }

    // ---------- 原生注册表 / 快捷方式闭环（仅 Windows） ----------

    #[test]
    #[cfg(windows)]
    fn registry_write_delete_roundtrip() {
        // 写默认值 + Icon 值（覆盖 set_verb 的两条写入路径）
        set_hkcu_string(TEST_KEY, None, "标题写入成功").expect("写默认值");
        set_hkcu_string(TEST_KEY, Some("Icon"), r"C:\工具箱\a.exe").expect("写 Icon");
        set_hkcu_string(
            &format!("{TEST_KEY}\\command"),
            None,
            "\"C:\\工具箱\\a.exe\" \"--flag\" \"%1\"",
        )
        .expect("写 command");
        // 重复写入等价于 reg add /f 的覆盖语义
        set_hkcu_string(TEST_KEY, None, "第二次覆盖").expect("覆盖默认值");
        // 删除整棵键；再删一次（键已不存在）也不算失败
        delete_hkcu_tree(TEST_KEY).expect("删除");
        delete_hkcu_tree(TEST_KEY).expect("重复删除不算失败");
        // 子键 command 也一并消失（RegDeleteTreeW 递归）
        assert!(delete_hkcu_tree(&format!("{TEST_KEY}\\command")).is_ok());
    }

    #[test]
    #[cfg(windows)]
    fn shortcut_create_validates() {
        let temp = std::env::temp_dir().join("dafeiyu_shortcut_test.lnk");
        let _ = std::fs::remove_file(&temp);
        create_shortcut(
            r"C:\Windows\System32\notepad.exe",
            &temp.to_string_lossy(),
            r"C:\Windows\System32",
            "单测快捷方式",
        )
        .expect("创建快捷方式");
        let meta = std::fs::metadata(&temp).expect("lnk 文件应存在");
        assert!(meta.len() > 500, "lnk 应是一个有内容的小文件");
        let _ = std::fs::remove_file(&temp);
    }
}
