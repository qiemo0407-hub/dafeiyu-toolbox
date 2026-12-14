# 大肥鱼工具箱（Rust 版）

B 站视频下载 / UP 主批量下载 / 音频提取 / NCM 解锁 / 格式转换 / BPM 测速 / 混音助手——
七合一 Windows 本地工具箱。Electron 版的全功能 Rust + Tauri 2 重写：
单文件 exe 约 11 MB（旧版 250 MB），运行期零 cmd / PowerShell / reg.exe 子进程。

> 全程本机运行，不上传任何本地文件；视频解析与下载需访问对应平台。

## 核心功能

| 功能 | 说明 |
|---|---|
| 🎬 视频解析 | B 站链接 / BV 号 / av 号 / b23.tv 短链；合集整包、分P、最高 8K；扫码登录后解锁高清晰度 |
| 👤 UP 主批量下载 | 贴 UP 主空间链接或纯 UID，勾选投稿批量下载；全选 / 只选最近 10 条；视频或纯音频 |
| 🎵 音频提取 | 从本地视频扒音轨：M4A 直拷 / MP3 320k / WAV / FLAC；同名自动编号 |
| 🔓 音频解锁 | 网易云 .ncm 一键解回 MP3 / FLAC；按元数据重命名、导出封面；原文件不变 |
| 🔄 格式转换 | 音频互转、图片互转；右键菜单一键「提取音频」「转码为 MP4」 |
| 🥁 BPM 测速 | 自动识别节拍 + 手动打点校准 |
| 🎚️ 混音助手 | 预延迟 / 混响 / 压缩释放 / 延迟计算，随 BPM 联动 |

**其它特性**：单实例锁（重复启动唤起已有窗口）、`--page=xxx` 直达功能页、
前端就绪事件驱动的右键动作（无固定延迟）、托盘常驻、剪贴板识别 B 站链接、
白天/夜间主题、自定义背景、引擎随包内置（yt-dlp / FFmpeg）。

## 目录结构

```
├── core/          # 纯 Rust 业务核心（下载/提取/转换/解锁/BPM/B站登录，95 个单测）
├── src-tauri/     # Tauri 2 外壳（窗口/托盘/单实例/命令装配）
├── ui/            # 前端（零依赖 HTML/CSS/JS：index.html + renderer.js + shim.js）
├── tools/
│   ├── bin/       # 本机链接器包装器源码（zig-cc.rs 等，见下）
│   └── overrides/ # 无 windres 环境的依赖覆盖（见下）
└── .cargo/config-example.toml
```

## 环境要求

- Rust（stable，`x86_64-pc-windows-gnu` 或 `x86_64-pc-windows-msvc` 均可）
- Windows 10/11（WebView2 运行时，系统一般自带）
- 下载/转码引擎 `yt-dlp.exe`、`ffmpeg.exe`：放到 exe 同目录 `vendor\bin\`
  （便携包已内置；自行编译时可从 yt-dlp / FFmpeg 官方下载）

## 构建编译

```powershell
# 常规环境（官方 Rust + 正常 mingw/MSVC 工具链）直接：
cargo build --release
cargo test -p dafeiyu-core          # 95 个单测

# 产物：target/release/dafeiyu-toolbox.exe
# 另需把 WebView2Loader.dll（target/release/ 下已生成）与 vendor/bin 引擎放在 exe 同目录。
```

### 关于 `tools/overrides` 与 `tools/bin`

- `tools/overrides/`：三份本地依赖覆盖（`tauri-winres` 跳过 Windows 资源编译、
  `windows-link` / `getrandom` 为等价本地拷贝），已通过根 `Cargo.toml` 的
  `[patch.crates-io]` 以**相对路径**启用，对常规环境无害；工具链完整的机器
  删掉 patch 段也能正常编译。
- `tools/bin/zig-cc.rs`：链接器包装器（rust-lld GNU 驱动 + 导入表完整性自检 +
  GNU ld 兜底），仅用于修复特定 GNU ld / rust-lld 的 .idata 组装缺陷。
  常规环境**不需要**；遇到同类链接问题时参照 `.cargo/config-example.toml` 启用。

## 使用示例

```powershell
# 直达功能页（home/parse/extract/unlock/convert/bpm/mix/uploader）
dafeiyu-toolbox.exe --page=uploader

# 资源管理器右键「用大肥鱼工具箱提取音频」传入文件（程序自动注册，见设置）
dafeiyu-toolbox.exe --ming-si-extract "C:\video.mp4"
```

数据位置：设置与登录态在 `%APPDATA%\大肥鱼工具箱\`；默认下载目录在
`%USERPROFILE%\Videos\大肥鱼工具箱\`。

## 注意事项

- 本程序未做代码签名；SmartScreen 提示「未知发布者」属正常现象。
- B 站未登录时清晰度由平台决定；遇 `412 Request is blocked` 风控提示时，
  在应用内扫码登录后重试更稳。
- 仅供学习与个人备份用途；下载内容版权归原 UP 主所有，请遵守平台规则并支持正版。

## 持续集成

`.github/workflows/` 提供 CI（fmt / check / 95 个单测 / Release 构建）与
推送 `v*` 标签自动发布多平台包的 Release 工作流。首次克隆后如目录为空，
请从仓库 Releases 或提交历史中补齐，或参考本地 `.github-staging/`。

## 许可证

[MIT](./LICENSE) — 首页插画版权归原作所有；`yt-dlp` / `FFmpeg` 等随包引擎
遵循各自官方许可，仓库不分发二进制。
