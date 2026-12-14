// as.exe 兼容包装器：GNU dlltool 会调用 as 汇编它生成的临时 .s 文件，
// 本机没有 as.exe，这里把 as 的调用翻译成 zig cc（clang 前端，可汇编 GNU as 语法）。
// 典型调用形如： as --64 -o C:\...\xxx.o C:\...\xxx.s
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out: Option<String> = None;
    let mut input: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "-o" {
            out = args.get(index + 1).cloned();
            index += 2;
            continue;
        }
        // 只丢弃 as 特有的架构旗标，其余以 - 开头的按需忽略，非旗标视为输入文件
        if arg == "--64" || arg == "-64" {
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            index += 1;
            continue;
        }
        if input.is_none() {
            input = Some(arg.clone());
        }
        index += 1;
    }
    let (out, input) = match (out, input) {
        (Some(o), Some(i)) => (o, i),
        _ => {
            eprintln!("as-wrap: 缺少 -o 或输入 .s 参数：{:?}", args);
            std::process::exit(1);
        }
    };
    let zig = r"C:\dafeiyu-test2\rust\zig\zig.exe";
    let status = Command::new(zig)
        .arg("cc")
        .arg("-target")
        .arg("x86_64-windows-gnu")
        .arg("-c")
        .arg("-o")
        .arg(&out)
        .arg(&input)
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!("as-wrap: zig cc 退出码 {}", s);
            std::process::exit(s.code().unwrap_or(1));
        }
        Err(e) => {
            eprintln!("as-wrap: 无法启动 zig（{zig}）：{e}");
            std::process::exit(1);
        }
    }
}
