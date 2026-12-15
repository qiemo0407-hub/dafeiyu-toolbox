# 第三方材料与分发核对

本清单记录项目引用的材料与 Windows x64 版所用组件。分发前需核对许可证原文、署名和对应源码要求。

## 随源码保留的依赖

| 依赖 | 许可文件 |
| --- | --- |
| getrandom 0.4.4 | [MIT](tools/overrides/getrandom/LICENSE-MIT) 或 [Apache-2.0](tools/overrides/getrandom/LICENSE-APACHE) |
| windows-link 0.2.1 | [MIT](tools/overrides/windows-link/LICENSE-MIT) 或 [Apache-2.0](tools/overrides/windows-link/LICENSE-APACHE) |

两份本地依赖沿用仓库中的 Windows 适配。其余 Rust 依赖及版本见 `Cargo.lock`。旧版 tauri-winres 占位实现保留在历史工具目录，3.2.1 构建使用注册表中的正式版本。

## Windows x64 组件

- FFmpeg 6.1.1 essentials（gyan.dev）。此构建标明 GPL 第 3 版或更高版本。分发该构建时需落实相应的版权和许可告知、对应源代码及构建材料的提供方式。参见 [FFmpeg 法律说明](https://ffmpeg.org/legal.html)。
- yt-dlp 2026.11.23，Windows 独立版，内含 Python 3.14.10。请核对[对应发行版](https://github.com/yt-dlp/yt-dlp/releases/tag/2026.11.23)的独立版许可及所含依赖声明。
- Microsoft WebView2Loader.dll 1.0.3800.47，x64。加载库与 WebView2 Runtime 分开提供，参见 [WebView2 SDK](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47) 的再分发条款。

## 图片及分发范围

- [项目 MIT 许可](LICENSE) 适用于项目代码。历史首页插画 `ui/assets/hero.jpg` 的权利仍归原作者所有。
- 应用图标来自用户提供的图片。用户提供图片不代表具备对外发布许可。如未确认授权，请在公开源码或发布二进制前换成可分发素材并重建。不要把原始社交平台图片、链接截图作为宣传物料。
- 程序适用于经授权的内容。仓库不包含用户下载的视频、真实账号、登录信息或平台返回的封面。
