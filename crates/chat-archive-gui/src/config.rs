//! The app's own settings in `~/.config/chat-archive/config.json`:
//! `{"archive": "<path>", "desktop": {…}}`. Writes re-read the file, change
//! only their keys and replace it atomically, so other tools' keys survive.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub const ARCHIVE_ENV: &str = "CHAT_ARCHIVE";
const ARCHIVE_KEY: &str = "archive";

pub struct Settings {
    file: PathBuf,
}

impl Settings {
    pub fn discover() -> Self {
        let home = dirs::home_dir().unwrap_or_else(std::env::temp_dir);
        Self::at(home.join(".config/chat-archive/config.json"))
    }

    pub fn at(file: PathBuf) -> Self {
        Self { file }
    }

    /// The configured Archive folder, else `$CHAT_ARCHIVE`.
    pub fn archive(&self) -> Option<PathBuf> {
        self.read()
            .get(ARCHIVE_KEY)
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os(ARCHIVE_ENV)
                    .filter(|path| !path.is_empty())
                    .map(PathBuf::from)
            })
    }

    pub fn set_archive(&self, path: &Path) -> io::Result<()> {
        let path = path.display().to_string();
        self.update(|values| {
            values.insert(ARCHIVE_KEY.into(), Value::String(path));
        })
    }

    pub fn section(&self, name: &str) -> Map<String, Value> {
        match self.read().remove(name) {
            Some(Value::Object(values)) => values,
            _ => Map::new(),
        }
    }

    pub fn update_section(
        &self,
        name: &str,
        change: impl FnOnce(&mut Map<String, Value>),
    ) -> io::Result<()> {
        self.update(|values| {
            let mut section = match values.remove(name) {
                Some(Value::Object(section)) => section,
                _ => Map::new(),
            };
            change(&mut section);
            values.insert(name.into(), Value::Object(section));
        })
    }

    fn read(&self) -> Map<String, Value> {
        fs::read_to_string(&self.file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn update(&self, change: impl FnOnce(&mut Map<String, Value>)) -> io::Result<()> {
        let mut values = self.read();
        change(&mut values);
        let parent = self.file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut bytes = serde_json::to_vec_pretty(&values).map_err(io::Error::other)?;
        bytes.push(b'\n');
        let temp = parent.join(".config.json.partial");
        fs::write(&temp, bytes)?;
        fs::rename(&temp, &self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sections_merge_and_keep_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        fs::write(&file, json!({"other": 1}).to_string()).unwrap();
        let settings = Settings::at(file.clone());

        settings
            .update_section("desktop", |s| {
                s.insert("theme".into(), json!("dark"));
            })
            .unwrap();
        settings
            .set_archive(Path::new("/tmp/Chat Archive"))
            .unwrap();

        let stored: Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(stored["other"], json!(1), "other keys survive");
        assert_eq!(stored["desktop"]["theme"], json!("dark"));
        assert_eq!(settings.archive(), Some(PathBuf::from("/tmp/Chat Archive")));
    }
}
