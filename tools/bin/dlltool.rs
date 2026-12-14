// dlltool 兼容层 v3：rustc 调 dlltool.exe 生成 raw-dylib 导入库。
// 本机 GNU 工具链缺 as.exe，v1 用 lld-link /def 生成的是 LLVM 短格式导入库，
// 大规模链接时 GNU ld 2.44 组装 .idata 会算错 __imp_ 符号值导致 CRT 初始化崩溃。
// v3 直接透传给真 GNU dlltool（长格式输出，ld 原生兼容），只把 --as 指向
// as-wrap.exe（内部用 zig cc 汇编），解决 as.exe 缺失问题。
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    let real = exe_dir.join("real-dlltool.exe");
    let as_wrap = exe_dir.join("as-wrap.exe");

    let mut cmd = Command::new(&real);
    cmd.arg("--as").arg(&as_wrap);
    for arg in &args {
        // 若 rustc 传了 --as，强制覆盖为我们自己的汇编器包装器
        if arg == "--as" {
            cmd.arg("--as").arg(&as_wrap);
        } else {
            cmd.arg(arg);
        }
    }
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("dlltool-shim: 无法启动 real-dlltool（{}）：{e}", real.display());
            std::process::exit(1);
        }
    };
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
}
