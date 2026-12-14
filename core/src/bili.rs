//! B 站扫码登录 / 合集识别（移植自 lib/bili.js）。
//!
//! 流程与原版一致：申请二维码 → 轮询状态（waiting / scanned / succeeded / expired）
//! → 成功后从 Set-Cookie 里抓 SESSDATA / bili_jct / DedeUserID / buvid3 → nav 校验用户信息。
//! 登录态存进 Store（键 `login`，内部字段 cookies / uid / uname 与原 login.json 一致），
//! 同时导出给 yt-dlp 用的 cookies.txt（Netscape 格式）。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use regex::Regex;
use reqwest::blocking::{Client, Response};
use reqwest::header::{COOKIE, REFERER, SET_COOKIE, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::store::{user_data_dir, Store};

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
pub const BILI_HOME: &str = "https://www.bilibili.com";
pub const QR_GENERATE_URL: &str =
    "https://passport.bilibili.com/x/passport-login/web/qrcode/generate";
pub const QR_POLL_URL: &str = "https://passport.bilibili.com/x/passport-login/web/qrcode/poll";
pub const NAV_URL: &str = "https://api.bilibili.com/x/web-interface/nav";
pub const VIEW_URL: &str = "https://api.bilibili.com/x/web-interface/view";

/// 单次请求超时（对应 JS `fetchWithTimeout` 的 15000）。
pub const REQUEST_TIMEOUT_MS: u64 = 15000;
/// 二维码轮询间隔（由上层定时器使用，对应 JS `setInterval(..., 2000)`）。
pub const POLL_INTERVAL_MS: u64 = 2000;
/// 连续轮询失败多少次后放弃（对应 JS `loginErrorCount >= 5`）。
pub const MAX_POLL_ERRORS: u32 = 5;
/// 二维码位图边长（对应 JS `QRCode.toDataURL(url, { width: 240 })`）。
pub const QR_SIZE: u32 = 240;

/// 登录态在 settings 里的存储键；内部字段名与 login.json 完全一致。
pub const STORE_KEY: &str = "login";
/// 需要长期保存的 Cookie 名（顺序即 cookie 头拼接顺序）。
pub const LOGIN_COOKIE_NAMES: [&str; 4] = ["SESSDATA", "bili_jct", "DedeUserID", "buvid3"];
/// 事件通道名，与 Electron 版一致。
pub const LOGIN_EVENT: &str = "login:event";

// ---------- 登录态 ----------

/// 与 JS `BiliLogin` 的内存状态一一对应。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoginState {
    pub cookies: BTreeMap<String, String>,
    pub uid: Option<i64>,
    pub uname: Option<String>,
}

impl LoginState {
    /// 从 Store 读回登录态；损坏的数据按未登录处理。
    pub fn load(store: &Store) -> Self {
        store
            .get(STORE_KEY)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default()
    }

    /// 写回 Store（对应 JS `persist()`，写失败同样不阻塞登录流程）。
    pub fn persist(&self, store: &mut Store) {
        if let Ok(value) = serde_json::to_value(self) {
            store.set(STORE_KEY, value);
        }
    }

    /// 对应 JS `get isLoggedIn`。
    pub fn is_logged_in(&self) -> bool {
        self.cookies
            .get("SESSDATA")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
    }

    /// 对应 JS `get cookieHeader`：轮询时也要带 buvid3，所以不能拿 isLoggedIn 当条件。
    pub fn cookie_header(&self) -> Option<String> {
        let parts: Vec<String> = LOGIN_COOKIE_NAMES
            .iter()
            .filter_map(|name| {
                self.cookies
                    .get(*name)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("{name}={value}"))
            })
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("; "))
        }
    }

    /// 只保留 4 个白名单 Cookie（对应 JS `storeCookie`）。
    pub fn store_cookie(&mut self, name: &str, value: &str) {
        if LOGIN_COOKIE_NAMES.contains(&name) && !value.is_empty() {
            self.cookies.insert(name.to_string(), value.to_string());
        }
    }

    /// Netscape Cookie 文件正文（给 yt-dlp 的 `--cookies` 用）。
    pub fn netscape_cookie_text(&self) -> String {
        let mut lines = vec!["# Netscape HTTP Cookie File".to_string(), String::new()];
        for name in LOGIN_COOKIE_NAMES {
            if let Some(value) = self.cookies.get(name).filter(|v| !v.is_empty()) {
                lines.push(format!(
                    ".bilibili.com\tTRUE\t/\tFALSE\t9999999999\t{name}\t{value}"
                ));
            }
        }
        lines.join("\n")
    }

    /// 写 cookies.txt；未登录时改写为删除。返回成功写入的路径。
    pub fn write_cookie_file(&self) -> Option<PathBuf> {
        if !self.is_logged_in() {
            self.remove_cookie_file();
            return None;
        }
        let file = cookie_file();
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        fs::write(&file, self.netscape_cookie_text()).ok()?;
        Some(file)
    }

    /// 对应 JS `get cookieFilePath`：未登录返回 None，文件缺失时补写。
    pub fn cookie_file_path(&self) -> Option<PathBuf> {
        if !self.is_logged_in() {
            return None;
        }
        let file = cookie_file();
        if !file.exists() {
            self.write_cookie_file();
        }
        if file.exists() {
            Some(file)
        } else {
            None
        }
    }

    pub fn remove_cookie_file(&self) {
        let file = cookie_file();
        if file.exists() {
            let _ = fs::remove_file(file);
        }
    }

    /// 只清内存与 cookie 文件；存进 Store 的部分由 [`logout`] 负责。
    pub fn logout(&mut self) {
        self.cookies.clear();
        self.uid = None;
        self.uname = None;
        self.remove_cookie_file();
    }

    /// 对应 JS `captureFromResponse`：从 Set-Cookie 里挑白名单 Cookie。
    fn capture_from_response(&mut self, res: &Response) {
        for raw in res.headers().get_all(SET_COOKIE).iter() {
            let Ok(text) = raw.to_str() else { continue };
            let first = text.split(';').next().unwrap_or("");
            let Some(eq) = first.find('=') else { continue };
            if eq == 0 {
                continue;
            }
            self.store_cookie(first[..eq].trim(), first[eq + 1..].trim());
        }
        if self.is_logged_in() {
            self.write_cookie_file();
        }
    }
}

/// cookies.txt 路径（%APPDATA%\大肥鱼工具箱\cookies.txt）。
pub fn cookie_file() -> PathBuf {
    user_data_dir().join("cookies.txt")
}

// ---------- HTTP ----------

fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_millis(REQUEST_TIMEOUT_MS))
        .build()
        .map_err(|e| e.to_string())
}

fn request_error(err: reqwest::Error) -> String {
    if err.is_timeout() {
        "请求超时，请检查网络后重试".to_string()
    } else {
        err.to_string()
    }
}

/// 取 `message` 字段，空串按 fallback 处理（对应 JS `json.message || fallback`）。
fn message_or(json: &Value, fallback: &str) -> String {
    match json.get("message").and_then(Value::as_str) {
        Some(text) if !text.is_empty() => text.to_string(),
        _ => fallback.to_string(),
    }
}

// ---------- 扫码流程 ----------

/// `generate` 接口的返回值（对应 JS `{ url, key }`）。
#[derive(Debug, Clone, Serialize)]
pub struct QrTicket {
    pub url: String,
    pub key: String,
}

/// 轮询状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollState {
    Succeeded,
    Expired,
    Scanned,
    Waiting,
}

impl PollState {
    pub fn as_str(&self) -> &'static str {
        match self {
            PollState::Succeeded => "succeeded",
            PollState::Expired => "expired",
            PollState::Scanned => "scanned",
            PollState::Waiting => "waiting",
        }
    }
}

/// B 站 data.code → 轮询状态；未知 code 返回 None（由调用方拼错误文案）。
fn poll_state(code: i64) -> Option<PollState> {
    match code {
        0 => Some(PollState::Succeeded),
        86038 => Some(PollState::Expired),
        86090 => Some(PollState::Scanned),
        86101 => Some(PollState::Waiting),
        _ => None,
    }
}

/// 对应 `encodeURIComponent`（这里只用于 qrcode_key）。
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(*byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 申请二维码，顺带抓一次 Set-Cookie（buvid3 就是这么来的）。
pub fn generate_qr_code(login: &mut LoginState) -> Result<QrTicket, String> {
    let client = http_client()?;
    let res = client
        .get(QR_GENERATE_URL)
        .header(USER_AGENT, UA)
        .header(REFERER, BILI_HOME)
        .send()
        .map_err(request_error)?;
    let status = res.status().as_u16();
    if status != 200 {
        return Err(format!("生成二维码失败：HTTP {status}"));
    }
    login.capture_from_response(&res);
    let json: Value = res.json().map_err(|e| e.to_string())?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code != 0 {
        return Err(format!(
            "B 站接口错误（{code}）：{}",
            message_or(&json, "未知错误")
        ));
    }
    let data = json.get("data");
    let url = data
        .and_then(|d| d.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let key = data
        .and_then(|d| d.get("qrcode_key"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if url.is_empty() || key.is_empty() {
        return Err("二维码响应缺少 url / qrcode_key 字段".to_string());
    }
    Ok(QrTicket {
        url: url.to_string(),
        key: key.to_string(),
    })
}

/// 轮询一次扫码状态；网络/接口异常返回 Err（由上层累计失败次数）。
pub fn poll_qr_code(login: &mut LoginState, qrcode_key: &str) -> Result<PollState, String> {
    let client = http_client()?;
    let url = format!("{QR_POLL_URL}?qrcode_key={}", url_encode(qrcode_key));
    let mut request = client
        .get(url)
        .header(USER_AGENT, UA)
        .header(REFERER, BILI_HOME);
    if let Some(cookie) = login.cookie_header() {
        request = request.header(COOKIE, cookie);
    }
    let res = request.send().map_err(request_error)?;
    let status = res.status().as_u16();
    if status != 200 {
        return Err(format!("轮询失败：HTTP {status}"));
    }
    login.capture_from_response(&res);
    let json: Value = res.json().map_err(|e| e.to_string())?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code != 0 {
        return Err(format!("B 站接口错误（{code}）：{}", message_or(&json, "")));
    }
    let data = json.get("data").filter(|d| !d.is_null());
    let state_code = data
        .and_then(|d| d.get("code"))
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    if let Some(state) = poll_state(state_code) {
        return Ok(state);
    }
    let state_message = data
        .and_then(|d| d.get("message"))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| message_or(&json, ""));
    Err(format!("B 站接口错误（{state_code}）：{state_message}"))
}

/// nav 接口返回的用户信息。
#[derive(Debug, Clone, Serialize)]
pub struct UserInfo {
    pub uid: i64,
    pub name: String,
    pub is_login: bool,
}

/// 对应 JS `fetchUserInfo`。
pub fn fetch_user_info(login: &LoginState) -> Result<UserInfo, String> {
    if !login.is_logged_in() {
        return Err("尚未登录".to_string());
    }
    let client = http_client()?;
    let res = client
        .get(NAV_URL)
        .header(COOKIE, login.cookie_header().unwrap_or_default())
        .header(USER_AGENT, UA)
        .header(REFERER, BILI_HOME)
        .send()
        .map_err(request_error)?;
    let status = res.status().as_u16();
    if status != 200 {
        return Err(format!("获取用户信息失败：HTTP {status}"));
    }
    let json: Value = res.json().map_err(|e| e.to_string())?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(0);
    let data = json.get("data").filter(|d| !d.is_null());
    let is_login_flag = data.and_then(|d| d.get("isLogin")).and_then(Value::as_bool);
    if code == -101 || is_login_flag == Some(false) {
        return Ok(UserInfo {
            uid: 0,
            name: String::new(),
            is_login: false,
        });
    }
    if code != 0 {
        return Err(format!("B 站接口错误（{code}）：{}", message_or(&json, "")));
    }
    let uid = data
        .and_then(|d| d.get("mid"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let name = data
        .and_then(|d| d.get("uname"))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("未知用户")
        .to_string();
    Ok(UserInfo {
        uid,
        name,
        is_login: true,
    })
}

/// 对应 JS `friendlyLoginError`。
pub fn friendly_login_error(message: &str) -> String {
    let lower = message.to_lowercase();
    if lower.contains("network")
        || lower.contains("enotfound")
        || lower.contains("econnrefused")
        || lower.contains("fetch failed")
    {
        return "网络连不上，检查一下是不是断网了".to_string();
    }
    if lower.contains("timeout") || lower.contains("timedout") || message.contains("超时") {
        return "请求超时了，B 站可能访问不了，稍后再试".to_string();
    }
    if lower.contains("certificate") || lower.contains("ssl") || message.contains("安全连接") {
        return "安全连接失败，可能网络被劫持或代理有问题".to_string();
    }
    message.to_string()
}

// ---------- 二维码渲染 ----------

/// 把登录链接渲染成 SVG（替代 npm `qrcode` 的 toDataURL）。
pub fn qr_svg(text: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| format!("二维码生成失败：{e}"))?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(QR_SIZE, QR_SIZE)
        .quiet_zone(true)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#FFFFFF"))
        .build();
    Ok(svg)
}

/// SVG 转 data URL（前端可直接塞进 img/src）。
pub fn qr_data_url(svg: &str) -> String {
    format!(
        "data:image/svg+xml;base64,{}",
        BASE64.encode(svg.as_bytes())
    )
}

// ---------- login:start / login:cancel / login:logout / login:status ----------

/// 一次扫码登录会话（对应 main.js 里的 loginSession / loginErrorCount）。
#[derive(Debug, Default)]
pub struct LoginFlow {
    errors: u32,
}

impl LoginFlow {
    pub fn new() -> Self {
        LoginFlow { errors: 0 }
    }

    pub fn error_count(&self) -> u32 {
        self.errors
    }

    /// 对应 `login:start`：申请二维码并推 `login:event {stage:"qr"}`。
    /// 返回体里带 `qrSvg` / `qrDataUrl` / `url` / `key`，其余字段与原版一致。
    pub fn start(
        &mut self,
        login: &mut LoginState,
        emit: &dyn Fn(&str, Value),
    ) -> Result<Value, String> {
        self.errors = 0;
        match generate_qr_code(login) {
            Ok(ticket) => {
                let url = ticket.url;
                let key = ticket.key;
                let svg = qr_svg(&url).ok();
                let data_url = svg.as_deref().map(qr_data_url);
                emit(
                    LOGIN_EVENT,
                    json!({
                        "stage": "qr",
                        "url": url.clone(),
                        "key": key.clone(),
                        "qrSvg": svg.clone(),
                        "qrDataUrl": data_url.clone(),
                    }),
                );
                Ok(json!({
                    "ok": true,
                    "url": url,
                    "key": key,
                    "qrSvg": svg,
                    "qrDataUrl": data_url,
                }))
            }
            Err(message) => {
                let friendly = friendly_login_error(&message);
                emit(
                    LOGIN_EVENT,
                    json!({ "stage": "failed", "message": format!("二维码加载失败：{friendly}") }),
                );
                Err(friendly)
            }
        }
    }

    /// 轮询一次；返回 true 表示流程结束（成功 / 过期 / 连续失败）。
    /// 成功后会把登录态写进 Store 并刷新 cookies.txt（等价 JS 里的 persist + writeCookieFile）。
    pub fn poll(
        &mut self,
        login: &mut LoginState,
        store: &mut Store,
        qrcode_key: &str,
        emit: &dyn Fn(&str, Value),
    ) -> bool {
        match poll_qr_code(login, qrcode_key) {
            Ok(PollState::Waiting) => {
                self.errors = 0;
                false
            }
            Ok(PollState::Scanned) => {
                self.errors = 0;
                emit(LOGIN_EVENT, json!({ "stage": "scanned" }));
                false
            }
            Ok(PollState::Expired) => {
                self.errors = 0;
                emit(LOGIN_EVENT, json!({ "stage": "expired" }));
                true
            }
            Ok(PollState::Succeeded) => {
                self.errors = 0;
                emit(LOGIN_EVENT, json!({ "stage": "succeeded" }));
                match fetch_user_info(login) {
                    Ok(info) if info.is_login => {
                        login.uid = Some(info.uid);
                        login.uname = Some(info.name.clone());
                        login.persist(store);
                        login.write_cookie_file();
                        emit(
                            LOGIN_EVENT,
                            json!({ "stage": "userinfo", "name": info.name, "uid": info.uid }),
                        );
                    }
                    _ => {
                        // 校验失败也要把 Cookie 落盘，前端统一显示「已登录用户」。
                        login.persist(store);
                        login.write_cookie_file();
                        emit(
                            LOGIN_EVENT,
                            json!({ "stage": "userinfo", "name": "已登录用户" }),
                        );
                    }
                }
                true
            }
            Err(_) => {
                self.errors += 1;
                if self.errors >= MAX_POLL_ERRORS {
                    self.errors = 0;
                    emit(
                        LOGIN_EVENT,
                        json!({ "stage": "failed", "message": "登录失败：网络不稳，请重试" }),
                    );
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// 对应 `login:logout`。
pub fn logout(login: &mut LoginState, store: &mut Store) -> Value {
    login.logout();
    store.set(STORE_KEY, Value::Null);
    json!({ "ok": true, "loggedIn": false })
}

/// 对应 `login:status`：nav 校验一次，网络异常时保留展示并标 stale。
pub fn login_status(login: &mut LoginState, store: &mut Store) -> Value {
    if !login.is_logged_in() {
        return json!({ "loggedIn": false });
    }
    match fetch_user_info(login) {
        Ok(info) if info.is_login => {
            login.uid = Some(info.uid);
            login.uname = Some(info.name.clone());
            login.persist(store);
            json!({ "loggedIn": true, "name": info.name, "uid": info.uid })
        }
        Ok(_) => {
            // -101 / isLogin=false：登录已失效，直接退出。
            login.logout();
            store.set(STORE_KEY, Value::Null);
            json!({ "loggedIn": false })
        }
        Err(_) => json!({
            "loggedIn": true,
            "name": login.uname.clone().unwrap_or_else(|| "已登录用户".to_string()),
            "uid": login.uid,
            "stale": true,
        }),
    }
}

// ---------- 合集识别 ----------

/// 视频所属合集信息；字段与 JS 返回对象一致。
#[derive(Debug, Clone, Serialize)]
pub struct CollectionInfo {
    pub sid: i64,
    pub mid: Option<i64>,
    pub title: String,
    pub total: usize,
    pub url: String,
    pub bvid: Option<String>,
}

/// 检测单个视频是否属于某个 B 站合集（ugc_season）。
/// 失败一律静默返回 None，不阻断普通下载。
pub fn detect_collection(target: &str, cookie_header: Option<&str>) -> Option<CollectionInfo> {
    if target.is_empty() {
        return None;
    }
    let bv_re = Regex::new(r"(?i)\b(bv[0-9a-z]{8,12})\b").ok()?;
    let av_re = Regex::new(r"(?i)\bav(\d{2,})\b").ok()?;
    let query = if let Some(caps) = bv_re.captures(target) {
        format!("bvid={}", caps.get(1)?.as_str())
    } else if let Some(caps) = av_re.captures(target) {
        format!("aid={}", caps.get(1)?.as_str())
    } else {
        return None;
    };

    let client = http_client().ok()?;
    let mut request = client
        .get(format!("{VIEW_URL}?{query}"))
        .header(USER_AGENT, UA)
        .header(REFERER, BILI_HOME);
    if let Some(cookie) = cookie_header.filter(|value| !value.is_empty()) {
        request = request.header(COOKIE, cookie);
    }
    let res = request.send().ok()?;
    if res.status().as_u16() != 200 {
        return None;
    }
    let json: Value = res.json().ok()?;
    let data = json.get("data")?.as_object()?;
    let season = data.get("ugc_season").filter(|value| !value.is_null())?;
    let sid = season
        .get("id")
        .and_then(Value::as_i64)
        .filter(|v| *v != 0)?;
    let mid = data
        .get("owner")
        .and_then(|owner| owner.get("mid"))
        .and_then(Value::as_i64);

    let mut total = 0usize;
    if let Some(sections) = season.get("sections").and_then(Value::as_array) {
        for section in sections {
            if let Some(episodes) = section.get("episodes").and_then(Value::as_array) {
                total += episodes.len();
            }
        }
    }

    let title = season
        .get("title")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            data.get("title")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
        })
        .unwrap_or("合集")
        .to_string();
    let url = match mid {
        Some(mid) => {
            format!("https://space.bilibili.com/{mid}/channel/collectiondetail?sid={sid}")
        }
        None => format!("https://www.bilibili.com/medialist/play/{sid}"),
    };
    let bvid = data.get("bvid").and_then(Value::as_str).map(str::to_string);

    Some(CollectionInfo {
        sid,
        mid,
        title,
        total,
        url,
        bvid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_state() {
        let mut login = LoginState::default();
        assert!(!login.is_logged_in());
        assert_eq!(login.cookie_header(), None);
        login.store_cookie("SESSDATA", "abc");
        login.store_cookie("buvid3", "xyz");
        login.store_cookie("other", "ignored");
        login.store_cookie("bili_jct", "");
        assert!(login.is_logged_in());
        assert_eq!(
            login.cookie_header().as_deref(),
            Some("SESSDATA=abc; buvid3=xyz")
        );
        assert_eq!(login.cookies.len(), 2);
        login.logout();
        assert!(!login.is_logged_in());
        assert_eq!(login.cookie_header(), None);
    }

    #[test]
    fn netscape_text() {
        let mut login = LoginState::default();
        login.store_cookie("SESSDATA", "abc");
        login.store_cookie("DedeUserID", "42");
        let text = login.netscape_cookie_text();
        assert_eq!(
            text,
            "# Netscape HTTP Cookie File\n\n.bilibili.com\tTRUE\t/\tFALSE\t9999999999\tSESSDATA\tabc\n.bilibili.com\tTRUE\t/\tFALSE\t9999999999\tDedeUserID\t42"
        );
    }

    #[test]
    fn store_roundtrip() {
        let dir = std::env::temp_dir().join(format!("dafeiyu-bili-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        {
            let mut store = Store::new(&dir);
            let mut login = LoginState::default();
            login.store_cookie("SESSDATA", "abc");
            login.uid = Some(42);
            login.uname = Some("阿鱼".to_string());
            login.persist(&mut store);
        }
        let store = Store::new(&dir);
        let loaded = LoginState::load(&store);
        assert!(loaded.is_logged_in());
        assert_eq!(loaded.uid, Some(42));
        assert_eq!(loaded.uname.as_deref(), Some("阿鱼"));
        assert_eq!(loaded.cookie_header().as_deref(), Some("SESSDATA=abc"));
        // 损坏/缺失的登录态按未登录处理
        let empty_dir =
            std::env::temp_dir().join(format!("dafeiyu-bili-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&empty_dir);
        let empty = Store::new(&empty_dir);
        assert!(!LoginState::load(&empty).is_logged_in());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&empty_dir);
    }

    #[test]
    fn friendly_messages() {
        assert_eq!(
            friendly_login_error("fetch failed"),
            "网络连不上，检查一下是不是断网了"
        );
        assert_eq!(
            friendly_login_error("请求超时，请检查网络后重试"),
            "请求超时了，B 站可能访问不了，稍后再试"
        );
        assert_eq!(
            friendly_login_error("SSL handshake failed"),
            "安全连接失败，可能网络被劫持或代理有问题"
        );
        assert_eq!(friendly_login_error("别的错误"), "别的错误");
    }

    #[test]
    fn poll_states() {
        assert_eq!(poll_state(0), Some(PollState::Succeeded));
        assert_eq!(poll_state(86038), Some(PollState::Expired));
        assert_eq!(poll_state(86090), Some(PollState::Scanned));
        assert_eq!(poll_state(86101), Some(PollState::Waiting));
        assert_eq!(poll_state(-1), None);
        assert_eq!(PollState::Scanned.as_str(), "scanned");
    }

    #[test]
    fn url_encoding() {
        assert_eq!(url_encode("abc-123_x.y"), "abc-123_x.y");
        assert_eq!(url_encode("a b"), "a%20b");
        assert_eq!(url_encode("key+/="), "key%2B%2F%3D");
    }

    #[test]
    fn qr_rendering() {
        let svg = qr_svg("https://www.bilibili.com").expect("svg");
        assert!(svg.contains("<svg"));
        let data_url = qr_data_url(&svg);
        assert!(data_url.starts_with("data:image/svg+xml;base64,"));
        assert!(data_url.len() > 64);
    }

    #[test]
    fn collection_early_exit_without_network() {
        assert!(detect_collection("", None).is_none());
        assert!(detect_collection("https://example.com/video/123", None).is_none());
    }
}
