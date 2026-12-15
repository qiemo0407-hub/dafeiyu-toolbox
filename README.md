# 大肥鱼工具箱

**Windows x64 · v3.2.1 封面修正版**

从 B 站链接、BV 号或 UP 主空间挑选视频和分 P，批量加入下载队列，再用本地工具提取音频、转换格式、测算 BPM 或计算混音参数。

[下载与历史版本](https://github.com/qiemo0407-hub/dafeiyu-toolbox/releases) · [更新记录](CHANGELOG.md) · [Windows 构建说明](docs/BUILD-WINDOWS.md)

## 界面预览

[![UP 主批量下载页，网格展示视频封面、时长、语言选项和已选任务](docs/screenshots/uploader.png)](docs/screenshots/uploader.png)

| 工具箱首页 | 设置中心 |
| :---: | :---: |
| [![首页的下载、音频和混音工具入口](docs/screenshots/home.png)](docs/screenshots/home.png) | [![设置中心的分 P 策略、网格视图、去重与归档选项](docs/screenshots/settings.png)](docs/screenshots/settings.png) |

点击图片可查看原图。截图取自 3.2.1 前端的离线预览，投稿、封面和播放量均为演示数据。

## 本版变化

- **封面恢复显示**。列表和网格会优先加载可视区域附近的封面。滚动浏览时，远处的投稿按需加载。
- **蓝白界面**。支持深浅主题，批量操作栏固定显示。任务进度和历史记录集中在下载中心。
- **设置中心**。按 Ctrl+K 搜索六类设置。可按组恢复默认值，保存失败后可重试。
- **批量下载**。按标题、BV 号或分类筛选，记住分 P、视图、去重和归档偏好。

## 安装与升级

需要 Windows 10/11 x64 和 Microsoft Edge WebView2 Runtime。升级前从托盘退出旧版，备份设置与媒体文件。

在 Releases 中找到 v3.2.1 后，按使用方式选择附件。若页面只列出旧版，请等待新版发布。GitHub 自动生成的 Source code 压缩包仅含源码。

| 附件 | 使用方式 |
| --- | --- |
| `Dafeiyu-Toolbox-3.2.1-Windows-x64-Setup.exe` | 选择新安装目录，可创建桌面快捷方式。安装器可能请求权限，不会覆盖同名非空目录。 |
| `Dafeiyu-Toolbox-3.2.1-Windows-x64-Portable.zip` | 完整解压至新的可写目录，保留加载库和 `vendor/bin`，运行 `dafeiyu-toolbox.exe`。 |

**旧包和封面修正版均显示 3.2.1**。本版安装器未签名。请从可信发布页下载，在下载目录用 PowerShell 计算所选附件的哈希，与同页 `SHA256SUMS.txt` 中对应文件名的值逐位核对。

```powershell
Get-FileHash -Algorithm SHA256 .\Dafeiyu-Toolbox-3.2.1-Windows-x64-*
```

## 第一次批量下载

1. 在 UP 主批量下载页输入公开空间链接或 UID，选好范围后点击“列出视频”。
2. 切换列表或网格，筛选并勾选投稿。只有当前筛选结果中勾选的投稿会入队。
3. 默认下载第 1 P。可改为中文优先、全部分 P 或手动选择。中文优先依据标题判断，多语言视频建议先核对。
4. 确认保存位置和分类归档选项，在下载中心查看进度。去重检查的范围有限，升级后请保留旧文件备份。

封面和投稿详情受网络、平台响应与访问权限影响。转换在本机完成。设置、登录数据和缓存可能保存在本地用户目录，请勿随问题反馈上传。仅处理有权使用的内容。

## 本地工具与快捷操作

| 功能 | 用法 |
| --- | --- |
| 音频提取 | 从本地视频导出 M4A、MP3、WAV 或 FLAC。 |
| NCM 音频处理 | 对有权处理的文件导出音频与封面，保留原文件。 |
| 格式转换 | 转换音频或图片，也可在设置中启用资源管理器的音频提取与 MP4 转换菜单。 |
| BPM 与混音 | 自动识别节拍或手动打点，将 BPM 用于混响、压缩释放和延迟计算。 |

支持托盘常驻、单实例启动、自定义背景和剪贴板链接识别。用 `dafeiyu-toolbox.exe --page=uploader` 可直接打开 UP 主批量下载页。

## 开发与许可

Rust 工作区包括媒体与任务核心 `core/` 和 Tauri 2 桌面端 `src-tauri/`。`ui/` 使用原生 HTML、CSS 和 JavaScript。前端回归测试位于 `tests/ui/`，本地依赖覆盖位于 `tools/overrides/`，自定义安装器源码位于 `packaging/windows/`。

运行 `cargo check --workspace --locked` 检查编译。自行构建后需另备 WebView2 加载库和 `vendor/bin` 下的下载、转码引擎。根配置使用本地的 windows-link 和 getrandom，Windows 资源使用正式的 tauri-winres。特殊 GNU 工具链可参考 `.cargo/config-example.toml` 与 `tools/bin/`。旧安装器保留在 `tools/installer-stage/`，本版使用 `packaging/windows/Setup321.cs`。

提交 PR 或向 main 推送会触发 Windows CI。推送 `v*` 标签会触发现有自动发布流程，生成不含随包引擎的 ZIP。维护手动发布版本时，请先核对发布流程，避免重复发布。

本版沿用 [v3.1.0](https://github.com/qiemo0407-hub/dafeiyu-toolbox/releases/tag/v3.1.0) 的项目历史。项目代码采用 [MIT 许可](LICENSE)，感谢大肥鱼工具箱的贡献者。历史首页插画版权归原作者所有。图标、第三方程序和依赖适用各自的[许可条款](THIRD_PARTY_NOTICES.md)。
