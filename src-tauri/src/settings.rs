use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 語音辨識用 "cloud"（Gemini）、"local"（Breeze）或 "tiny"（TinyASR）
    pub engine: String,
    pub hotkey: String,
    /// 修正選字鍵；"none" 代表不使用
    pub fixkey: String,
    /// 口述修改鍵；"none" 代表不使用
    pub editkey: String,
    pub model: String,
    pub vocabulary: Vec<String>,
    /// 使用者給 AI 的額外要求，附加在內建規則後面
    pub instructions: String,
    pub autostart: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            engine: "cloud".into(),
            hotkey: "RAlt".into(),
            fixkey: "RCtrl".into(),
            editkey: "F9".into(),
            model: "gemini-3.5-flash-lite".into(),
            vocabulary: vec![],
            instructions: String::new(),
            autostart: false,
        }
    }
}

impl Settings {
    /// 錄音會不會離開電腦
    pub fn is_cloud(&self) -> bool {
        !matches!(self.engine.as_str(), "local" | "tiny")
    }

    pub fn load(path: &Path) -> Self {
        let mut s: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        s.separate_keys();
        s
    }

    /// 新版多出來的按鍵，預設值可能和使用者原本選的相同。保留原本的，新的換成還沒用到的鍵。
    fn separate_keys(&mut self) {
        let free = |used: &[&str], choices: &[&str]| {
            choices.iter().find(|k| !used.contains(k)).unwrap_or(&"none").to_string()
        };
        if self.fixkey == self.hotkey {
            self.fixkey = free(&[&self.hotkey], &["RCtrl", "F8", "F9"]);
        }
        if self.editkey != "none" && (self.editkey == self.hotkey || self.editkey == self.fixkey) {
            self.editkey = free(&[&self.hotkey, &self.fixkey], &["F9", "F8"]);
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut distinct = self.clone();
        distinct.separate_keys();
        if distinct.fixkey != self.fixkey || distinct.editkey != self.editkey {
            return Err("三個按鍵不能相同".into());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| format!("設定無法存檔：{e}"))
    }
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new("TadIME", "gemini-api-key").map_err(|e| e.to_string())
}

pub fn api_key() -> Option<String> {
    entry().ok()?.get_password().ok().filter(|k| !k.is_empty())
}

pub fn store_api_key(key: &str) -> Result<(), String> {
    entry()?.set_password(key).map_err(|e| format!("金鑰無法儲存：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_keep_their_keys() {
        let load = |json: &str| {
            let mut s: Settings = serde_json::from_str(json).unwrap();
            s.separate_keys();
            (s.hotkey, s.fixkey, s.editkey)
        };
        let keys = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(load("{}"), keys("RAlt", "RCtrl", "F9"));
        assert_eq!(load(r#"{"hotkey":"F9"}"#), keys("F9", "RCtrl", "F8"));
        assert_eq!(load(r#"{"hotkey":"F8","fixkey":"F9"}"#), keys("F8", "F9", "none"));
        assert_eq!(load(r#"{"hotkey":"RCtrl"}"#), keys("RCtrl", "F8", "F9"));
        assert_eq!(load(r#"{"fixkey":"none","editkey":"none"}"#), keys("RAlt", "none", "none"));
    }
}
