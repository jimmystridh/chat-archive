//! Attachments (ChatGPT images, DALL·E generations) found next to an Export
//! and copied into each Conversation's `files/<asset id>/` folder.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::{Error, IoContext, Result};
use crate::fsutil::write_atomic;
use crate::naming::safe_file_name;

pub const FILES_DIR: &str = "files";
const MIN_TOKEN_CHARS: usize = 12;
/// What an old download script left where an image could not be fetched.
const MISSING_MARKER: &str = "not_found";
const STORED_ASSET_SUFFIX: &str = ".dat";
const SNIFF_BYTES: usize = 16;

fn sniff_extension(prefix: &[u8]) -> Option<&'static str> {
    let riff_kind = prefix.get(8..12);
    match prefix {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'%', b'P', b'D', b'F', ..] => Some("pdf"),
        [b'R', b'I', b'F', b'F', ..] if riff_kind == Some(b"WEBP") => Some("webp"),
        [b'R', b'I', b'F', b'F', ..] if riff_kind == Some(b"WAVE") => Some("wav"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some("mp4"),
        _ => None,
    }
}

/// The asset ids (`file-…` / `file_…`) mentioned in a pointer or a path.
pub fn asset_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(found) = text[at..].find("file") {
        let start = at + found;
        let after = start + 4;
        if matches!(bytes.get(after), Some(b'-' | b'_')) {
            let end = text[after + 1..]
                .find(|c: char| !c.is_ascii_alphanumeric())
                .map_or(text.len(), |i| after + 1 + i);
            if end - (after + 1) >= MIN_TOKEN_CHARS {
                tokens.push(text[start..end].to_string());
            }
            at = end.max(after);
        } else {
            at = after;
        }
    }
    tokens
}

#[derive(Debug, Clone)]
pub enum Location {
    Disk(PathBuf),
    Zip { zip: PathBuf, entry: String },
}

#[derive(Debug, Clone)]
pub struct FileRef {
    pub name: String,
    pub location: Location,
}

impl FileRef {
    fn read(&self) -> Result<Vec<u8>> {
        self.read_up_to(u64::MAX)
    }

    fn read_prefix(&self, length: usize) -> Result<Vec<u8>> {
        self.read_up_to(length as u64)
    }

    fn read_up_to(&self, limit: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        match &self.location {
            Location::Disk(path) => {
                fs::File::open(path)
                    .at(path)?
                    .take(limit)
                    .read_to_end(&mut bytes)
                    .at(path)?;
            }
            Location::Zip { zip, entry } => {
                let zip_error = |source| Error::Zip {
                    path: zip.clone(),
                    source,
                };
                let file = fs::File::open(zip).at(zip)?;
                let mut archive = zip::ZipArchive::new(file).map_err(zip_error)?;
                let entry = archive.by_name(entry).map_err(zip_error)?;
                entry.take(limit).read_to_end(&mut bytes).at(zip)?;
            }
        }
        Ok(bytes)
    }
}

/// Every attachment an Export offers, by asset id, and every file by name
/// (Gemini's Takeout refers to its files by name).
#[derive(Debug, Default)]
pub struct FileIndex {
    by_token: BTreeMap<String, FileRef>,
    by_name: BTreeMap<String, FileRef>,
}

impl FileIndex {
    /// Remembers `path` (a full path or zip entry name) by its name, and by
    /// the asset id it names, if any.
    pub fn offer(&mut self, path: &str, location: Location) {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        if name == MISSING_MARKER || name.ends_with(".json") {
            return;
        }
        self.by_name
            .entry(name.to_string())
            .or_insert_with(|| FileRef {
                name: name.to_string(),
                location: location.clone(),
            });
        if name.ends_with(".html") {
            return;
        }
        for token in asset_tokens(path) {
            self.by_token.entry(token).or_insert_with(|| FileRef {
                name: name.to_string(),
                location: location.clone(),
            });
        }
    }

    /// Gives attachments stored as `<asset id>.dat` their original name from
    /// `names`, or else an extension recognised from their first bytes.
    pub fn name_stored_assets(&mut self, names: &BTreeMap<String, String>) {
        for file in self.by_token.values_mut() {
            let Some(stem) = file.name.strip_suffix(STORED_ASSET_SUFFIX) else {
                continue;
            };
            let named = names.get(&file.name).cloned().or_else(|| {
                let prefix = file.read_prefix(SNIFF_BYTES).ok()?;
                Some(format!("{stem}.{}", sniff_extension(&prefix)?))
            });
            if let Some(name) = named {
                file.name = name;
            }
        }
    }

    /// The names of every file offered.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.by_name.keys()
    }

    fn get(&self, id: &str) -> Option<&FileRef> {
        self.by_token.get(id).or_else(|| self.by_name.get(id))
    }

    /// Where each asset the index holds will live inside a Conversation's folder.
    pub fn planned<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a String>,
    ) -> HashMap<String, String> {
        ids.into_iter()
            .filter_map(|id| {
                self.get(id)
                    .map(|file| (id.clone(), relative_path(id, &file.name)))
            })
            .collect()
    }

    /// Copies the assets into `conversation_dir`; returns how many were new.
    pub fn copy_into<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a String>,
        conversation_dir: &Path,
    ) -> Result<usize> {
        let mut copied = 0;
        for id in ids {
            let Some(file) = self.get(id) else {
                continue;
            };
            let target = conversation_dir.join(relative_path(id, &file.name));
            if target.exists() {
                continue;
            }
            write_atomic(&target, &file.read()?)?;
            copied += 1;
        }
        Ok(copied)
    }
}

fn relative_path(id: &str, name: &str) -> String {
    format!("{FILES_DIR}/{id}/{}", safe_file_name(name))
}

/// The attachments already in a Conversation's folder, by asset id.
pub fn saved_in(conversation_dir: &Path) -> HashMap<String, String> {
    let mut saved = HashMap::new();
    let Ok(ids) = fs::read_dir(conversation_dir.join(FILES_DIR)) else {
        return saved;
    };
    for id_dir in ids.flatten() {
        let id = id_dir.file_name().to_string_lossy().into_owned();
        let Ok(files) = fs::read_dir(id_dir.path()) else {
            continue;
        };
        if let Some(file) = files
            .flatten()
            .find(|f| !f.file_name().to_string_lossy().starts_with('.'))
        {
            saved.insert(
                id.clone(),
                format!("{FILES_DIR}/{id}/{}", file.file_name().to_string_lossy()),
            );
        }
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_asset_ids_in_pointers_and_paths() {
        assert_eq!(
            asset_tokens("file-service://file-weplTavIG1YsyJ2SM5kF3guv"),
            ["file-weplTavIG1YsyJ2SM5kF3guv"]
        );
        assert_eq!(
            asset_tokens("sediment://file_00000000a1b2c3d4e5f6"),
            ["file_00000000a1b2c3d4e5f6"]
        );
        assert_eq!(
            asset_tokens("2023-11-24/file-RQWWREZYn4wsuvYCwr61qFTx/DALL·E 2023.png"),
            ["file-RQWWREZYn4wsuvYCwr61qFTx"]
        );
        assert!(asset_tokens("profile-photo.png").is_empty());
    }

    #[test]
    fn copies_offered_files_once_and_skips_missing_markers() {
        let source = tempfile::tempdir().unwrap();
        let image_dir = source.path().join("file-RQWWREZYn4wsuvYCwr61qFTx");
        fs::create_dir_all(&image_dir).unwrap();
        fs::write(image_dir.join("ekorre.webp"), b"img").unwrap();
        let gone = source.path().join("file-GoneGoneGoneGone1");
        fs::create_dir_all(&gone).unwrap();
        fs::write(gone.join("not_found"), b"").unwrap();
        let mut index = FileIndex::default();
        for path in [image_dir.join("ekorre.webp"), gone.join("not_found")] {
            index.offer(&path.to_string_lossy(), Location::Disk(path.clone()));
        }
        let conversation = tempfile::tempdir().unwrap();
        let ids = [
            "file-RQWWREZYn4wsuvYCwr61qFTx".to_string(),
            "file-GoneGoneGoneGone1".to_string(),
        ];

        assert_eq!(index.copy_into(&ids, conversation.path()).unwrap(), 1);
        assert_eq!(index.copy_into(&ids, conversation.path()).unwrap(), 0);
        assert_eq!(
            saved_in(conversation.path()),
            HashMap::from([(
                ids[0].clone(),
                "files/file-RQWWREZYn4wsuvYCwr61qFTx/ekorre.webp".to_string()
            )])
        );
    }
}
