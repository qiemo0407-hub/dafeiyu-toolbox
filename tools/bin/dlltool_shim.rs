// dlltool 兼容层：本机 GNU 工具链缺 binutils 的 as.exe，rustc 自带的 dlltool 无法生成导入库。
// 这里把 rustc 对 dlltool 的调用翻译成 rust-lld（lld-link 模式）的 /lib /def 用法。
//
// rustc 传参形如：
//   dlltool.exe -d <file.def> -D kernel32.dll -l <out.lib> -m i386:x86-64 -f --64
//               --no-leading-underscore --temp-prefix kernel32.dll
// 注意：rustc 生成的 .def 通常不含 LIBRARY 行，DLL 名靠 -D 传递；
// lld-link /def 需要显式 LIBRARY 行，否则生成 DLL 名为空的导入库，最终 exe 加载即崩。
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut def_path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut dll_name: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-d" | "--input-def" => {
                def_path = args.get(index + 1).cloned();
                index += 2;
            }
            "-l" | "--output-lib" => {
                out_path = args.get(index + 1).cloned();
                index += 2;
            }
            "-D" | "--dll-name" => {
                dll_name = args.get(index + 1).cloned();
                index += 2;
            }
            _ => index += 1,
        }
    }
    let (def_path, out_path) = match (def_path, out_path) {
        (Some(def), Some(out)) => (def, out),
        _ => {
            eprintln!("dlltool-shim: 缺少 -d 或 -l 参数");
            std::process::exit(1);
        }
    };
    let content = match fs::read_to_string(&def_path) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("dlltool-shim: 读取 def 失败（{def_path}）：{e}");
            std::process::exit(1);
        }
    };

    // def 里没有 LIBRARY 行时，用 -D 的 DLL 名补上。
    let has_library = content
        .lines()
        .any(|line| line.trim().to_uppercase().starts_with("LIBRARY"));
    let effective = if has_library {
        content
    } else {
        match &dll_name {
            Some(dll) => format!("LIBRARY {dll}\n{content}"),
            None => content,
        }
    };
    if !has_library && dll_name.is_none() {
        eprintln!("dlltool-shim: def 缺少 LIBRARY 行且未提供 -D，DLL 名未知");
        std::process::exit(1);
    }

    let temp_dir = std::env::temp_dir();
    let temp_def = temp_dir.join(format!(
        "dlltool-shim-{}-{}.def",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    if let Err(e) = fs::write(&temp_def, effective) {
        eprintln!("dlltool-shim: 写临时 def 失败：{e}");
        std::process::exit(1);
    }

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    let lld = exe_dir.join("lld-link.exe");
    let status = Command::new(&lld)
        .arg("/lib")
        .arg("/nologo")
        .arg("/machine:x64")
        .arg(format!("/def:{}", temp_def.display()))
        .arg(format!("/out:{out_path}"))
        .status();
    let _ = fs::remove_file(&temp_def);
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => {
            eprintln!("dlltool-shim: lld-link 退出码 {status}");
            std::process::exit(status.code().unwrap_or(1));
        }
        Err(e) => {
            eprintln!("dlltool-shim: 无法启动 lld-link（{}）：{e}", lld.display());
            std::process::exit(1);
        }
    }
}
