# 构建后处理：把应用 manifest 嵌进 exe 的 PE 资源段（RT_MANIFEST, ID 1）。
#
# 背景：本机 rustup GNU 工具链没有 windres.exe，tauri-winres 被
# overrides/tauri-winres 覆盖成 no-op（见根 Cargo.toml [patch.crates-io]），
# 所以 build 出的 exe 不含 manifest。没有 manifest 时 Windows 加载器使用
# comctl32 v5，而 tauri 静态导入 TaskDialogIndirect（仅 v6 存在），
# 启动即报 0xC0000139 STATUS_ENTRYPOINT_NOT_FOUND。
#
# 这里用 Windows 官方 API（BeginUpdateResourceW/UpdateResourceW/EndUpdateResourceW）
# 嵌入，资源格式由操作系统保证，不是手写 PE。
#
# 用法：  powershell -NoProfile -ExecutionPolicy Bypass -File embed_manifest.ps1 [exe路径]
# 默认：  C:\dafeiyu-test2\rust\target-main\debug\dafeiyu-toolbox.exe
param(
  [string]$Exe = 'C:\dafeiyu-test2\rust\target-main\debug\dafeiyu-toolbox.exe'
)
$ErrorActionPreference = 'Stop'

$manifestPath = Join-Path $PSScriptRoot 'app-manifest.xml'
if (-not (Test-Path $manifestPath)) {
  # 兼容从临时目录运行的旧场景
  $fallback = 'C:\dafeiyu-test2\rust\target-main\debug\dafeiyu-toolbox.exe.manifest'
  if (Test-Path $fallback) { $manifestPath = $fallback } else { throw "找不到 manifest 文件" }
}
if (-not (Test-Path $Exe)) { throw "找不到 exe：$Exe" }

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class ResUpdater {
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  public static extern IntPtr BeginUpdateResourceW(string fileName, bool deleteExisting);
  [DllImport("kernel32.dll", SetLastError = true)]
  public static extern bool UpdateResourceW(IntPtr handle, IntPtr type, IntPtr name, ushort lang, byte[] data, uint size);
  [DllImport("kernel32.dll", SetLastError = true)]
  public static extern bool EndUpdateResourceW(IntPtr handle, bool discard);
}
"@

$data = [System.IO.File]::ReadAllBytes($manifestPath)
$handle = [ResUpdater]::BeginUpdateResourceW($Exe, $false)
if ($handle -eq [IntPtr]::Zero) { throw ("BeginUpdateResource 失败: 0x{0:X8}" -f [System.Runtime.InteropServices.Marshal]::GetLastWin32Error()) }
$RT_MANIFEST = [IntPtr]24
$name = [IntPtr]1
$lang = [UInt16]0  # LANG_NEUTRAL
$ok = [ResUpdater]::UpdateResourceW($handle, $RT_MANIFEST, $name, $lang, $data, [UInt32]$data.Length)
if (-not $ok) { [void][ResUpdater]::EndUpdateResourceW($handle, $true); throw ("UpdateResource 失败: 0x{0:X8}" -f [System.Runtime.InteropServices.Marshal]::GetLastWin32Error()) }
$ok = [ResUpdater]::EndUpdateResourceW($handle, $false)
if (-not $ok) { throw ("EndUpdateResource 失败: 0x{0:X8}" -f [System.Runtime.InteropServices.Marshal]::GetLastWin32Error()) }
Write-Output ("manifest 已嵌入 {0}（{1} 字节）" -f $Exe, $data.Length)
