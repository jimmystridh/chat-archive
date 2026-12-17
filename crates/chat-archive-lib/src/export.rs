//! Reads an Export from whatever the user has: a folder of zips, one zip,
//! loose JSON files, or a folder of one-conversation files with images.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::{Error, IoContext, Result, json_error};
use crate::files::{FileIndex, Location};
use crate::meta::Source;

/// A file the Export arrived as, and where it goes under the Export's folder in the Archive.
#[derive(Debug, Clone)]
pub struct Original {
    pub path: PathBuf,
    pub relative: PathBuf,
}

#[derive(Debug, Default)]
pub struct Export {
    pub conversations: Vec<Value>,
    pub design_chats: Vec<Value>,
    pub projects: Vec<Value>,
    pub memories: Vec<Value>,
    /// The data files the Export arrived as, to be kept unchanged in the Archive.
    pub originals: Vec<Original>,
    /// Images and other attachments, by asset id.
    pub files: FileIndex,
    /// When the Source made the Export, if a manifest or the file's name says so.
    pub created_at: Option<DateTime<Utc>>,
    /// Files given loose rather than in a zip that are not data files.
    pub loose: Vec<Original>,
    /// The entries of Gemini "My Activity" pages.
    gemini_entries: Vec<String>,
    /// The original names of attachments newer ChatGPT exports store as `<asset id>.dat`.
    stored_asset_names: BTreeMap<String, String>,
}

impl Export {
    pub fn read(paths: &[PathBuf]) -> Result<Export> {
        let mut export = Export::default();
        for (path, relative) in input_files(paths)? {
            export.read_file(&path, relative)?;
        }
        export.files.name_stored_assets(&export.stored_asset_names);
        let gemini_entries = std::mem::take(&mut export.gemini_entries);
        export
            .conversations
            .extend(crate::gemini::conversations(&gemini_entries));
        Ok(export)
    }

    pub fn source(&self) -> Result<Source> {
        let looks_like = |value: &Value| {
            if value.get("chat_messages").is_some() {
                Some(Source::Claude)
            } else if value.get("mapping").is_some() {
                Some(Source::ChatGpt)
            } else if crate::gemini::looks_like(value) {
                Some(Source::Gemini)
            } else {
                None
            }
        };
        let sources: BTreeSet<Source> = self.conversations.iter().filter_map(looks_like).collect();
        match sources.len() {
            0 if self.has_claude_extras() => Ok(Source::Claude),
            0 => Err(Error::Invalid(
                "found no conversations in the given files".into(),
            )),
            1 => Ok(*sources.first().expect("one source")),
            _ => Err(Error::Invalid(
                "the given files mix exports from different Sources; import them separately".into(),
            )),
        }
    }

    fn has_claude_extras(&self) -> bool {
        !(self.projects.is_empty() && self.memories.is_empty() && self.design_chats.is_empty())
    }

    fn read_file(&mut self, path: &Path, relative: PathBuf) -> Result<()> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let original = Original {
            path: path.to_path_buf(),
            relative,
        };
        match extension.as_deref() {
            Some("zip") => {
                self.originals.push(original);
                if let Some(at) = crate::gemini::takeout_time(name) {
                    self.created_at = self.created_at.max(Some(at));
                }
                self.read_zip(path)
            }
            Some("json") if name.starts_with("manifest") => {
                self.originals.push(original);
                let manifest: Value = crate::fsutil::read_json(path)?;
                self.created_at = manifest
                    .get("created_at")
                    .and_then(Value::as_str)
                    .and_then(parse_time);
                Ok(())
            }
            Some("json") => {
                self.originals.push(original);
                let bytes = fs::read(path).at(path)?;
                self.add_entry(&path.to_string_lossy(), &bytes)
            }
            Some("html") if may_be_activity_page(&path.to_string_lossy()) => {
                let page = fs::read_to_string(path).at(path)?;
                if crate::gemini::is_activity_page(&page) {
                    self.originals.push(original);
                    self.gemini_entries
                        .extend(crate::gemini::page_entries(&page));
                } else {
                    self.add_loose(original);
                }
                Ok(())
            }
            _ => {
                self.add_loose(original);
                Ok(())
            }
        }
    }

    fn add_loose(&mut self, file: Original) {
        self.files.offer(
            &file.path.to_string_lossy(),
            Location::Disk(file.path.clone()),
        );
        self.loose.push(file);
    }

    fn read_zip(&mut self, path: &Path) -> Result<()> {
        let file = fs::File::open(path).at(path)?;
        let zip_error = |source| Error::Zip {
            path: path.to_path_buf(),
            source,
        };
        let mut zip = zip::ZipArchive::new(file).map_err(zip_error)?;
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).map_err(zip_error)?;
            if !entry.is_file() {
                continue;
            }
            let name = entry.name().to_string();
            if name.to_ascii_lowercase().ends_with(".html") && may_be_activity_page(&name) {
                let mut page = String::new();
                entry.read_to_string(&mut page).at(path)?;
                if crate::gemini::is_activity_page(&page) {
                    self.gemini_entries
                        .extend(crate::gemini::page_entries(&page));
                    continue;
                }
            }
            if !name.to_ascii_lowercase().ends_with(".json") {
                self.files.offer(
                    &name,
                    Location::Zip {
                        zip: path.to_path_buf(),
                        entry: name.clone(),
                    },
                );
                continue;
            }
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut bytes).at(path)?;
            self.add_entry(&format!("{}!{name}", path.display()), &bytes)?;
        }
        Ok(())
    }

    fn add_entry(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        let normalized = name.replace('\\', "/");
        let mut parts = normalized.rsplit(['/', '!']);
        let file = parts.next().unwrap_or_default();
        let parent = parts.next().unwrap_or_default();
        if !file.ends_with(".json") {
            return Ok(());
        }
        let parse = || -> Result<Value> { serde_json::from_slice(bytes).map_err(json_error(name)) };
        match (parent, file) {
            (_, "conversations.json") => self.conversations.extend(as_list(parse()?)),
            (_, shard) if is_conversations_shard(shard) => {
                self.conversations.extend(as_list(parse()?))
            }
            (_, "conversation_asset_file_names.json") => {
                self.stored_asset_names =
                    serde_json::from_value(parse()?).map_err(json_error(name))?
            }
            (_, "projects.json") => self.projects.extend(as_list(parse()?)),
            (_, "memories.json") => self.memories.extend(as_list(parse()?)),
            ("projects", _) => self.projects.push(parse()?),
            ("design_chats", _) => self.design_chats.push(parse()?),
            ("memories", _) => self.memories.push(parse()?),
            _ => {
                // One conversation per file, as browser extensions save them.
                if let Ok(value) = serde_json::from_slice::<Value>(bytes)
                    && value.get("mapping").is_some()
                {
                    self.conversations.push(value);
                }
            }
        }
        Ok(())
    }
}

/// Takeout keeps Gemini's activity in `My Activity/Gemini Apps/My Activity.html`,
/// with the folder's name translated into the account's language.
fn may_be_activity_page(path: &str) -> bool {
    let mut parts = path.rsplit(['/', '\\', '!']);
    let file = parts.next().unwrap_or_default().to_lowercase();
    let folder = parts.next().unwrap_or_default().to_lowercase();
    folder.starts_with("gemini") || file.contains("activity")
}

/// `conversations-000.json`, `conversations-001.json`, …: how newer ChatGPT exports split their conversations.
fn is_conversations_shard(file: &str) -> bool {
    file.strip_prefix("conversations-")
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

fn as_list(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        Value::Null => Vec::new(),
        other => vec![other],
    }
}

pub fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Every input file with its path relative to what the user named: a named
/// folder keeps its own name, so its layout survives in the Archive.
fn input_files(paths: &[PathBuf]) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut files = BTreeMap::new();
    for path in paths {
        if path.is_dir() {
            let base = fs::canonicalize(path).at(path)?;
            let name = PathBuf::from(base.file_name().unwrap_or_default());
            collect_dir(&base, &name, &mut files)?;
        } else if path.is_file() {
            let absolute = fs::canonicalize(path).at(path)?;
            let name = PathBuf::from(absolute.file_name().unwrap_or_default());
            files.entry(absolute).or_insert(name);
        } else {
            return Err(Error::Invalid(format!("{} does not exist", path.display())));
        }
    }
    Ok(files.into_iter().collect())
}

fn collect_dir(dir: &Path, relative: &Path, files: &mut BTreeMap<PathBuf, PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).at(dir)? {
        let path = entry.at(dir)?.path();
        let name = path.file_name().unwrap_or_default().to_owned();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let child = relative.join(&name);
        if path.is_dir() {
            collect_dir(&path, &child, files)?;
        } else {
            files.entry(path).or_insert(child);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn write_zip(path: &Path, entries: &[(&str, Value)]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, value) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(value.to_string().as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn reads_a_split_claude_export_with_manifest() {
        let dir = tempfile::tempdir().unwrap();
        write_zip(
            &dir.path().join("conversations-000.zip"),
            &[(
                "conversations.json",
                json!([{"uuid": "a", "chat_messages": []}]),
            )],
        );
        write_zip(
            &dir.path().join("conversations-001.zip"),
            &[(
                "conversations.json",
                json!([{"uuid": "b", "chat_messages": []}]),
            )],
        );
        write_zip(
            &dir.path().join("projects-000.zip"),
            &[("projects/p1.json", json!({"uuid": "p1"}))],
        );
        fs::write(
            dir.path().join("manifest.json"),
            json!({"created_at": "2026-12-10T21:28:43.382337+00:00"}).to_string(),
        )
        .unwrap();

        let export = Export::read(&[dir.path().to_path_buf()]).unwrap();

        assert_eq!(export.conversations.len(), 2);
        assert_eq!(export.projects.len(), 1);
        assert_eq!(export.originals.len(), 4, "every file is kept");
        assert_eq!(export.source().unwrap(), Source::Claude);
        assert_eq!(
            export.created_at.unwrap().date_naive().to_string(),
            "2026-12-10"
        );
    }

    #[test]
    fn recognises_a_chatgpt_export() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("conversations.json");
        fs::write(&file, json!([{"id": "x", "mapping": {}}]).to_string()).unwrap();

        let export = Export::read(&[file]).unwrap();

        assert_eq!(export.source().unwrap(), Source::ChatGpt);
    }

    #[test]
    fn reads_a_newer_chatgpt_export_with_split_conversations_and_dat_files() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("export.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
        let mut add = |name: &str, bytes: &[u8]| {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        };
        add("file-Named0000000000001.dat", b"\xFF\xD8\xFFjpeg");
        add("file_0000000000000000unnamed.dat", b"\x89PNG\r\n\x1a\n....");
        add("file_0000000000000000unknown.dat", b"????????????????");
        add(
            "conversations-000.json",
            json!([{"id": "a", "mapping": {}}]).to_string().as_bytes(),
        );
        add(
            "conversations-001.json",
            json!([{"id": "b", "mapping": {}}, {"id": "c", "mapping": {}}])
                .to_string()
                .as_bytes(),
        );
        add(
            "conversation_asset_file_names.json",
            json!({"file-Named0000000000001.dat": "Screenshot 2025-03-26.jpeg"})
                .to_string()
                .as_bytes(),
        );
        zip.finish().unwrap();

        let export = Export::read(&[zip_path]).unwrap();

        assert_eq!(export.conversations.len(), 3, "every shard is read");
        assert_eq!(export.source().unwrap(), Source::ChatGpt);
        let ids = [
            "file-Named0000000000001".to_string(),
            "file_0000000000000000unnamed".to_string(),
            "file_0000000000000000unknown".to_string(),
        ];
        let planned = export.files.planned(&ids);
        assert_eq!(
            planned[&ids[0]],
            "files/file-Named0000000000001/Screenshot 2025-03-26.jpeg"
        );
        assert_eq!(
            planned[&ids[1]], "files/file_0000000000000000unnamed/file_0000000000000000unnamed.png",
            "an unnamed image gets the extension its bytes show"
        );
        assert_eq!(
            planned[&ids[2]],
            "files/file_0000000000000000unknown/file_0000000000000000unknown.dat"
        );
    }

    #[test]
    fn only_numbered_conversation_files_are_shards() {
        assert!(is_conversations_shard("conversations-000.json"));
        assert!(!is_conversations_shard("conversations-.json"));
        assert!(!is_conversations_shard("conversations-final.json"));
        assert!(!is_conversations_shard("conversation_summaries.json"));
    }
}
