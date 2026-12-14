#![doc = include_str!("../readme.md")]
#![no_std]

// 本地补丁：windows-gnu(x64) 下，工具链自带 mingw 导入库的 DLL 走普通链接，
// 避免 raw-dylib 在 GNU ld 组装大型 .idata 时触发崩溃；其余 DLL 保持 raw-dylib。

/// 定义一个导入函数（工具链有对应 mingw 导入库的 DLL）。
#[cfg(all(windows, target_arch = "x86_64", target_env = "gnu"))]
#[macro_export]
macro_rules! link {
    ("advapi32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "advapi32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("bcrypt" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "bcrypt")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("comctl32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "comctl32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("comdlg32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "comdlg32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("credui" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "credui")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("crypt32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "crypt32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("dbghelp" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "dbghelp")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("gdi32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "gdi32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("imagehlp" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "imagehlp")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("iphlpapi" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "iphlpapi")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("kernel32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "kernel32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("msimg32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "msimg32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("msvcrt" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "msvcrt")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("ntdll" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "ntdll")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("odbc32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "odbc32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("ole32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "ole32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("oleaut32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "oleaut32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("opengl32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "opengl32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("psapi" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "psapi")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("rpcrt4" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "rpcrt4")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("secur32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "secur32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("setupapi" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "setupapi")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("shell32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "shell32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("synchronization" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "synchronization")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("user32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "user32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("userenv" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "userenv")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("uuid" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "uuid")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("winhttp" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "winhttp")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("winmm" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "winmm")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("winspool" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "winspool")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("ws2_32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "ws2_32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ("wsock32" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "wsock32")] extern $abi { $(#[link_name=$link_name])? pub fn $($function)*; }
    );
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    );
}

/// Defines an external function to import.
#[cfg(all(windows, not(all(target_arch = "x86_64", target_env = "gnu"))))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

/// Defines an external function to import.
#[cfg(not(windows))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        extern $abi {
            pub fn $($function)*;
        }
    )
}
