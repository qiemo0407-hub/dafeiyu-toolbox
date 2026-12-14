// rustc 链接器包装器：把 rustc 的 gcc 风格链接参数透传给 rust-lld 的 GNU(PE) 驱动。
// GNU ld 2.44 处理 rustc 内嵌导入库成员时 .idata 组装有 bug（大模块链接崩溃）；
// lld 的 GNU 驱动支持 -m i386pep（mingw PE 目标），参数与 GNU ld 兼容。
//
// v2 新增（2026-12-14，第三批任务期间发现）：
// 1. 参数总长超限时写入临时响应文件再传给 lld（Windows CreateProcess 32767 字符
//    上限，加了 tauri-plugin-single-instance 后主程序链接参数超长报 os error 206）。
// 2. 链接产物是 PE DLL/EXE 时做导入表完整性自检：LLD GNU 驱动在部分依赖布局下
//    会确定性产出损坏的导入描述符（第 4 项起 Name RVA 越界，LoadLibrary 即崩）。
//    检测到损坏时自动改用 self-contained 的 GNU ld 重链（该路径对 DLL 级链接安全）。
use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let debug = env::var("ZIGCC_DEBUG").is_ok();
    // cargo 可能只传一个 @响应文件（rustc 把全部链接参数写进去），
    // 读出来按行拆成真实参数列表（msvc 风格响应文件为 UTF-16LE，否则按 UTF-8）
    let mut args: Vec<String> = Vec::new();
    for arg in &raw_args {
        if let Some(path) = arg.strip_prefix('@') {
            let bytes = fs::read(path).unwrap_or_else(|e| {
                eprintln!("lld-wrap: 读响应文件失败（{path}）：{e}");
                std::process::exit(1);
            });
            let text = if bytes.starts_with(&[0xFF, 0xFE]) {
                let u16s: Vec<u16> = bytes[2..]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&u16s)
            } else {
                String::from_utf8_lossy(&bytes).into_owned()
            };
            for line in text.lines() {
                let t = line.trim();
                if !t.is_empty() {
                    args.push(t.to_string());
                }
            }
        } else {
            args.push(arg.clone());
        }
    }
    let lld = r"C:\Users\Administrator\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\rust-lld.exe";
    // 注意：CRT 与 mingw 系统导入库在 lib\self-contained（bin\self-contained 只有 ld.exe 等工具，没有库）
    let sc_lib = r"C:\Users\Administrator\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\lib\self-contained";
    if debug {
        eprintln!("--- lld-wrap 原始参数 ---");
        for a in &args {
            eprintln!("RAW {}", a);
        }
    }

    // 输出文件（-o 的值）与输出类型（-shared → DLL），供自检与兜底用
    let shared = args.iter().any(|a| a == "-shared");
    let mut out_path: Option<String> = None;
    let mut idx = 0;
    while idx + 1 < args.len() {
        if args[idx] == "-o" {
            out_path = Some(args[idx + 1].clone());
        }
        idx += 1;
    }

    // 翻译成 lld GNU 驱动参数（全部参数，包括 CRT 与 -L）
    let mut lld_args: Vec<String> = Vec::new();
    lld_args.push("-flavor".into());
    lld_args.push("gnu".into());
    lld_args.push("-m".into());
    lld_args.push("i386pep".into());
    // 保证 mingw 导入库可被解析（rustc 的 -L 未必包含 self-contained）
    lld_args.push(format!("-L{sc_lib}"));
    // gcc 驱动原本会自动加 CRT 启动对象，这里按输出类型补上
    let crt = if shared { "dllcrt2.o" } else { "crt2.o" };
    lld_args.push(format!("{sc_lib}\\{crt}"));
    for arg in &args {
        if arg == "-m64" {
            continue;
        }
        if arg == "-fno-use-linker-plugin" || arg == "-nodefaultlibs" {
            continue;
        }
        if let Some(rest) = arg.strip_prefix("-Wl,") {
            for part in rest.split(',') {
                lld_args.push(part.to_string());
            }
            continue;
        }
        lld_args.push(arg.clone());
    }

    if debug {
        eprintln!("--- lld-wrap 参数 ---");
        for a in &lld_args {
            eprintln!("{}", a);
        }
    }

    // Windows CreateProcess 命令行上限 32767 字符：超限改走响应文件。
    // 注意 -flavor gnu -m i386pep 是 rust-lld 顶层多路复用参数，必须留在命令行；
    // 响应文件内容会直接传给 GNU driver，不含这四项。
    let approx_len = lld_args
        .iter()
        .map(|a| a.len() + 3)
        .fold(0usize, |acc, n| acc.saturating_add(n));
    let mut cmd = Command::new(lld);
    cmd.arg("-flavor").arg("gnu").arg("-m").arg("i386pep");
    if approx_len > 28000 {
        if let Some(rsp) = write_rsp_file(lld_args[4..].to_vec()) {
            if debug {
                eprintln!(
                    "lld-wrap: 参数超长（约 {approx_len} 字符），改用响应文件 {}",
                    rsp.display()
                );
            }
            cmd.arg(format!("@{}", rsp.display()));
        } else {
            for a in &lld_args[4..] {
                cmd.arg(a);
            }
        }
    } else {
        for a in &lld_args[4..] {
            cmd.arg(a);
        }
    }

    run_and_validate(cmd, &out_path, shared, &args, sc_lib, debug);
}

/// 执行链接；产物是 PE 时自检导入表，损坏则用 GNU ld 兜底重链。
fn run_and_validate(mut cmd: Command, out_path: &Option<String>, shared: bool, raw_args: &[String], sc_lib: &str, debug: bool) {
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("lld-wrap: 无法启动 rust-lld：{e}");
            std::process::exit(1);
        }
    };
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    let Some(out) = out_path else { return };
    let path = PathBuf::from(&out);
    if !path.is_file() {
        return;
    }
    // 只有 PE（DLL/EXE）需要校验；.a/rlib 跳过
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(_) => return,
    };
    if bytes.len() < 0x100 || &bytes[0..2] != b"MZ" {
        return;
    }
    if import_table_ok(&bytes) {
        return;
    }
    // 损坏：GNU ld 兜底重链（用原始 gcc 风格参数；GNU ld 原生接受）
    eprintln!(
        "lld-wrap: lld 产物的导入表损坏（{}），改用 GNU ld 重链",
        path.display()
    );
    let mut fallback = Command::new(
        r"C:\Users\Administrator\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained\ld.exe",
    );
    fallback.arg("-m").arg("i386pep");
    // GNU ld 也需要能搜到 mingw 系统库（rustc 的 -L 只含 dependency 路径）
    fallback.arg(format!("-L{sc_lib}"));
    // CRT 启动对象（gcc 驱动原本会自动加；ld 直调时必须手动补，否则 DLL 能加载但初始化异常）
    let crt = if shared { "dllcrt2.o" } else { "crt2.o" };
    fallback.arg(format!("{sc_lib}\\{crt}"));
    // rustc 传给「gcc 驱动」的参数里有 gcc 专属项与 -Wl 包装，需翻译成 ld 原生参数
    for arg in raw_args {
        match arg.as_str() {
            "-m64" | "-fno-use-linker-plugin" | "-nodefaultlibs" | "-shared" => continue,
            _ => {}
        }
        if let Some(rest) = arg.strip_prefix("-Wl,") {
            for part in rest.split(',') {
                fallback.arg(part);
            }
            continue;
        }
        fallback.arg(arg);
    }
    if shared {
        fallback.arg("-shared");
    }
    let status = match fallback.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("lld-wrap: GNU ld 兜底失败（无法启动）：{e}");
            std::process::exit(1);
        }
    };
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    // 复检
    if let Ok(bytes) = fs::read(&path) {
        if !import_table_ok(&bytes) {
            eprintln!("lld-wrap: GNU ld 兜底后导入表仍损坏：{}", path.display());
            std::process::exit(1);
        }
    }
    if debug {
        eprintln!("lld-wrap: GNU ld 兜底成功 {}", path.display());
    }
}

/// 把参数逐行写入临时响应文件（路径短、单行单参数，lld GNU 驱动按行解析）。
fn write_rsp_file(args: Vec<String>) -> Option<PathBuf> {
    let mut path = env::temp_dir();
    path.push(format!("lldwrap-{}.rsp", std::process::id()));
    let mut file = match fs::File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("lld-wrap: 无法写响应文件（{e}）");
            return None;
        }
    };
    for a in args {
        if writeln!(file, "{}", a).is_err() {
            return None;
        }
    }
    Some(path)
}

/// PE 导入表自检：走一遍导入描述符数组，验证每个 Name RVA 都落在节范围内。
/// 对应 LLD GNU 驱动的已知损坏模式（第 4 个描述符起 Name RVA 为 0xXXXX0000 越界值）。
fn import_table_ok(bytes: &[u8]) -> bool {
    // DOS header -> PE offset
    let pe_off = match read_u32(bytes, 0x3C) {
        Some(v) => v as usize,
        None => return true, // 解析不了就放行（不是标准 PE）
    };
    if pe_off + 24 > bytes.len() || &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
        return true;
    }
    let coff = pe_off + 4;
    let num_sections = match read_u16(bytes, coff + 2) {
        Some(v) => v as usize,
        None => return true,
    };
    let size_opt = match read_u16(bytes, coff + 16) {
        Some(v) => v as usize,
        None => return true,
    };
    let opt = coff + 20;
    let magic = match read_u16(bytes, opt) {
        Some(v) => v,
        None => return true,
    };
    // PE32+ (0x20B) 数据目录在 opt+112；PE32 (0x10B) 在 opt+96
    let dd = if magic == 0x20B { opt + 112 } else if magic == 0x10B { opt + 96 } else { return true };
    let imp_rva = match read_u32(bytes, dd + 8) {
        Some(v) => v,
        None => return true, // 无导入表
    };
    let imp_size = read_u32(bytes, dd + 12).unwrap_or(0);
    if imp_rva == 0 || imp_size == 0 {
        return true;
    }
    // 节表
    let sec_off = opt + size_opt;
    let mut sections: Vec<(u32, u32, u32, u32)> = Vec::new(); // (VA, VSZ, RSZ, RAW)
    for i in 0..num_sections {
        let s = sec_off + i * 40;
        if s + 40 > bytes.len() {
            return true;
        }
        let vsz = read_u32(bytes, s + 8).unwrap_or(0);
        let va = read_u32(bytes, s + 12).unwrap_or(0);
        let rsz = read_u32(bytes, s + 16).unwrap_or(0);
        let raw = read_u32(bytes, s + 20).unwrap_or(0);
        sections.push((va, vsz, rsz, raw));
    }
    let rva_to_off = |rva: u32| -> Option<usize> {
        for &(va, vsz, rsz, raw) in &sections {
            let span = vsz.max(rsz);
            if span > 0 && rva >= va && rva < va.saturating_add(span) {
                return Some((raw as usize) + (rva - va) as usize);
            }
        }
        None
    };
    // 遍历导入描述符（每个 20 字节，全零结尾）
    let mut off = match rva_to_off(imp_rva) {
        Some(o) => o,
        None => return false, // 导入目录本身指向无效位置
    };
    let mut count = 0usize;
    loop {
        if off + 20 > bytes.len() {
            return false; // 描述符数组越界（无终止符）
        }
        let oft = read_u32(bytes, off).unwrap_or(0);
        let name_rva = read_u32(bytes, off + 12).unwrap_or(0);
        let ft = read_u32(bytes, off + 16).unwrap_or(0);
        if oft == 0 && name_rva == 0 && ft == 0 {
            return true; // 正常终止
        }
        // Name 必须解析到文件内，且指向 ASCII 字符串
        let name_off = match rva_to_off(name_rva) {
            Some(o) => o,
            None => return false, // Name RVA 越界（正是损坏模式）
        };
        if name_off >= bytes.len() {
            return false;
        }
        // 名称应是可读 ASCII（至少 1 个字符 + 终止 0，长度 < 64）
        let mut end = name_off;
        while end < bytes.len() && bytes[end] != 0 {
            end += 1;
        }
        if end == name_off || end - name_off > 64 {
            return false;
        }
        off += 20;
        count += 1;
        if count > 1000 {
            return false; // 无终止符（异常）
        }
    }
}

fn read_u16(bytes: &[u8], off: usize) -> Option<u16> {
    if off + 2 <= bytes.len() {
        Some(u16::from_le_bytes([bytes[off], bytes[off + 1]]))
    } else {
        None
    }
}

fn read_u32(bytes: &[u8], off: usize) -> Option<u32> {
    if off + 4 <= bytes.len() {
        Some(u32::from_le_bytes([
            bytes[off],
            bytes[off + 1],
            bytes[off + 2],
            bytes[off + 3],
        ]))
    } else {
        None
    }
}
