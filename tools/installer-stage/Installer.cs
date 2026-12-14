// 大肥鱼工具箱 3.1.0 单文件安装器（自解压 + 快捷方式 + 启动）
// 编译：csc /target:winexe /out:安装器.exe /resource:payload.zip Installer.cs
// payload.zip 为完整便携包，安装时解压到 %LOCALAPPDATA%\DaFeiYuToolbox
using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Threading;
using System.Windows.Forms;

class Installer : Form
{
    const string DestDir = "DaFeiYuToolbox";
    const string ExeName = "dafeiyu-toolbox.exe";
    readonly ProgressBar bar;
    readonly Label status;
    readonly Button okBtn;
    string dest;
    bool silent;

    [STAThread]
    static void Main(string[] args)
    {
        bool silent = args.Length > 0 && (args[0] == "--silent" || args[0] == "/S");
        if (silent)
        {
            var inst = new Installer();
            inst.silent = true;
            inst.dest = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), DestDir);
            inst.DoInstall();
            return;
        }
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        Application.Run(new Installer());
    }

    Installer()
    {
        Text = "大肥鱼工具箱 3.1.0 安装";
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false; MinimizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new System.Drawing.Size(420, 150);

        var intro = new Label
        {
            Text = "将安装到本机用户目录（无需管理员权限），含 yt-dlp / FFmpeg 引擎。\n"
                 + "会创建桌面与开始菜单快捷方式。",
            Dock = DockStyle.Top, Height = 44, TextAlign = System.Drawing.ContentAlignment.MiddleLeft,
            Padding = new Padding(12, 8, 12, 0),
        };
        status = new Label
        {
            Text = "准备安装…", Dock = DockStyle.Fill,
            TextAlign = System.Drawing.ContentAlignment.MiddleLeft,
            Padding = new Padding(12, 0, 12, 0),
        };
        bar = new ProgressBar { Dock = DockStyle.Bottom, Height = 22, Padding = new Padding(12, 0, 12, 8) };
        okBtn = new Button
        {
            Text = "安装", Dock = DockStyle.Bottom, Height = 38, Enabled = true,
        };
        okBtn.Click += OnInstall;
        Controls.Add(status);
        Controls.Add(bar);
        Controls.Add(okBtn);
        Controls.Add(intro);
    }

    void OnInstall(object s, EventArgs e)
    {
        okBtn.Enabled = false;
        dest = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), DestDir);
        var t = new Thread(DoInstall);
        t.IsBackground = true;
        t.Start();
    }

    void SetStatus(string text) { if (silent) return; try { Invoke((MethodInvoker)delegate { status.Text = text; }); } catch { } }
    void SetProgress(int pct) { if (silent) return; try { Invoke((MethodInvoker)delegate { bar.Value = pct; }); } catch { } }
    void Done(bool ok, string message)
    {
        if (silent)
        {
            try { File.AppendAllText(Path.Combine(Path.GetTempPath(), "dfy_install.log"), message + "\n"); } catch { }
            Environment.Exit(ok ? 0 : 1);
        }
        Invoke((MethodInvoker)delegate
        {
            status.Text = message;
            okBtn.Text = ok ? "启动大肥鱼工具箱" : "退出";
            okBtn.Enabled = true;
            okBtn.Click -= OnInstall;
            okBtn.Click += delegate
            {
                if (ok) Process.Start(Path.Combine(dest, ExeName));
                Close();
            };
        });
    }

    void DoInstall()
    {
        try
        {
            SetStatus("正在读取安装数据…");
            // payload.zip 内嵌为资源
            var asm = Assembly.GetExecutingAssembly();
            var names = asm.GetManifestResourceNames();
            string payload = null;
            foreach (var n in names) if (n.EndsWith("payload.zip")) { payload = n; break; }
            if (payload == null) { Done(false, "安装数据缺失（payload.zip 资源未找到）。"); return; }

            SetStatus("正在解压到 " + dest + " …");
            if (Directory.Exists(dest))
            {
                // 升级安装：清掉旧的主程序与引擎（保留用户数据在 %APPDATA%，不受影响）
                try
                {
                    File.Delete(Path.Combine(dest, ExeName));
                    File.Delete(Path.Combine(dest, "WebView2Loader.dll"));
                    if (Directory.Exists(Path.Combine(dest, "vendor"))) Directory.Delete(Path.Combine(dest, "vendor"), true);
                } catch { }
            }
            Directory.CreateDirectory(dest);

            using (var stream = asm.GetManifestResourceStream(payload))
            using (var zip = new ZipArchive(stream, ZipArchiveMode.Read))
            {
                int total = zip.Entries.Count, i = 0;
                foreach (var entry in zip.Entries)
                {
                    // 去掉 zip 内的顶层目录名（zip 分隔符可能是 / 或 \）
                    var rel = entry.FullName;
                    int slash = rel.IndexOfAny(new[] { '/', '\\' });
                    if (slash >= 0) rel = rel.Substring(slash + 1);
                    if (rel.Length == 0) continue;
                    var target = Path.Combine(dest, rel.Replace('/', '\\'));
                    var dir = Path.GetDirectoryName(target);
                    if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                    if (entry.Name.Length == 0) continue; // 目录项
                    entry.ExtractToFile(target, true);
                    i++;
                    if (i % 3 == 0 || i == total)
                    {
                        SetProgress(i * 100 / total);
                        SetStatus("解压中… " + i + " / " + total);
                    }
                }
            }

            SetStatus("正在创建快捷方式…");
            string scErr = null;
            try
            {
                MakeShortcut(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory));
                MakeShortcut(Environment.GetFolderPath(Environment.SpecialFolder.Programs));
            }
            catch (Exception ex) { scErr = ex.Message; }
            if (scErr != null) { Done(false, "安装完成，但快捷方式创建失败：" + scErr + "\n可手动在 " + dest + " 创建。"); return; }

            Done(true, "安装完成！位置：" + dest);
        }
        catch (Exception ex)
        {
            Done(false, "安装失败：" + ex.Message);
        }
    }

    void MakeShortcut(string dir)
    {
        var lnk = Path.Combine(dir, "大肥鱼工具箱.lnk");
        var target = Path.Combine(dest, ExeName);
        // 本机 COM 处理中文参数会失败（实测 WScript.Shell CreateShortcut 传中文路径即败，
        // IShellLinkW 中间槽位也异常）。方案：全程 ASCII 创建到临时文件，再用
        // File.Move（.NET 原生 Unicode API）改名为中文；.lnk 内容不含自身文件名，改名安全。
        var tmp = Path.Combine(Path.GetTempPath(), "dfy_sc.lnk");
        if (File.Exists(tmp)) File.Delete(tmp);
        Type wsType = Type.GetTypeFromProgID("WScript.Shell");
        object ws = Activator.CreateInstance(wsType);
        object sc = wsType.InvokeMember("CreateShortcut",
            BindingFlags.InvokeMethod, null, ws, new object[] { tmp });
        Type scType = sc.GetType();
        scType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, sc, new object[] { target });
        scType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, sc, new object[] { dest });
        scType.InvokeMember("Description", BindingFlags.SetProperty, null, sc,
            new object[] { "dafeiyu toolbox 3.1.0" });
        scType.InvokeMember("Save", BindingFlags.InvokeMethod, null, sc, null);
        if (File.Exists(lnk)) File.Delete(lnk);
        File.Move(tmp, lnk);
    }
}
