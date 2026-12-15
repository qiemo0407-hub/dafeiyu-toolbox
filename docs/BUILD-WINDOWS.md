# Windows x64 构建与打包

## 依赖

Windows 10/11 x64，Rust stable 与 Cargo、Windows SDK 和配套 C++ 构建工具、WebView2 Runtime。建议先用标准 MSVC 工具链；使用 GNU 目标时需要完整的 MinGW 工具（含 `dlltool`、`windres`、`gcc` 和 C 预处理器）。测试前端需要 Node.js 22。首次构建需要获取 Cargo 依赖。不要把开发机专用的绝对路径、临时镜像配置或缓存写进仓库。

## 在仓库根目录运行

```powershell
cargo fmt --all --check
cargo check --workspace --locked
cargo test --locked -p dafeiyu-core -- --test-threads=1
node --test tests/ui/settings-save.test.cjs
node tests/ui/settings-smoke.cjs
cargo build --release --locked -p dafeiyu-toolbox
```

浏览器打开 `tests/ui/uploader-harness.html` 可进行模拟交互测试。完整核心测试涉及临时文件、剪贴板、通知、用户注册表和快捷方式，请使用隔离的 Windows 测试账户，不要对真实用户数据执行测试。手工验收需检查列表和网格在可见时显示封面、分 P 选择、保存失败与重启恢复；测试记录应如实报告未通过项目。

## 制作 3.2.1 发布附件

自定义安装器独立于 Tauri bundle。以下为目录约定，不会自动下载二进制。先核实第三方来源、许可证、必要的 notices 和对应源码提供安排。仅当可以合法分发且与安装器结构相符时使用。

```text
dist/staging/大肥鱼工具箱 3.2.1/
  dafeiyu-toolbox.exe    ← target/release/
  WebView2Loader.dll     ← 与构建匹配的 x64 加载库
  使用说明.txt            ← packaging/windows/
  vendor/bin/ffmpeg.exe
  vendor/bin/yt-dlp.exe
```

将 `dist/staging` 里面整个带版本的文件夹打为 ZIP，归档内部路径必须用 `/`，首层必须是 `大肥鱼工具箱 3.2.1/`，不能有额外包裹目录。Windows 上可用 Python 3 在根目录执行：

```powershell
python -m zipfile -c dist/Portable.zip "dist/staging/大肥鱼工具箱 3.2.1"
python -m zipfile -t dist/Portable.zip
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /target:winexe /platform:x64 /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll /r:Microsoft.CSharp.dll /win32icon:src-tauri/icons/icon.ico /win32manifest:packaging/windows/Setup321.manifest /resource:dist/Portable.zip,fish.zip /out:dist/Setup.exe packaging/windows/Setup321.cs
if ($LASTEXITCODE) { throw '安装器编译失败' }
Get-FileHash dist/Portable.zip,dist/Setup.exe -Algorithm SHA256
```

发布前检查版本、归档内部路径、内嵌数据与签名状态。重建后必须重新生成校验值；本次交接不保证不同环境的构建产物字节级一致。不要在发布分支启用自动推送标签的工作流。
