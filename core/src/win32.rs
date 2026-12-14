//! 原生 Win32 小能力：提示音、剪贴板文本、托盘气泡通知。
//!
//! 这三个功能此前都靠临时/常驻拉起 PowerShell 进程实现（`[console]::beep()`、
//! `Get-Clipboard`、NotifyIcon 脚本），这里改为直接调用系统 API，零进程开销。
//! 普通链接方式（工具链自带 mingw 导入库），不引入 raw-dylib。

use std::ffi::c_void;

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;
const HWND_MESSAGE: isize = -3; // 消息专用窗口父句柄
const NIM_ADD: u32 = 0;
const NIM_DELETE: u32 = 2;
const NIF_INFO: u32 = 0x0010;
const NIIF_INFO: u32 = 0x0001;
// IDI_INFORMATION = 32516（OIC_INFORMATION）：系统共享信息图标

#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalLock(hmem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(hmem: *mut c_void) -> i32;
    fn GlobalSize(hmem: *mut c_void) -> usize;
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
    fn SetClipboardData(format: u32, hmem: *mut c_void) -> *mut c_void;
    fn Beep(freq: u32, duration: u32) -> i32;
    fn RegisterClassW(wc: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn LoadIconW(instance: *mut c_void, name: *const u16) -> *mut c_void;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
    fn ShellExecuteW(
        hwnd: *mut c_void,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

/// UTF-16 以 NUL 结尾的 Vec（Win32 宽字符 API 通用入参）。
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// WNDCLASSW（x64：72 字节）
#[repr(C)]
struct WndClassW {
    style: u32,
    wnd_proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
}

/// NOTIFYICONDATAW（W2K 版：截至 dwInfoFlags，cbSize=960，x64 对齐后）
#[repr(C)]
struct NotifyIconDataW {
    cb_size: u32,
    hwnd: *mut c_void,
    uid: u32,
    uflags: u32,
    callback: u32,
    icon: *mut c_void,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    timeout_or_version: u32,
    info_title: [u16; 64],
    info_flags: u32,
}

/// 复制 UTF-16 字符串到定长数组（截断保底）。
fn fill_utf16(dst: &mut [u16], text: &str) {
    for (slot, ch) in dst.iter_mut().zip(text.encode_utf16()) {
        *slot = ch;
    }
}

/// 系统提示音（对应 PowerShell 的 `[console]::beep()`，即 800Hz / 200ms）。
/// 同步阻塞 200ms，调用方如需异步请自行 `thread::spawn`。
pub fn beep() {
    unsafe {
        Beep(800, 200);
    }
}

/// 读取剪贴板纯文本；无文本或剪贴板被占用时返回 None。
pub fn clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let result = (|| {
            if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let capacity = GlobalSize(handle) / 2;
            let mut chars = Vec::with_capacity(capacity);
            for i in 0..capacity {
                let ch = *ptr.add(i);
                if ch == 0 {
                    break;
                }
                chars.push(ch);
            }
            GlobalUnlock(handle);
            Some(String::from_utf16_lossy(&chars))
        })();
        CloseClipboard();
        result
    }
}

/// 写入剪贴板纯文本（单测辅助用；成功后系统接管内存，不要释放）。
pub fn set_clipboard_text(text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let bytes = units.len() * 2;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hmem.is_null() {
            return false;
        }
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
        GlobalUnlock(hmem);
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        let ok = EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, hmem).is_null();
        CloseClipboard();
        ok
    }
}

/// 托盘气泡通知（对应旧 PowerShell 的 NotifyIcon BalloonTip）。
/// 建一个临时托盘图标 → 弹气泡 → 6 秒后移除图标；全程零 PowerShell。
pub fn balloon(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        unsafe {
            let mut class_name: Vec<u16> = "DafeiyuBalloonHost".encode_utf16().collect();
            class_name.push(0);
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WndClassW {
                style: 0,
                wnd_proc: DefWindowProcW,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                instance,
                icon: std::ptr::null_mut(),
                cursor: std::ptr::null_mut(),
                background: std::ptr::null_mut(),
                menu_name: std::ptr::null(),
                class_name: class_name.as_ptr(),
            };
            if RegisterClassW(&wc) == 0 {
                return;
            }
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE as *mut c_void,
                std::ptr::null_mut(),
                instance,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                return;
            }

            let icon_res: Vec<u16> = "#32516".encode_utf16().chain(std::iter::once(0)).collect();
            // IDI_INFORMATION(32516)：系统共享信息图标
            let icon = LoadIconW(std::ptr::null_mut(), icon_res.as_ptr());

            let mut data = NotifyIconDataW {
                cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
                hwnd,
                uid: 1,
                uflags: NIF_INFO,
                callback: 0,
                icon,
                tip: [0; 128],
                state: 0,
                state_mask: 0,
                info: [0; 256],
                timeout_or_version: 5000,
                info_title: [0; 64],
                info_flags: NIIF_INFO,
            };
            fill_utf16(&mut data.tip, "大肥鱼工具箱");
            fill_utf16(&mut data.info, &body);
            fill_utf16(&mut data.info_title, &title);

            Shell_NotifyIconW(NIM_ADD, &data);
            std::thread::sleep(std::time::Duration::from_millis(6000));
            Shell_NotifyIconW(NIM_DELETE, &data);
            DestroyWindow(hwnd);
        }
    });
}

/// 用系统默认方式打开文件/文件夹（替代旧版 `cmd /C start`）。
/// 返回 true 表示 ShellExecuteW 报告成功（返回值 > 32）。
pub fn shell_open(path: &str) -> bool {
    unsafe {
        let verb = wide("open");
        let file = wide(path);
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        ) > 32
    }
}

/// 在资源管理器中定位到某个文件（替代旧版 `explorer /select,<path>`）。
pub fn shell_select(path: &str) -> bool {
    unsafe {
        let file = wide("explorer.exe");
        let params = wide(&format!("/select,{path}"));
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            1,
        ) > 32
    }
}

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_roundtrip() {
        assert!(set_clipboard_text("大肥鱼剪贴板闭环测试 abc123"));
        let read = clipboard_text();
        assert_eq!(read.as_deref(), Some("大肥鱼剪贴板闭环测试 abc123"));
    }

    #[test]
    fn beep_and_balloon_no_crash() {
        beep();
        balloon("单测标题", "单测气泡内容，出现 6 秒后自动消失");
        // 气泡线程异步执行，等它注册完成
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}
