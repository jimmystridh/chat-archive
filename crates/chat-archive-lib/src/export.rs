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
    /// When the Source made the Export, if a manifest says so.
    pub created_at: Option<DateTime<Utc>>,
}

impl Export {
    pub fn read(paths: &[PathBuf]) -> Result<Export> {
        let mut export = Export::default();
        for (path, relative) in input_files(paths)? {
            export.read_file(&path, relative)?;
        }
        Ok(export)
    }

    pub fn source(&self) -> Result<Source> {
        let looks_like = |value: &Value| {
            if value.get("chat_messages").is_some() {
                Some(Source::Claude)
            } else if value.get("mapping").is_some() {
                Some(Source::ChatGpt)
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
                "the given files mix Claude.ai and ChatGPT exports; import them separately".into(),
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
            _ => {
                self.files
                    .offer(&path.to_string_lossy(), Location::Disk(path.to_path_buf()));
                Ok(())
            }
        }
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
}
