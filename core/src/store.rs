//! 设置持久化：%APPDATA%/大肥鱼工具箱/settings.json

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub struct Store {
    file: PathBuf,
    data: Map<String, Value>,
}

/// 用户数据目录（与 Electron 版保持一致）。
pub fn user_data_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("大肥鱼工具箱")
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        let file = dir.join("settings.json");
        let data = fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| match value {
                Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default();
        Store { file, data }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.data.get(key)
    }

    pub fn get_or(&self, key: &str, fallback: Value) -> Value {
        self.data.get(key).cloned().unwrap_or(fallback)
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.data.insert(key.to_string(), value);
        self.save();
    }

    pub fn patch(&mut self, patch: &Value) {
        if let Value::Object(map) = patch {
            for (key, value) in map {
                self.data.insert(key.clone(), value.clone());
            }
            self.save();
        }
    }

    pub fn try_update(&mut self, patch: serde_json::Map<String, Value>) -> std::io::Result<()> {
        let mut next = self.data.clone();
        next.extend(patch);
        self.write_atomic(&next)?;
        self.data = next;
        Ok(())
    }
    fn write_atomic(&self, next: &serde_json::Map<String, Value>) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind, Write};
        let parent = self
            .file
            .parent()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "配置目录无效"))?;
        fs::create_dir_all(parent)?;
        match fs::read(&self.file) {
            Ok(bytes) => {
                let _: serde_json::Map<String, Value> =
                    serde_json::from_slice(&bytes).map_err(|_| {
                        Error::new(ErrorKind::InvalidData, "原设置文件无法解析，已保留原文件")
                    })?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let tmp = parent.join(format!(".settings-{:016x}.tmp", rand::random::<u64>()));
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        let result = (move || {
            serde_json::to_writer_pretty(&mut file, next)?;
            file.flush()?;
            file.sync_all()?;
            drop(file);
            Ok::<(), Error>(())
        })();
        let result = result.and_then(|_| fs::rename(&tmp, &self.file));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
    pub fn save(&self) {
        let _ = self.write_atomic(&self.data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_unknown_keys() {
        let d = std::env::temp_dir().join(format!("fish-save-{}", rand::random::<u64>()));
        let mut store = Store::new(&d);
        store.set("unknown", serde_json::json!(42));
        store
            .try_update(
                serde_json::json!({"theme":"dark","upView":"tiles"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let reloaded = Store::new(&d);
        assert_eq!(reloaded.get("unknown"), Some(&serde_json::json!(42)));
        assert_eq!(reloaded.get("upView"), Some(&serde_json::json!("tiles")));
    }
    #[cfg(windows)]
    #[test]
    fn failed_replace_preserves_original() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = std::env::temp_dir().join(format!("fish-lock-{}", rand::random::<u64>()));
        let mut store = Store::new(&d);
        store.set("theme", serde_json::json!("light"));
        let path = store.file.clone();
        let original = fs::read(&path).unwrap();
        let guard = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let patch = serde_json::json!({"theme":"dark"})
            .as_object()
            .unwrap()
            .clone();
        assert!(store.try_update(patch.clone()).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(store.get("theme"), Some(&serde_json::json!("light")));
        drop(guard);
        store.try_update(patch).unwrap();
        assert_eq!(
            Store::new(&d).get("theme"),
            Some(&serde_json::json!("dark"))
        );
    }
    #[test]
    fn invalid_file_is_not_replaced() {
        let d = std::env::temp_dir().join(format!("fish-invalid-{}", rand::random::<u64>()));
        fs::create_dir_all(&d).unwrap();
        let path = Store::new(&d).file;
        fs::write(&path, b"not-json").unwrap();
        let mut store = Store::new(&d);
        store.set("theme", serde_json::json!("light"));
        assert_eq!(fs::read(path).unwrap(), b"not-json");
    }
    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("dafeiyu-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        {
            let mut store = Store::new(&dir);
            store.set("downloadDir", Value::String("D:/x".into()));
        }
        let store = Store::new(&dir);
        assert_eq!(
            store.get("downloadDir").and_then(|v| v.as_str()),
            Some("D:/x")
        );
        assert!(store.get("missing").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
