//! 本地覆盖版 tauri-winres：接口与原 0.3.7 完全一致，但资源编译为 no-op。
//!
//! 原因：本机 rustup GNU 工具链不带 windres.exe（embed-resource 在 gnu 目标下
//! 硬编码只找 windres），机器上也没有其他 windres 可用。跳过后 exe 不嵌入
//! 图标/版本信息/应用 manifest，仅影响资源管理器内图标与 DPI 声明等外观项，
//! 不影响程序运行。拿到 windres 后删除本覆盖即可恢复原实现。
//!
//! 接口签名逐个对照原 crate（tauri-winres 0.3.7 src/lib.rs）抄写，
//! 以保证 tauri-build 2.8.1 的调用点无需改动。
use std::io;

/// 版本信息字段（与原 crate 一致）
#[derive(PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum VersionInfo {
    FILEVERSION,
    PRODUCTVERSION,
    FILEOS,
    FILETYPE,
    FILESUBTYPE,
    FILEFLAGSMASK,
    FILEFLAGS,
}

/// Windows 资源设置收集器（no-op 实现）
pub struct WindowsResource;

impl Default for WindowsResource {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsResource {
    pub fn new() -> Self {
        WindowsResource
    }

    pub fn set<'a>(&mut self, _name: &'a str, _value: &'a str) -> &mut Self {
        self
    }

    pub fn set_language(&mut self, _language: u16) -> &mut Self {
        self
    }

    pub fn set_icon(&mut self, _path: &str) -> &mut Self {
        self
    }

    pub fn set_icon_with_id<'a>(&mut self, _path: &'a str, _name_id: &'a str) -> &mut Self {
        self
    }

    pub fn set_version_info(&mut self, _field: VersionInfo, _value: u64) -> &mut Self {
        self
    }

    pub fn set_manifest(&mut self, _manifest: &str) -> &mut Self {
        self
    }

    pub fn set_manifest_file(&mut self, _file: &str) -> &mut Self {
        self
    }

    pub fn set_resource_file(&mut self, _path: &str) -> &mut Self {
        self
    }

    pub fn append_rc_content(&mut self, _content: &str) -> &mut Self {
        self
    }

    pub fn compile(&self) -> io::Result<()> {
        Ok(())
    }

    pub fn compile_for(&self, _binaries: &[&str]) -> io::Result<()> {
        Ok(())
    }

    pub fn compile_for_everything(&self) -> io::Result<()> {
        Ok(())
    }
}
