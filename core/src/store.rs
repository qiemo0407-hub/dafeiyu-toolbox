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

    pub fn save(&self) {
        if let Some(dir) = self.file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(self.data.clone())) {
            let _ = fs::write(&self.file, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
